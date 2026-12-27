use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{Context, Result, anyhow, bail, ensure};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext};

use crate::gate::{Decision, Gate};
use crate::motion::Point;

const RATE: usize = 16_000;
const RING_SIZE: usize = RATE / 2;
// Leave room within Whisper's 30-second window. Never execute a truncated command.
const MAX_SAMPLES: usize = RATE * 28;

/// The microphone callback only touches this bounded ring, never the recognizer.
struct Ring {
    samples: VecDeque<f32>,
    until: Option<Instant>,
    broken: bool,
    phase: u32,
    sum: f32,
}

impl Ring {
    fn new() -> Self {
        Self {
            samples: VecDeque::with_capacity(RING_SIZE),
            until: None,
            broken: false,
            phase: 0,
            sum: 0.0,
        }
    }

    fn push<T: Sample>(&mut self, input: &[T], rate: u32, channels: usize, now: Instant)
    where
        f32: FromSample<T>,
    {
        if self.broken || self.until.is_none_or(|end| now >= end) {
            return;
        }
        // Average across channels and over each 1/16000-second interval. An
        // integer phase keeps fractional rates like 44.1 kHz aligned across calls.
        for frame in input.chunks_exact(channels) {
            let mono = frame.iter().map(|&v| f32::from_sample(v)).sum::<f32>() / channels as f32;
            if !mono.is_finite() {
                self.broken = true;
                return;
            }
            let mut remaining = RATE as u32;
            while remaining > 0 {
                let span = remaining.min(rate - self.phase);
                self.sum += mono.clamp(-1.0, 1.0) * span as f32;
                self.phase += span;
                remaining -= span;
                if self.phase == rate {
                    if self.samples.len() == RING_SIZE {
                        self.broken = true;
                        return;
                    }
                    self.samples.push_back(self.sum / rate as f32);
                    self.phase = 0;
                    self.sum = 0.0;
                }
            }
        }
    }

    fn advance(&mut self, decision: Decision, clip: &mut Vec<f32>) -> Result<Option<Vec<f32>>> {
        if decision != Decision::Discard {
            self.broken |= clip.len() + self.samples.len() > MAX_SAMPLES;
            if self.broken {
                self.samples.clear();
                *clip = Vec::new();
            } else {
                clip.extend(self.samples.drain(..));
            }
        }
        if let Decision::Buffer { until, .. } = decision {
            self.until = Some(until);
            return Ok(None);
        }
        let broken = self.broken;
        self.until = match decision {
            Decision::Finish { next } => next,
            _ => None,
        };
        self.phase = 0;
        self.sum = 0.0;
        self.broken = false;
        self.samples.clear();
        if matches!(decision, Decision::Finish { .. })
            && !broken
            && clip.len() >= RATE / 10
            && clip.iter().any(|x| x.abs() > 0.001)
        {
            return Ok(Some(std::mem::take(clip)));
        }
        *clip = Vec::new();
        ensure!(
            !broken || decision == Decision::Discard,
            "Skipped unclear or long audio. Speak in phrases under 28 seconds."
        );
        Ok(None)
    }
}

struct Job {
    samples: Vec<f32>,
    point: Option<Point>,
    generation: u64,
}

enum Reply {
    Transcript(u64, Option<Point>, Result<String>),
    DeviceError(cpal::StreamError),
}

pub struct Voice {
    _stream: cpal::Stream,
    ring: Arc<Mutex<Ring>>,
    gate: Gate,
    clip: Vec<f32>,
    point: Option<Point>,
    jobs: SyncSender<Job>,
    replies: Receiver<Reply>,
    generation: Arc<AtomicU64>,
    error: Option<anyhow::Error>,
}

