use std::{f32::consts::TAU, time::Duration};

/// One Euro filter for one axis in camera coordinates. Slow motion gets
/// stronger smoothing. Fast motion raises the cutoff to limit cursor lag.
pub struct OneEuro {
    min_cutoff: f32,
    beta: f32,
    last: Option<(Duration, f32)>,
    speed: f32,
    path_speed: f32,
    last_step: f32,
    output: f32,
}

fn alpha(cutoff: f32, seconds: f32) -> f32 {
    let k = TAU * cutoff * seconds;
    k / (1.0 + k)
}

impl OneEuro {
    pub fn new(min_cutoff: f32, beta: f32) -> Self {
        Self {
            min_cutoff,
            beta,
            last: None,
            speed: 0.0,
            path_speed: 0.0,
            last_step: 0.0,
            output: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.last = None;
    }

    pub fn sample(&mut self, value: f32, now: Duration) -> f32 {
        if let Some((then, previous)) = self.last {
            let dt = now.saturating_sub(then).as_secs_f32();
            if dt == 0.0 {
                return self.output;
            }
            let step = value - previous;
            let speed = step / dt;
            let weight = alpha(1.0, dt);
            self.speed += weight * (speed - self.speed);
            self.path_speed += weight * (speed.abs() - self.path_speed);
            // Small tremors stay filtered. A growing gap means the finger is
            // deliberately moving, even before the speed estimate catches up.
            let error = (value - self.output).abs();
            let gap = (error - 0.006).max(0.);
            // Reversals cancel out in speed but add up in path_speed. Only
            // loosen the filter when most of the travel is in one direction.
            let travel = if self.last_step * step > 0.
                && self.speed.abs() > 0.7 * self.path_speed
                && (0.003..0.12).contains(&dt)
            {
                step.abs()
                    .min(self.last_step.abs())
                    .min((error - 0.003).max(0.))
            } else {
                0.
            };
            let cutoff = self.min_cutoff
                + self.beta * (self.speed.abs() + 55. * gap + 0.9 * (travel / dt).min(0.25) / dt);
            self.output += alpha(cutoff, dt) * (value - self.output);
            self.last_step = step;
        } else {
            self.output = value;
            self.speed = 0.0;
            self.path_speed = 0.0;
            self.last_step = 0.;
        }
        self.last = Some((now, value));
        self.output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reduces_stationary_jitter_but_follows_a_swipe() {
        let mut filter = OneEuro::new(1.1, 12.0);
        filter.sample(0.5, Duration::ZERO);
        let mut raw = 0.0;
        let mut smooth = 0.0;
        for i in 1..=90 {
            let x = if i % 2 == 0 { 0.505 } else { 0.495 };
            let y = filter.sample(x, Duration::from_millis(33 * i));
            raw += (x - 0.5).powi(2);
            smooth += (y - 0.5).powi(2);
        }
        assert!(smooth < raw / 25.0);
        assert!(filter.sample(0.95, Duration::from_millis(33 * 91)) > 0.86);
    }

    #[test]
    fn slow_camera_sweep_stays_within_half_a_frame_on_average() {
        let mut f = OneEuro::new(1.1, 12.);
        let mut error = 0.;
        for i in 0..40 {
            let x = 0.5 + i as f32 * 0.01;
            let y = f.sample(x, Duration::from_millis(i * 50));
            assert!(y <= x);
            error += x - y;
        }
        assert!(error / 39. < 0.005);
    }

    #[test]
    fn slow_aiming_catches_up_without_amplifying_irregular_noise() {
        let mut filter = OneEuro::new(1.1, 12.);
        let mut seed = 1234u32;
        let mut variance = 0.;
        for i in 0..1000 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let x = 0.5 + 0.016 * (seed as f32 / u32::MAX as f32 - 0.5);
            let y = filter.sample(x, Duration::from_millis(i * 16));
            variance += (y - 0.5).powi(2);
        }
        assert!((variance / 1000.).sqrt() < 0.002);
        filter.reset();
        let mut lag = 0.;
        for i in 0..40 {
            let x = 0.5 + i as f32 * 0.0027;
            let y = filter.sample(x, Duration::from_millis(i * 50));
            lag += x - y;
        }
        assert!(lag / 39. < 0.002);
    }

    #[test]
    fn repeated_time_is_stable_and_reset_forgets_the_old_position() {
        let mut filter = OneEuro::new(1.1, 12.0);
        let t = Duration::from_millis(1);
        assert_eq!(filter.sample(0.2, t), 0.2);
        assert_eq!(filter.sample(0.4, t), 0.2);
        assert_eq!(filter.sample(0.9, Duration::ZERO), 0.2);
        filter.reset();
        assert_eq!(filter.sample(0.8, t), 0.8);
    }
}
