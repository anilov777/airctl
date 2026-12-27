//! MediaPipe's two detectors locate rotated regions in the original RGB frame.
//! Each landmark model sees just its region, without stretching the image.
use anyhow::{Context, Result, ensure};
use ort::{
    ep::ExecutionProviderDispatch,
    session::{Session, SessionOutputs},
    value::TensorRef,
};
use std::path::{Path, PathBuf};

type Hand = [[f32; 3]; 21];

#[derive(Default, Debug)]
pub struct Observation {
    pub hand: Option<Hand>,
    pub other_hand: Option<Hand>,
    /// Inner lip gap divided by mouth width, and whether the face is frontal.
    pub mouth: Option<(f32, bool)>,
}

pub struct Vision {
    palm: Session,
    hand: Session,
    face: Session,
    mesh: Session,
    pixels: Vec<f32>,
    previous: Option<[f32; 3]>,
    framing: bool,
    regions: [Option<Crop>; 2],
    cpu_fallback: Option<PathBuf>,
}

impl Vision {
    pub fn new(dir: &Path, cpu_only: bool) -> Result<Self> {
        if !cpu_only {
            let devices: &[ExecutionProviderDispatch] = &[
                #[cfg(all(feature = "cuda", target_os = "windows"))]
                ort::ep::CUDA::default().build(),
                #[cfg(all(feature = "directml", target_os = "windows"))]
                ort::ep::DirectML::default().build(),
                #[cfg(all(feature = "coreml", target_os = "macos"))]
                ort::ep::CoreML::default().build(),
            ];
            for device in devices {
                match Self::load(dir, Some(device)) {
                    Ok(vision) => return Ok(vision),
                    Err(e) => eprintln!("{device:?} unavailable, trying another device ({e:#})"),
                }
            }
        }
        Self::load(dir, None)
    }

    fn load(dir: &Path, device: Option<&ExecutionProviderDispatch>) -> Result<Self> {
        let load = |name: &str| -> ort::Result<Session> {
            let mut builder = Session::builder()?
                .with_intra_threads(2)?
                .with_intra_op_spinning(false)?;
            if let Some(provider) = device {
                // DirectML needs sequential execution and no memory patterns.
                builder = builder
                    .with_parallel_execution(false)?
                    .with_memory_pattern(false)?
                    .with_execution_providers([provider.clone().error_on_failure()])?;
            }
            builder.commit_from_file(dir.join(name))
        };
        Ok(Self {
            palm: load("palm_detection_mediapipe_2023feb.onnx")?,
            hand: load("handpose_estimation_mediapipe_2023feb.onnx")?,
            face: load("face_detector.onnx")?,
            mesh: load("face_landmarks_detector.onnx")?,
            pixels: vec![0.; 256 * 256 * 3],
            previous: None,
            framing: false,
            regions: [None; 2],
            cpu_fallback: device.map(|_| dir.to_owned()),
        })
    }

    pub fn infer(&mut self, rgb: &[u8], width: u32, height: u32) -> Result<Observation> {
        let frame = Frame::new(rgb, width as usize, height as usize)?;
        match self.observe(&frame) {
            Err(error) if self.cpu_fallback.is_some() => {
                eprintln!(
                    "Camera analysis failed on the graphics device, retrying on CPU ({error:#})"
                );
                let dir = self
                    .cpu_fallback
                    .take()
                    .context("missing model directory")?;
                *self = Self::load(&dir, None)?;
                self.observe(&frame)
            }
            result => result,
        }
    }

    pub fn set_framing(&mut self, enabled: bool) {
        if self.framing != enabled {
            self.regions = [None; 2];
            self.previous = None;
            self.framing = enabled;
        }
    }