impl Voice {
    pub fn new(model: &Path) -> Result<Self> {
        ensure!(model.is_file(), "Missing voice model {}", model.display());
        let (job_tx, jobs) = sync_channel::<Job>(1);
        let (reply_tx, replies) = sync_channel(4);
        let ring = Arc::new(Mutex::new(Ring::new()));
        let generation = Arc::new(AtomicU64::new(0));
        let stream = microphone(ring.clone(), reply_tx.clone())?;
        let model = model.to_owned();
        let current = generation.clone();
        std::thread::Builder::new()
            .name("speech".into())
            .spawn(move || {
                let mut context = None;
                for job in jobs {
                    if current.load(Ordering::Relaxed) != job.generation {
                        continue;
                    }
                    let result = transcribe(&model, &mut context, &job.samples);
                    drop(job.samples);
                    if current.load(Ordering::Relaxed) != job.generation
                        || matches!(&result, Ok(text) if text.is_empty())
                    {
                        continue;
                    }
                    if reply_tx
                        .send(Reply::Transcript(job.generation, job.point, result))
                        .is_err()
                    {
                        break;
                    }
                }
            })?;
        Ok(Self {
            _stream: stream,
            ring,
            gate: Gate::default(),
            clip: Vec::new(),
            point: None,
            jobs: job_tx,
            replies,
            generation,
            error: None,
        })
    }

    pub fn update(
        &mut self,
        mouth: Option<(f32, bool)>,
        threshold: f32,
        paused: bool,
        now: Instant,
    ) -> bool {
        if paused {
            // Invalidate queued clips and any answer that arrives after resume.
            self.generation.fetch_add(1, Ordering::Relaxed);
            while let Ok(reply) = self.replies.try_recv() {
                if let Reply::DeviceError(err) = reply {
                    self.error = Some(anyhow!("Microphone error: {err}"));
                }
            }
        }
        let decision = self
            .gate
            .observe(if paused { None } else { mouth }, threshold, now);
        let listening = matches!(
            decision,
            Decision::Buffer {
                confirmed: true,
                ..
            }
        );
        // Remember where the user pointed when they began the phrase, before
        // waiting for the rest of the speech and its transcription.
        let point = self.point;
        match decision {
            Decision::Discard | Decision::Finish { next: None } => self.point = None,
            Decision::Finish { next: Some(_) } => self.point = crate::window::position(),
            Decision::Buffer { .. } if self.point.is_none() => {
                self.point = crate::window::position()
            }
            Decision::Buffer { .. } => {}
        }
        let result = self
            .ring
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .advance(decision, &mut self.clip);
        match result {
            Ok(Some(samples)) => {
                let job = Job {
                    samples,
                    point,
                    generation: self.generation.load(Ordering::Relaxed),
                };
                if self.jobs.try_send(job).is_err() {
                    self.error = Some(anyhow!(
                        "Speech recognition busy or unavailable. Repeat the command."
                    ));
                }
            }
            Ok(None) => {}
            Err(err) => self.error = Some(err),
        }
        listening
    }

    pub fn poll(&mut self) -> Option<Result<(String, Option<Point>)>> {
        if let Some(error) = self.error.take() {
            return Some(Err(error));
        }
        while let Ok(reply) = self.replies.try_recv() {
            match reply {
                Reply::DeviceError(err) => return Some(Err(anyhow!("Microphone error: {err}"))),
                Reply::Transcript(id, point, result)
                    if id == self.generation.load(Ordering::Relaxed) =>
                {
                    return Some(result.map(|text| (text, point)));
                }
                _ => {}
            }
        }
        None
    }
}

