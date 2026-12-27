use crate::{
    audio::Voice,
    camera,
    config::{self, Config},
    gestures::Gestures,
    hud::{Preview, Shared},
    input::{self, Desktop},
    tray::{Control, Wake},
    vision::Vision,
};
use anyhow::{Result, bail};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError},
    },
    time::{Duration, Instant},
};

const STALE: Duration = Duration::from_millis(350);

fn usable(captured: Instant, accept_after: Instant, now: Instant) -> bool {
    captured >= accept_after
        && now
            .checked_duration_since(captured)
            .is_some_and(|age| age <= STALE)
}

#[test]
fn a_reload_or_capture_stall_invalidates_old_input() {
    let reload = Instant::now();
    let before = reload - Duration::from_millis(1);
    assert!(!usable(before, reload, reload));
    assert!(!usable(
        reload,
        reload,
        reload + STALE + Duration::from_millis(1)
    ));
    assert!(usable(reload, reload, reload + STALE));
    let reconnected = reload + Duration::from_secs(8);
    assert!(usable(reconnected, reload, reconnected));
}

pub struct Tracker {
    pub view: Shared,
    pub path: PathBuf,
    pub dir: PathBuf,
    pub cpu: bool,
    pub voice: bool,
}

impl Tracker {
    fn microphone(&self, config: &Config, notice: &mut String) -> Option<Voice> {
        if !config.voice || !self.voice {
            return None;
        }
        match Voice::new(&self.dir.join(config.voice_model.filename())) {
            Ok(v) => Some(v),
            Err(e) => {
                *notice = format!("Voice unavailable. {e}");
                None
            }
        }
    }

    fn publish(
        &self,
        wake: &Wake,
        paused: bool,
        notice: &str,
        preview: impl FnOnce() -> Option<Preview>,
    ) {
        let mut view = self.view.lock().unwrap();
        if !view.visible && view.paused == paused && view.notice == notice {
            return;
        }
        view.paused = paused;
        notice.clone_into(&mut view.notice);
        if view.visible {
            view.frame = preview();
        }
        drop(view);
        wake.notify();
    }

