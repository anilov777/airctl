use super::{Hand, distance};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finger {
    Index,
    Middle,
}

impl Finger {
    pub fn tip(self) -> usize {
        match self {
            Self::Index => 8,
            Self::Middle => 12,
        }
    }
}

pub(super) enum Event {
    Hold,
    Dip(Finger),
    Click(Finger),
    Cancel,
}

#[derive(Clone, Copy)]
struct Pose {
    knuckle: [f32; 3],
    palm: f32,
    // Fingertip reach in the image and depth relative to its own knuckle.
    tips: [[f32; 2]; 2],
    outer: [bool; 2],
    time: Duration,
}

impl Pose {
    fn dip(self, current: Self, finger: Finger) -> f32 {
        let i = if finger == Finger::Index { 0 } else { 1 };
        let [reach, depth] = self.tips[i];
        let [r, z] = current.tips[i];
        (reach - r).max(depth - z)
    }

    fn stable(self, current: Self) -> bool {
        self.outer == current.outer
            && distance(self.knuckle, current.knuckle) < 0.18 * self.palm
            && (current.palm - self.palm).abs() < 0.16 * self.palm
    }
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Ready(Pose),
    Down {
        rest: Pose,
        finger: Finger,
        start: Duration,
        last: Duration,
        peak: f32,
        confirmed: bool,
    },
}

#[derive(Default)]
pub(super) struct Taps(Phase);

impl Taps {
    pub(super) fn pending(&self) -> Option<Finger> {
        match self.0 {
            Phase::Down { finger, .. } => Some(finger),
            _ => None,
        }
    }

    pub(super) fn update(
        &mut self,
        h: &Hand,
        palm: f32,
        extended: [bool; 4],
        time: Duration,
    ) -> Option<Event> {
        let pose = Pose {
            knuckle: h[9],
            palm,
            tips: [8, 12].map(|tip| {
                let base = h[tip - 3];
                [distance(h[tip], base) / palm, (h[tip][2] - base[2]) / palm]
            }),
            outer: [extended[2], extended[3]],
            time,
        };
        let open = extended[0] && extended[1];
        match self.0 {
            Phase::Idle => {}
            Phase::Ready(rest) => {
                let index = rest.dip(pose, Finger::Index);
                let middle = rest.dip(pose, Finger::Middle);
                let (finger, peak) = if index > middle {
                    (Finger::Index, index)
                } else {
                    (Finger::Middle, middle)
                };
                let stable = rest.stable(pose)
                    && time.saturating_sub(rest.time) <= Duration::from_millis(120);
                let other = index.min(middle).abs();
                if stable && peak >= 0.075 && other < 0.10 && (index - middle).abs() > 0.055 {
                    self.0 = Phase::Down {
                        rest,
                        finger,
                        start: time,
                        last: time,
                        peak,
                        confirmed: false,
                    };
                    return Some(Event::Dip(finger));
                }
                // Freeze from the first small bend, before a click is certain.
                if stable && open && (0.025..0.075).contains(&peak) && other < 0.03 {
                    self.0 = Phase::Ready(Pose { time, ..rest });
                    return Some(Event::Hold);
                }
            }
            Phase::Down {
                rest,
                finger,
                start,
                last,
                peak,
                confirmed,
            } => {
                let other = match finger {
                    Finger::Index => Finger::Middle,
                    Finger::Middle => Finger::Index,
                };
                let held = time.saturating_sub(start);
                let dip = rest.dip(pose, finger);
                if !rest.stable(pose)
                    || rest.dip(pose, other).abs() > 0.12
                    || time.saturating_sub(last) > Duration::from_millis(120)
                    || held > Duration::from_millis(320)
                {
                    self.0 = Phase::Idle;
                    return Some(Event::Cancel);
                }
                if dip <= 0.06 {
                    self.0 = if open {
                        Phase::Ready(pose)
                    } else {
                        Phase::Idle
                    };
                    return Some(
                        if open && confirmed && peak >= 0.18 && held >= Duration::from_millis(32) {
                            Event::Click(finger)
                        } else {
                            Event::Cancel
                        },
                    );
                }
                self.0 = Phase::Down {
                    rest,
                    finger,
                    start,
                    last: time,
                    peak: peak.max(dip),
                    confirmed: confirmed || (dip >= 0.065 && time > start),
                };
                return Some(Event::Dip(finger));
            }
        }
        self.0 = if open {
            Phase::Ready(pose)
        } else {
            Phase::Idle
        };
        None
    }
}
