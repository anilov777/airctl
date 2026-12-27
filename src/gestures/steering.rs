use super::{Hand, palm_size};
use std::time::Duration;

/// Steering measures a finger against its own knuckle. Moving the whole
/// hand or bringing it closer to the camera should not move the pointer.
#[derive(Default)]
pub(super) struct Steering {
    center: Option<[f32; 2]>,
    last: Option<Duration>,
    start: Duration,
}

impl Steering {
    pub(super) fn ready(&self, time: Duration) -> bool {
        self.center.is_some() && time.saturating_sub(self.start) >= Duration::from_millis(120)
    }

    pub(super) fn travel(&mut self, h: &Hand, time: Duration) -> [f32; 2] {
        let size = palm_size(h);
        let finger = [(h[5][0] - h[8][0]) / size, (h[8][1] - h[5][1]) / size];
        let last = self.last.replace(time);
        if last.is_none_or(|t| time.saturating_sub(t) > Duration::from_millis(160)) {
            self.start = time;
        }
        // Give the user a moment to settle after raising or lowering a finger.
        if !self.ready(time) {
            self.center = Some(finger);
            return [0.; 2];
        }
        let center = self.center.unwrap_or(finger);
        let dt = time.saturating_sub(last.unwrap_or(time)).as_secs_f32();
        std::array::from_fn(|i| {
            let tilt = finger[i] - center[i];
            let speed = ((tilt.abs() - 0.075) / 0.37).clamp(0., 1.);
            tilt.signum() * speed.powf(1.5) * dt.min(0.08)
        })
    }
}