    fn observe(&mut self, frame: &Frame<'_>) -> Result<Observation> {
        let detector = if self.framing {
            Detector::Box
        } else {
            Detector::Palm
        };
        let palms = detect(&mut self.palm, frame, &mut self.pixels, detector)?;
        let mut result = Observation::default();
        // While the pointer is parked, try the previous hand regions first.
        // Every result still needs fresh points from the current image.
        let confidence = if self.framing { 0.68 } else { 0.75 };
        for palm in self.regions.into_iter().chain(palms).flatten() {
            if result.other_hand.is_some() {
                break;
            }
            let out = frame.run(&mut self.hand, &mut self.pixels, palm, 224, false)?;
            if output(&out, "Identity_1", 1)?[0] >= confidence {
                let xyz = output(&out, "Identity", 63)?;
                if !xyz.iter().all(|n| n.is_finite()) {
                    continue;
                }
                let hand = std::array::from_fn(|i| {
                    let [x, y] = palm.project(xyz[3 * i] / 224. - 0.5, xyz[3 * i + 1] / 224. - 0.5);
                    [
                        x / frame.w as f32,
                        y / frame.h as f32,
                        xyz[3 * i + 2] * palm.side / (224. * frame.w as f32),
                    ]
                });
                if let Some(first) = &result.hand {
                    use crate::gestures::distance;
                    let size = distance(first[0], first[9]).max(distance(hand[0], hand[9]));
                    if distance(first[9], hand[9]) < size * 0.72 {
                        continue;
                    }
                }
                if result.hand.is_none() {
                    result.hand = Some(hand);
                } else {
                    result.other_hand = Some(hand);
                }
            }
        }
        if self.framing {
            self.regions =
                [result.hand, result.other_hand].map(|h| h.and_then(|hand| frame.follow(&hand)));
        }
        result.choose_primary(self.previous);
        self.previous = result.hand.map(|h| h[9]);

        if let Some(face) = detect(&mut self.face, frame, &mut self.pixels, Detector::Face)?[0] {
            let out = frame.run(&mut self.mesh, &mut self.pixels, face, 256, false)?;
            // Face presence is a raw logit, unlike the hand model's probability.
            if output(&out, "Identity_1", 1)?[0] >= 1.0 {
                result.mouth = mouth(output(&out, "Identity", 478 * 3)?);
            }
        }
        Ok(result)
    }
}

impl Observation {
    fn choose_primary(&mut self, previous: Option<[f32; 3]>) {
        let (Some(old), Some(hand)) = (previous, &self.hand) else {
            return;
        };
        let distance = |h: &Hand| (old[0] - h[9][0]).hypot(old[1] - h[9][1]);
        let current = distance(hand);
        if self
            .other_hand
            .as_ref()
            .is_some_and(|other| distance(other) < current)
        {
            std::mem::swap(&mut self.hand, &mut self.other_hand);
        }
        // Report one lost frame on a large jump so a drag cannot switch hands.
        if self.hand.as_ref().is_some_and(|h| distance(h) > 0.3) {
            self.hand = None;
        }
    }
}

fn mouth(points: &[f32]) -> Option<(f32, bool)> {
    let xy = |i: usize| [points[3 * i], points[3 * i + 1]];
    let length = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
    let width = length(xy(61), xy(291));
    let ratio = length(xy(13), xy(14)) / width;
    let [x, y] = xy(33);
    let [u, v] = xy(263);
    let [nx, ny] = xy(1);
    let eye_span = length(xy(33), xy(263));
    if !(width > 2. && eye_span > 5. && ratio.is_finite()) {
        return None;
    }
    // Measure the nose in an eye-aligned frame so head roll doesn't mimic yaw.
    let dx = nx - (u + x) * 0.5;
    let dy = ny - (v + y) * 0.5;
    let along = (dx * (u - x) + dy * (v - y)) / eye_span.powi(2);
    let below = (dy * (u - x) - dx * (v - y)) / eye_span.powi(2);
    let depth = (points[3 * 33 + 2] - points[3 * 263 + 2]).abs() / eye_span;
    let facing = along.abs() < 0.23 && (0.03..0.65).contains(&below) && depth < 0.5;
    Some((ratio, facing))
}

fn output<'a>(outputs: &'a SessionOutputs<'_>, name: &str, len: usize) -> Result<&'a [f32]> {
    let value = outputs
        .get(name)
        .with_context(|| format!("Missing model output {name}"))?;
    let (_, data) = value.try_extract_tensor::<f32>()?;
    ensure!(data.len() == len, "Unexpected size for model output {name}");
    Ok(data)
}

