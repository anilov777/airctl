use std::time::{Duration, Instant};

pub type Point = (i32, i32);
pub const TICK: Duration = Duration::from_millis(2);

struct Motion {
    from: Point,
    to: Point,
    start: Instant,
    duration: Duration,
}

/// One destination at a time. New measurements replace unfinished motion.
#[derive(Default)]
pub struct Pointer {
    last: Option<(Point, Instant)>,
    motion: Option<Motion>,
}

impl Pointer {
    pub fn moving(&self) -> bool {
        self.motion.is_some()
    }

    pub fn target(&mut self, to: Point, now: Instant, smoothing: u8) -> Option<Point> {
        self.motion = None;
        let Some((from, then)) = self.last.replace((to, now)) else {
            return Some(to);
        };
        let interval = now.saturating_duration_since(then);
        if from == to {
            return None;
        }
        if smoothing == 0 || interval >= Duration::from_millis(100) {
            return Some(to);
        }
        // Shorten fast sweeps so smoothing cannot add a long tail. At 70%
        // the time budget is roughly 21 pixels of travel at the current speed.
        let pixels = from.0.abs_diff(to.0).max(from.1.abs_diff(to.1));
        let frame = interval.min(Duration::from_millis(50));
        let budget = (frame * 30 / pixels.max(30)).max(Duration::from_millis(10).min(frame));
        let duration = (budget * u32::from(smoothing) / 100).max(TICK);
        self.motion = Some(Motion {
            from,
            to,
            start: now,
            duration,
        });
        self.last = Some((from, now));
        self.step(now)
    }

    pub fn step(&mut self, now: Instant) -> Option<Point> {
        let m = self.motion.as_ref()?;
        let elapsed = now.saturating_duration_since(m.start) + TICK;
        let t = (elapsed.as_secs_f64() / m.duration.as_secs_f64()).min(1.);
        let mix = |a: i32, b: i32| (a as f64 + (b as f64 - a as f64) * t).round() as i32;
        let point = (mix(m.from.0, m.to.0), mix(m.from.1, m.to.1));
        let previous = self.last.replace((point, m.start));
        if point == m.to {
            self.motion = None;
        }
        Some(point).filter(|&p| previous.is_none_or(|(last, _)| p != last))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_stays_between_observed_points_and_stops_at_the_target() {
        let start = Instant::now();
        for dt in [8, 16, 33, 50, 80] {
            let mut p = Pointer::default();
            let mut last = (-150, 50);
            assert_eq!(p.target(last, start, 70), Some(last));
            let now = start + Duration::from_millis(dt);
            let first = p.target((-125, 25), now, 70);
            let mut changes = 0;
            for i in 0..=25 {
                let next = if i == 0 {
                    first
                } else {
                    p.step(now + TICK * i)
                };
                if let Some((x, y)) = next {
                    assert!(x > last.0 && x <= -125 && y < last.1 && y >= 25);
                    changes += 1;
                    last = (x, y);
                }
            }
            assert_eq!(last, (-125, 25));
            assert!(!p.moving());
            if dt >= 33 {
                assert!(changes >= 10);
            }
        }
    }

    #[test]
    fn reversal_replaces_the_old_target_and_direct_mode_never_coasts() {
        let start = Instant::now();
        let mut p = Pointer::default();
        p.target((0, 0), start, 100);
        let t = start + Duration::from_millis(50);
        let (x, _) = p.target((100, 0), t, 100).unwrap();
        assert!(x < 100);
        let (back, _) = p.target((-100, 0), t + TICK, 100).unwrap();
        assert!(back < x);
        assert_eq!(p.target((80, 1), t + 2 * TICK, 0), Some((80, 1)));
        assert_eq!(p.step(t + 3 * TICK), None);
        assert_eq!(
            p.target((50, 1), t + Duration::from_secs(1), 100),
            Some((50, 1))
        );
        assert!(!p.moving());
    }
}