    pub fn run(self, control: Receiver<Control>, wake: Wake, stop: Arc<AtomicBool>) -> Result<()> {
        let (mut config, mut router) = config::load(&self.path)?;
        self.view.lock().unwrap().sensitivity = config.gestures.sensitivity;
        let mut vision = Vision::new(&self.dir, self.cpu)?;
        let mut desktop = Desktop::new(self.view.lock().unwrap().dry_run)?;
        let mut gestures = Gestures::new(config.gestures);
        let mut two_hands = false;
        let mut paused = false;
        let mut notice = String::new();
        let mut voice = self.microphone(&config, &mut notice);
        let mut last = None;
        let start = Instant::now();
        let mut last_frame = start;
        let mut accept_after = start;
        let mut rx = camera::start(config.camera, stop.clone())?;
        while !stop.load(Ordering::Acquire) {
            // Use the gap between camera frames for short, bounded pointer steps.
            let capture = loop {
                if !desktop.moving() {
                    break rx.recv_timeout(Duration::from_millis(50));
                }
                if stop.load(Ordering::Acquire) {
                    return desktop.release();
                }
                match rx.try_recv() {
                    Ok(next) => {
                        if next.is_ok() {
                            desktop.advance(true)?;
                        }
                        break Ok(next);
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        break Err(RecvTimeoutError::Disconnected);
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        std::thread::sleep(Duration::from_millis(2));
                        desktop.advance(false)?;
                    }
                }
            };
            for event in control.try_iter() {
                last = None;
                desktop.apply(gestures.reset(), &mut paused)?;
                if let Some(v) = &mut voice {
                    v.update(None, config.mouth_threshold, true, Instant::now());
                }
                match event {
                    Control::Pause => paused = !paused,
                    Control::Reload => match config::load(&self.path) {
                        Err(e) => notice = format!("Kept old settings. {e}"),
                        Ok((next, actions)) => {
                            if next.camera != config.camera {
                                rx = camera::start(next.camera, stop.clone())?;
                            }
                            config = next;
                            router = actions;
                            gestures.reconfigure(config.gestures);
                            self.view.lock().unwrap().sensitivity = config.gestures.sensitivity;
                            notice.clear();
                            drop(voice.take());
                            voice = self.microphone(&config, &mut notice);
                        }
                    },
                }
                accept_after = Instant::now();
                self.publish(&wake, paused, &notice, || None);
            }
            let frame = match capture {
                Ok(Ok(frame)) if frame.time < accept_after => continue,
                Ok(Ok(frame)) if usable(frame.time, accept_after, Instant::now()) => frame,
                Err(RecvTimeoutError::Disconnected) => bail!("Camera thread stopped"),
                Err(RecvTimeoutError::Timeout) if last_frame.elapsed() < STALE => continue,
                _ => {
                    desktop.apply(gestures.reset(), &mut paused)?;
                    if let Some(v) = &mut voice {
                        v.update(None, config.mouth_threshold, true, Instant::now());
                    }
                    self.publish(&wake, paused, "Camera unavailable. Retrying", || None);
                    continue;
                }
            };
            if frame.time.saturating_duration_since(last_frame) > STALE {
                desktop.apply(gestures.reset(), &mut paused)?;
                if let Some(v) = &mut voice {
                    v.update(None, config.mouth_threshold, true, frame.time);
                }
            }
            last_frame = frame.time;
            let image = &frame.image;
            let obs = vision.infer(image, image.width(), image.height())?;
            if stop.load(Ordering::Acquire) {
                break;
            }
            if !usable(frame.time, accept_after, Instant::now()) {
                desktop.apply(gestures.reset(), &mut paused)?;
                if let Some(v) = &mut voice {
                    v.update(None, config.mouth_threshold, true, Instant::now());
                }
                continue;
            }
            let (split, sensitivity, adjusting) = {
                let view = self.view.lock().unwrap();
                (view.two_hands, view.sensitivity, view.adjusting)
            };
            gestures.set_sensitivity(sensitivity);
            if split != two_hands {
                desktop.apply(gestures.change_mode(), &mut paused)?;
                two_hands = split;
            }
            let time = frame.time.duration_since(start);
            let actions = if adjusting {
                gestures.change_mode()
            } else if two_hands && let (Some(a), Some(b)) = (&obs.hand, &obs.other_hand) {
                gestures.pair(a, b, time, paused, input::bounds())
            } else {
                gestures.update(obs.hand.as_ref(), time, input::bounds(), paused)
            };
            desktop.apply(actions, &mut paused)?;
            let mut state = "Off";
            if let Some(v) = &mut voice {
                let open = v.update(
                    obs.mouth,
                    config.mouth_threshold,
                    paused || adjusting,
                    frame.time,
                );
                state = if open {
                    "Listening"
                } else if matches!(obs.mouth, Some((_, true))) {
                    "Ready"
                } else {
                    "Face away"
                };
                while let Some(result) = v.poll() {
                    match result {
                        Ok(text) => {
                            if let Some(command) = router.parse(&text) {
                                last = Some((command.label(), Instant::now()));
                                drop(text);
                                desktop.command(command, &mut paused)?;
                                if paused {
                                    gestures.reset();
                                    v.update(None, config.mouth_threshold, true, Instant::now());
                                    break;
                                }
                            }
                        }
                        Err(e) => notice = format!("Voice unavailable. {e}"),
                    }
                }
            }
            if last.is_some_and(|(_, when)| when.elapsed() >= Duration::from_secs(3)) {
                last = None;
            }
            self.publish(&wake, paused, &notice, || {
                Some(Preview {
                    rgb: frame.into_preview(),
                    observed: obs,
                    gesture: if adjusting {
                        "Adjusting"
                    } else {
                        gestures.label()
                    },
                    voice: if paused || adjusting { "Paused" } else { state },
                    last: last.map_or("None", |(label, _)| label),
                })
            });
        }
        desktop.release()
    }
}