#[derive(Clone, Copy)]
enum Detector {
    Palm,
    Box,
    Face,
}

// Both detectors use two anchors per 8-pixel cell, then six per 16-pixel cell.
// The model returns distances from those cell centers in detector pixels.
fn anchor(i: usize, size: usize) -> [f32; 2] {
    let split = 2 * (size / 8).pow(2);
    let (cell, step) = if i < split {
        (i / 2, 8)
    } else {
        ((i - split) / 6, 16)
    };
    let grid = size / step;
    [
        (cell % grid * step + step / 2) as f32,
        (cell / grid * step + step / 2) as f32,
    ]
}

fn detect(
    session: &mut Session,
    frame: &Frame<'_>,
    pixels: &mut [f32],
    detector: Detector,
) -> Result<[Option<Crop>; 2]> {
    let (size, count, stride, boxes, scores, limit) = match detector {
        Detector::Palm | Detector::Box => (192, 2016, 18, "Identity", "Identity_1", 2),
        Detector::Face => (128, 896, 16, "regressors", "classificators", 1),
    };
    let full = frame.square();
    let outputs = frame.run(
        session,
        pixels,
        full,
        size,
        matches!(detector, Detector::Face),
    )?;
    let boxes = output(&outputs, boxes, count * stride)?;
    let scores = output(&outputs, scores, count)?;
    let scale = full.side / size as f32;
    let mut regions = [None; 2];
    let mut first: Option<([f32; 2], f32)> = None;
    for region in regions.iter_mut().take(limit) {
        let mut selected = None;
        // A partly hidden palm is enough to suggest where to search for
        // a box. Keep the stricter threshold for cursor and mouth control.
        let mut best = if matches!(detector, Detector::Box) {
            -1.4
        } else {
            0.4055
        };
        for (i, (&score, b)) in scores.iter().zip(boxes.chunks_exact(stride)).enumerate() {
            if !score.is_finite() || score <= best || !b.iter().all(|n| n.is_finite()) {
                continue;
            }
            let [ax, ay] = anchor(i, size);
            let [x, y] = full.project(
                (ax + b[0]) / size as f32 - 0.5,
                (ay + b[1]) / size as f32 - 0.5,
            );
            let side = b[2].max(b[3]) * scale;
            // Neighbouring anchors often describe the same hand.
            if side < 4.
                || side > full.side
                || first.is_some_and(|([cx, cy], s)| (x - cx).hypot(y - cy) < 0.65 * s.max(side))
            {
                continue;
            }
            let (dx, dy, zoom, shift) = match detector {
                // Orient the wrist-to-middle-finger axis vertically.
                Detector::Palm | Detector::Box => (b[5] - b[9], b[8] - b[4], 2.6, -0.5),
                Detector::Face => (b[6] - b[4], b[7] - b[5], 1.5, 0.),
            };
            let len = dx.hypot(dy);
            if len < 1.0 {
                continue;
            }
            let (cos, sin) = (dx / len, dy / len);
            best = score;
            selected = Some(([x, y], side));
            *region = Some(Crop {
                center: [x - sin * side * shift, y + cos * side * shift],
                side: side * zoom,
                cos,
                sin,
            });
        }
        if selected.is_none() {
            break;
        }
        first = selected;
    }
    Ok(regions)
}

#[derive(Clone, Copy)]
struct Crop {
    center: [f32; 2],
    side: f32,
    cos: f32,
    sin: f32,
}

impl Crop {
    /// Coordinates are fractions of the side measured from the crop's center.
    fn project(self, u: f32, v: f32) -> [f32; 2] {
        [
            self.center[0] + self.side * (u * self.cos - v * self.sin),
            self.center[1] + self.side * (u * self.sin + v * self.cos),
        ]
    }
}

struct Frame<'a> {
    rgb: &'a [u8],
    w: usize,
    h: usize,
}