fn microphone(ring: Arc<Mutex<Ring>>, tx: SyncSender<Reply>) -> Result<cpal::Stream> {
    let device = cpal::default_host()
        .default_input_device()
        .context("No microphone found")?;
    let supported = device.default_input_config()?;
    let format = supported.sample_format();
    let config = supported.config();
    let rate = config.sample_rate.0;
    let channels = config.channels as usize;
    ensure!(rate > 0 && channels > 0, "Invalid microphone settings");

    fn capture<T: SizedSample>(ring: &Mutex<Ring>, data: &[T], rate: u32, channels: usize)
    where
        f32: FromSample<T>,
    {
        if let Ok(mut buffer) = ring.try_lock() {
            buffer.push(data, rate, channels, Instant::now());
        }
    }
    let error = move |err| {
        let _ = tx.try_send(Reply::DeviceError(err));
    };
    macro_rules! build {
        ($sample:ty) => {
            device.build_input_stream(
                &config,
                move |data: &[$sample], _| capture(&ring, data, rate, channels),
                error,
                None,
            )?
        };
    }
    let stream = match format {
        SampleFormat::I8 => build!(i8),
        SampleFormat::I16 => build!(i16),
        SampleFormat::I24 => build!(cpal::I24),
        SampleFormat::I32 => build!(i32),
        SampleFormat::I64 => build!(i64),
        SampleFormat::U8 => build!(u8),
        SampleFormat::U16 => build!(u16),
        SampleFormat::U32 => build!(u32),
        SampleFormat::U64 => build!(u64),
        SampleFormat::F32 => build!(f32),
        SampleFormat::F64 => build!(f64),
        _ => bail!("Unsupported microphone format {format}"),
    };
    stream.play()?;
    Ok(stream)
}

