use std::time::{Duration, Instant};

const OPEN_AFTER: Duration = Duration::from_millis(150);
const CLOSE_AFTER: Duration = Duration::from_millis(400);
// A single frozen frame must never keep the microphone gate open.
const MAX_FRAME_GAP: Duration = CLOSE_AFTER;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    Discard,
    Buffer { confirmed: bool, until: Instant },
    Finish { next: Option<Instant> },
}

#[derive(Default)]
enum Phase {
    #[default]
    Closed,
    Opening(Instant),
    Listening,
    Closing(Instant),
}

#[derive(Default)]
pub(crate) struct Gate {
    phase: Phase,
    last: Option<Instant>,
}

impl Gate {
    pub(crate) fn observe(
        &mut self,
        mouth: Option<(f32, bool)>,
        threshold: f32,
        now: Instant,
    ) -> Decision {
        let Some((ratio, true)) = mouth.filter(|(ratio, _)| ratio.is_finite()) else {
            *self = Self::default();
            return Decision::Discard;
        };
        if !threshold.is_finite()
            || threshold <= 0.0
            || self.last.is_some_and(|last| {
                now.checked_duration_since(last)
                    .is_none_or(|gap| gap > MAX_FRAME_GAP)
            })
        {
            *self = Self::default();
            return Decision::Discard;
        }

        self.last = Some(now);
        let mut until = now + MAX_FRAME_GAP;
        self.phase = match (&self.phase, ratio > threshold) {
            (Phase::Closing(end), open) if now >= *end => {
                self.phase = if open {
                    Phase::Opening(now)
                } else {
                    Phase::Closed
                };
                return Decision::Finish {
                    next: open.then_some(until),
                };
            }
            (Phase::Closed | Phase::Opening(_), false) => {
                self.phase = Phase::Closed;
                return Decision::Discard;
            }
            (Phase::Closed, true) => Phase::Opening(now),
            (Phase::Opening(start), true) if now - *start < OPEN_AFTER => Phase::Opening(*start),
            (_, true) => Phase::Listening,
            (Phase::Listening, false) => Phase::Closing(now + CLOSE_AFTER),
            (Phase::Closing(end), false) => {
                until = until.min(*end);
                Phase::Closing(*end)
            }
        };
        Decision::Buffer {
            confirmed: !matches!(self.phase, Phase::Opening(_)),
            until,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const OPEN: Option<(f32, bool)> = Some((0.3, true));
    const SHUT: Option<(f32, bool)> = Some((0.1, true));

    #[test]
    fn respects_both_boundaries_and_reopens_without_splitting_words() {
        let mut gate = Gate::default();
        let start = Instant::now();
        let mut observe = |ms, mouth| gate.observe(mouth, 0.1, start + Duration::from_millis(ms));
        for ms in [0, 149] {
            assert!(matches!(
                observe(ms, OPEN),
                Decision::Buffer {
                    confirmed: false,
                    ..
                }
            ));
        }
        for (ms, mouth) in [
            (150, OPEN),
            (190, SHUT),
            (500, SHUT),
            (589, OPEN),
            (600, SHUT),
            (900, SHUT),
            (999, SHUT),
        ] {
            assert!(matches!(
                observe(ms, mouth),
                Decision::Buffer {
                    confirmed: true,
                    ..
                }
            ));
        }
        assert_eq!(observe(1000, SHUT), Decision::Finish { next: None });
        assert_eq!(observe(1001, SHUT), Decision::Discard);
    }

    #[test]
    fn a_slow_camera_closes_on_the_first_frame_at_the_deadline() {
        let mut gate = Gate::default();
        let start = Instant::now();
        gate.observe(OPEN, 0.1, start);
        gate.observe(OPEN, 0.1, start + Duration::from_millis(200));
        let shut = start + Duration::from_millis(400);
        assert_eq!(
            gate.observe(SHUT, 0.1, shut),
            Decision::Buffer {
                confirmed: true,
                until: shut + CLOSE_AFTER
            }
        );
        assert_eq!(
            gate.observe(SHUT, 0.1, shut + CLOSE_AFTER),
            Decision::Finish { next: None }
        );
    }

    #[test]
    fn short_openings_never_accumulate() {
        let start = Instant::now();
        let mut gate = Gate::default();
        for ms in (0..10_000).step_by(200) {
            let now = start + Duration::from_millis(ms);
            assert!(matches!(
                gate.observe(OPEN, 0.1, now),
                Decision::Buffer {
                    confirmed: false,
                    ..
                }
            ));
            assert_eq!(
                gate.observe(SHUT, 0.1, now + Duration::from_millis(149)),
                Decision::Discard
            );
        }
    }

    #[test]
    fn stale_invalid_or_sideways_frames_cancel_a_live_recording() {
        let start = Instant::now();
        for (ms, invalid) in [
            (220, None),
            (220, Some((0.4, false))),
            (220, Some((f32::NAN, true))),
            (601, OPEN),
            (1, OPEN),
        ] {
            let mut gate = Gate::default();
            gate.observe(OPEN, 0.1, start);
            gate.observe(OPEN, 0.1, start + Duration::from_millis(200));
            let now = start + Duration::from_millis(ms);
            assert_eq!(gate.observe(invalid, 0.1, now), Decision::Discard);
            assert!(matches!(
                gate.observe(OPEN, 0.1, now),
                Decision::Buffer {
                    confirmed: false,
                    ..
                }
            ));
        }
    }
}