impl<'a> Frame<'a> {
    fn new(rgb: &'a [u8], w: usize, h: usize) -> Result<Self> {
        ensure!(
            w > 0 && h > 0 && w.checked_mul(h).and_then(|n| n.checked_mul(3)) == Some(rgb.len()),
            "Invalid RGB frame"
        );
        Ok(Self { rgb, w, h })
    }

    fn follow(&self, hand: &Hand) -> Option<Crop> {
        let points = hand.map(|p| [p[0] * self.w as f32, p[1] * self.h as f32]);
        let dx = points[9][0] - points[0][0];
        let dy = points[9][1] - points[0][1];
        let length = dx.hypot(dy);
        if !length.is_finite() || length < 4. {
            return None;
        }
        let (sin, cos) = (dx / length, -dy / length);
        let mut low = [f32::MAX; 2];
        let mut high = [f32::MIN; 2];
        for [x, y] in points {
            let p = [x * cos + y * sin, y * cos - x * sin];
            for i in 0..2 {
                low[i] = low[i].min(p[i]);
                high[i] = high[i].max(p[i]);
            }
        }
        let side = (high[0] - low[0]).max(high[1] - low[1]) * 1.8;
        let x = (low[0] + high[0]) * 0.5;
        let y = (low[1] + high[1]) * 0.5;
        Some(Crop {
            center: [x * cos - y * sin, x * sin + y * cos],
            side,
            cos,
            sin,
        })
    }

    fn square(&self) -> Crop {
        Crop {
            center: [self.w as f32 / 2., self.h as f32 / 2.],
            side: self.w.max(self.h) as f32,
            cos: 1.,
            sin: 0.,
        }
    }