fn transcribe(
    model: &Path,
    context: &mut Option<WhisperContext>,
    samples: &[f32],
) -> Result<String> {
    let model = match context {
        Some(existing) => existing,
        None => {
            // The default native logger can print individual words even with
            // realtime printing disabled. Keep dictation out of terminal logs.
            whisper_rs::install_logging_hooks();
            context.insert(WhisperContext::new_with_params(model, Default::default())?)
        }
    };
    // Keep the model loaded, but release the decoder's audio and text after each phrase.
    let mut state = model.create_state()?;
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_n_threads(std::thread::available_parallelism().map_or(1, |n| n.get().min(4)) as i32);
    params.set_language(Some("en"));
    params.set_no_context(true);
    params.set_no_timestamps(true);
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    params.set_suppress_nst(true);
    state.full(params, samples)?;
    let mut text = String::new();
    for segment in state.as_iter() {
        if segment.no_speech_probability() >= 0.6 {
            return Ok(String::new());
        }
        text.push_str(&segment.to_str_lossy()?);
    }
    Ok(text.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn noise_cannot_start_a_clip_or_leak_into_a_later_one() {
        let mut gate = Gate::default();
        let mut ring = Ring::new();
        let mut clip = Vec::new();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let noise = [0.8_f32; 160];
        // Continuous noise, one false movement, then a real 200 ms opening.
        for ms in (0..10_600).step_by(10) {
            let speaking = (300..430).contains(&ms) || (10_000..10_200).contains(&ms);
            let mouth = Some((if speaking { 0.4 } else { 0.02 }, true));
            let decision = gate.observe(mouth, 0.1, at(ms));
            assert!(ring.advance(decision, &mut clip).unwrap().is_none());
            let block = if ms < 10_000 { noise } else { [0.2; 160] };
            ring.push(&block, 16_000, 1, at(ms));
        }
        // The microphone deadline stops recording even if a camera frame is late.
        ring.push(&noise, 16_000, 1, at(10_601));
        let done = gate.observe(Some((0.0, true)), 0.1, at(10_620));
        let audio = ring.advance(done, &mut clip).unwrap().unwrap();
        assert_eq!(audio, vec![0.2; 9_600]);
        assert!(ring.samples.is_empty() && clip.is_empty());
    }

    #[test]
    fn consecutive_phrases_keep_the_first_audio_of_the_next_opening() {
        for offset in [0, 5, 55] {
            let mut gate = Gate::default();
            let mut ring = Ring::new();
            let mut clip = Vec::new();
            let epoch = Instant::now();
            let mut observe = |ms, ratio| {
                gate.observe(Some((ratio, true)), 0.1, epoch + Duration::from_millis(ms))
            };
            ring.advance(observe(0, 0.3), &mut clip).unwrap();
            ring.push(&[0.5_f32; 2400], 16000, 1, epoch);
            for (ms, ratio) in [(150, 0.3), (200, 0.), (500, 0.)] {
                ring.advance(observe(ms, ratio), &mut clip).unwrap();
            }
            let next = 600 + offset;
            let first = ring
                .advance(observe(next, 0.3), &mut clip)
                .unwrap()
                .unwrap();
            assert_eq!(first, vec![0.5; 2400]);
            ring.push(
                &[0.25_f32; 2400],
                16000,
                1,
                epoch + Duration::from_millis(next),
            );
            let confirmed = observe(next + 150, 0.3);
            assert!(matches!(
                confirmed,
                Decision::Buffer {
                    confirmed: true,
                    ..
                }
            ));
            ring.advance(confirmed, &mut clip).unwrap();
            assert_eq!(clip, vec![0.25; 2400]);
        }
    }

    #[test]
    fn downmix_and_resample_across_uneven_callbacks_without_drift() {
        let now = Instant::now();
        for rate in [8_000, 16_000, 44_100, 48_000, 96_000] {
            let mut ring = Ring::new();
            ring.until = Some(now + Duration::from_millis(100));
            let input = [0_i16, 16_384].repeat(rate / 4);
            for block in input.chunks(278) {
                ring.push(block, rate as u32, 2, now);
            }
            assert_eq!(ring.samples.len(), RATE / 4);
            assert!(ring.samples.iter().all(|&sample| sample == 0.25));
        }
    }

    #[test]
    fn frozen_frames_silence_and_lost_tracking_never_submit_audio() {
        let mut ring = Ring::new();
        let mut clip = Vec::new();
        let now = Instant::now();
        ring.until = Some(now);
        ring.push(&[0.9_f32; 1600], 16_000, 1, now);
        assert!(ring.samples.is_empty());
        ring.until = Some(now + Duration::from_secs(1));
        ring.push(&[0.9_f32; 1600], 16_000, 1, now);
        assert!(
            ring.advance(Decision::Discard, &mut clip)
                .unwrap()
                .is_none()
        );
        ring.until = Some(now + Duration::from_secs(1));
        ring.push(&[0_f32; 1600], 16_000, 1, now);
        assert!(
            ring.advance(Decision::Finish { next: None }, &mut clip)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn an_overlong_phrase_is_released_even_if_the_mouth_stays_open() {
        let mut ring = Ring::new();
        let mut clip = vec![0.5; MAX_SAMPLES];
        ring.samples.push_back(0.5);
        let open = Decision::Buffer {
            confirmed: true,
            until: Instant::now() + Duration::from_millis(400),
        };
        assert!(ring.advance(open, &mut clip).unwrap().is_none());
        assert!(clip.is_empty() && ring.samples.is_empty());
        assert!(
            ring.advance(Decision::Finish { next: None }, &mut clip)
                .is_err()
        );
    }

    #[test]
    fn overflow_is_bounded_and_cannot_submit_a_truncated_command() {
        let mut ring = Ring::new();
        let mut clip = Vec::new();
        let now = Instant::now();
        let cap = ring.samples.capacity();
        ring.until = Some(now + Duration::from_secs(1));
        ring.push(&[0.5_f32; RING_SIZE + 1], 16_000, 1, now);
        assert_eq!(ring.samples.capacity(), cap);
        assert!(
            ring.advance(Decision::Finish { next: None }, &mut clip)
                .is_err()
        );
        assert!(ring.samples.is_empty() && clip.is_empty());

        ring.until = Some(now + Duration::from_secs(1));
        ring.push(&[0.5_f32; 1600], 16_000, 1, now);
        assert_eq!(
            ring.advance(Decision::Finish { next: None }, &mut clip)
                .unwrap()
                .unwrap()
                .len(),
            1600
        );
        clip.resize(MAX_SAMPLES, 0.5);
        ring.samples.push_back(0.5);
        assert!(
            ring.advance(Decision::Finish { next: None }, &mut clip)
                .is_err()
        );
    }
}