    fn run<'s>(
        &self,
        session: &'s mut Session,
        pixels: &mut [f32],
        crop: Crop,
        size: usize,
        signed: bool,
    ) -> Result<SessionOutputs<'s>> {
        let input = &mut pixels[..size * size * 3];
        self.sample(input, crop, size, signed);
        let tensor = TensorRef::from_array_view(([1, size, size, 3], &*input))?;
        Ok(session.run(ort::inputs![tensor])?)
    }

    // Sample from the original image once, including rotation and letterboxing.
    fn sample(&self, dst: &mut [f32], crop: Crop, size: usize, signed: bool) {
        let (gain, bias) = if signed {
            (2. / 255., -1.)
        } else {
            (1. / 255., 0.)
        };
        let step = crop.side / size as f32;
        for (row, line) in dst.chunks_exact_mut(size * 3).enumerate() {
            let [x0, y0] = crop.project(
                0.5 / size as f32 - 0.5,
                (row as f32 + 0.5) / size as f32 - 0.5,
            );
            for (col, pixel) in line.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                let x = x0 + col as f32 * step * crop.cos;
                let y = y0 + col as f32 * step * crop.sin;
                if !(x >= 0. && x < self.w as f32 && y >= 0. && y < self.h as f32) {
                    pixel.fill(bias);
                    continue;
                }
                let x = (x - 0.5).max(0.);
                let y = (y - 0.5).max(0.);
                let (u, v) = (x as usize, y as usize);
                let a = 3 * (v * self.w + u);
                let b = 3 * (v * self.w + (u + 1).min(self.w - 1));
                let offset = if v + 1 < self.h { 3 * self.w } else { 0 };
                let (fx, fy) = (x - u as f32, y - v as f32);
                for (i, channel) in pixel.iter_mut().enumerate() {
                    let mix = |j| self.rgb[a + j] as f32 * (1. - fx) + self.rgb[b + j] as f32 * fx;
                    *channel = (mix(i) * (1. - fy) + mix(i + offset) * fy) * gain + bias;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hand_search_follows_rotation_and_rejects_a_collapsed_palm() {
        let frame = Frame::new(&[0; 100 * 80 * 3], 100, 80).unwrap();
        let mut hand = [[0.5, 0.5, 0.]; 21];
        assert!(frame.follow(&hand).is_none());
        hand[0][0] = 0.3;
        hand[9][0] = 0.7;
        let next = frame.follow(&hand).unwrap();
        assert_eq!(next.center, [50., 40.]);
        assert!(next.project(0., -0.25)[0] > 50.);
        hand[9][1] = f32::NAN;
        assert!(frame.follow(&hand).is_none());
    }

    #[test]
    fn detector_anchors_switch_grids_and_end_inside_the_image() {
        assert_eq!(anchor(0, 192), [4., 4.]);
        assert_eq!(anchor(1, 192), [4., 4.]);
        assert_eq!(anchor(2, 192), [12., 4.]);
        assert_eq!(anchor(1151, 192), [188., 188.]);
        assert_eq!(anchor(1152, 192), [8., 8.]);
        assert_eq!(anchor(1157, 192), [8., 8.]);
        assert_eq!(anchor(2015, 192), [184., 184.]);
        assert_eq!(anchor(895, 128), [120., 120.]);
    }

    #[test]
    fn invalid_frames_fail_before_accessing_pixels() {
        assert!(Frame::new(&[], 0, 0).is_err());
        assert!(Frame::new(&[1; 5], 1, 2).is_err());
        assert!(Frame::new(&[], usize::MAX, usize::MAX).is_err());
    }

    #[test]
    fn rotation_projects_back_to_the_original_pixel() {
        let rgb = [255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255];
        let frame = Frame::new(&rgb, 2, 2).unwrap();
        let crop = Crop {
            cos: 0.,
            sin: 1.,
            ..frame.square()
        };
        let mut pixels = [0.; 12];
        frame.sample(&mut pixels, crop, 2, false);
        assert_eq!(crop.project(-0.25, -0.25), [1.5, 0.5]);
        assert_eq!(&pixels[..3], &[0., 1., 0.]);
        assert_eq!(&pixels[9..], &[0., 0., 1.]);
        let mut center = [0.; 3];
        frame.sample(&mut center, crop, 1, false);
        assert_eq!(center, [0.5; 3]);
    }

    #[test]
    fn wide_frames_are_padded_with_black_for_signed_inputs() {
        let frame = Frame::new(&[255; 24], 4, 2).unwrap();
        let mut pixels = [0.; 48];
        frame.sample(&mut pixels, frame.square(), 4, true);
        assert_eq!(&pixels[..12], &[-1.; 12]);
        assert_eq!(&pixels[12..36], &[1.; 24]);
        assert_eq!(&pixels[36..], &[-1.; 12]);
    }

    #[test]
    fn hand_score_changes_do_not_swap_control_during_a_drag() {
        let left = [[0.1, 0.4, 0.]; 21];
        let right = [[0.9, 0.4, 0.]; 21];
        let mut frame = Observation {
            hand: Some(right),
            other_hand: Some(left),
            mouth: None,
        };
        frame.choose_primary(Some([0.15, 0.4, 0.]));
        assert_eq!(frame.hand, Some(left));
        assert_eq!(frame.other_hand, Some(right));
        frame.other_hand = None;
        frame.choose_primary(Some(right[9]));
        assert!(frame.hand.is_none());
    }

    #[test]
    fn mouth_ratio_rejects_profiles_and_degenerate_landmarks() {
        let mut face = [0.; 478 * 3];
        assert_eq!(mouth(&face), None);
        for (i, x, y) in [
            (33, 50., 60.),
            (263, 150., 60.),
            (1, 100., 95.),
            (61, 75., 130.),
            (291, 125., 130.),
            (13, 100., 130.),
            (14, 100., 140.),
        ] {
            face[3 * i] = x;
            face[3 * i + 1] = y;
        }
        assert_eq!(mouth(&face), Some((0.2, true)));
        face[3 * 14 + 1] = 130.;
        assert_eq!(mouth(&face), Some((0., true)));
        face[3] = 140.;
        assert_eq!(mouth(&face), Some((0., false)));
        face[3] = 100.;
        face[3 * 33 + 2] = -90.;
        assert_eq!(mouth(&face), Some((0., false)));
        face[3 * 14 + 1] = f32::NAN;
        assert_eq!(mouth(&face), None);
    }
}
