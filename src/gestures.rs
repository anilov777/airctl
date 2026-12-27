use crate::filter::OneEuro;
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[path = "gestures/steering.rs"]
mod steering;
#[path = "gestures/tap.rs"]
mod tap;
pub use tap::Finger;

pub type Hand = [[f32; 3]; 21];

#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GestureConfig {
    pub palm_cursor: bool,
    /// Fraction of palm size at which a pinch begins.
    pub pinch: f32,
    /// Movement multiplier around the middle of the camera image.
    pub sensitivity: f32,
    /// Percentage of the last frame interval used for cursor travel.
    pub smoothing: u8,
    pub air_taps: bool,
    pub min_cutoff: f32,
    pub beta: f32,
    /// Fraction of image height per wheel step.
    pub scroll_step: f32,
}

impl Default for GestureConfig {
    fn default() -> Self {
        Self {
            palm_cursor: false,
            pinch: 0.24,
            sensitivity: 1.45,
            smoothing: 70,
            air_taps: true,
            min_cutoff: 1.1,
            beta: 12.0,
            scroll_step: 0.04,
        }
    }
}

impl GestureConfig {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !(0.05..=0.5).contains(&self.pinch) {
            return Err("pinch must be between 0.05 and 0.5");
        }
        if !(0.1..=5.0).contains(&self.sensitivity) {
            return Err("sensitivity must be between 0.1 and 5");
        }
        if self.smoothing > 100 {
            return Err("smoothing must be between 0 and 100");
        }
        if !(0.1..=60.0).contains(&self.min_cutoff) || !(0.0..=100.0).contains(&self.beta) {
            return Err("min_cutoff must be between 0.1 and 60 and beta between 0 and 100");
        }
        if !(0.005..=0.5).contains(&self.scroll_step) {
            return Err("scroll_step must be between 0.005 and 0.5");
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Action {
    Move(i32, i32),
    LeftClick,
    LeftDown,
    LeftUp,
    RightClick,
    Scroll(i32),
    ZoomIn,
    ZoomOut,
    TogglePause,
}

#[derive(Clone, Copy)]
enum Mode {
    Ready,
    Pinching(Pinch),
    Dragging,
    RightPending(Duration),
    Right,
    VSign([f32; 2]),
    Scrolling(f32),
    Fist(Duration),
    HeldFist,
    WaitForRelease,
}

#[derive(Clone, Copy)]
struct Pinch {
    start: Duration,
    tip: [f32; 3],
    knuckle: [f32; 3],
    confirmed: bool,
}

impl Pinch {
    fn moving_together(self, h: &Hand, palm: f32) -> bool {
        let dx = h[9][0] - self.knuckle[0];
        let dy = h[9][1] - self.knuckle[1];
        let travel = dx.hypot(dy);
        // Curling a finger moves its tip. A drag also carries the palm along.
        let along = (h[8][0] - self.tip[0]) * dx + (h[8][1] - self.tip[1]) * dy;
        travel >= 0.16 * palm && along >= 0.12 * palm * travel
    }
}

#[derive(Clone, Copy)]
struct Zoom {
    span: f32,
    scale: f32,
    time: Duration,
}

pub(crate) fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

pub(crate) fn palm_size(h: &Hand) -> f32 {
    distance(h[5], h[17]).max(distance(h[0], h[9]))
}

// Require both a straight finger and a tip pointing away from the wrist.
// Comparing lengths keeps this independent of hand rotation and handedness.
pub(crate) fn extended(hand: &Hand, tip: usize) -> bool {
    let base = hand[tip - 3];
    let joint = hand[tip - 2];
    let end = hand[tip];
    distance(end, hand[0]) > distance(joint, hand[0])
        && distance(base, end) > 0.82 * (distance(base, joint) + distance(joint, end))
}

pub struct Gestures {
    config: GestureConfig,
    x: OneEuro,
    y: OneEuro,
    mode: Mode,
    taps: tap::Taps,
    steering: Option<steering::Steering>,
    zoom: Option<Zoom>,
    pointer: Option<[f32; 2]>,
    sample: Option<[f32; 2]>,
    label: &'static str,
}

impl Gestures {
    pub fn new(config: GestureConfig) -> Self {
        Self {
            config,
            x: OneEuro::new(config.min_cutoff, config.beta),
            y: OneEuro::new(config.min_cutoff, config.beta),
            mode: Mode::Ready,
            taps: tap::Taps::default(),
            steering: None,
            zoom: None,
            pointer: None,
            sample: None,
            label: "No hand",
        }
    }

    /// Preserve a held fist or pinch until the hand opens after a reload.
    pub fn reconfigure(&mut self, config: GestureConfig) {
        self.config = config;
        self.x = OneEuro::new(config.min_cutoff, config.beta);
        self.y = OneEuro::new(config.min_cutoff, config.beta);
    }

    pub fn label(&self) -> &'static str {
        self.label
    }

    pub fn set_sensitivity(&mut self, sensitivity: f32) {
        self.config.sensitivity = sensitivity;
    }

    pub fn set_air_taps(&mut self, enabled: bool) {
        self.config.air_taps = enabled;
    }

    pub fn set_steering(&mut self, enabled: bool) {
        self.steering = enabled.then(steering::Steering::default);
        self.reanchor();
    }

    pub fn use_pointer(&mut self, (x, y): (i32, i32), bounds: Bounds) {
        let fraction = |p: i32, start: i32, size: i32| {
            ((p as f32 - start as f32) / (size - 1).max(1) as f32).clamp(0., 1.)
        };
        self.pointer = Some([
            fraction(x, bounds.x, bounds.width),
            fraction(y, bounds.y, bounds.height),
        ]);
    }

    pub fn pending_tap(&self) -> Option<Finger> {
        self.taps.pending()
    }

    fn reanchor(&mut self) {
        if let Some(steering) = &mut self.steering {
            *steering = steering::Steering::default();
        }
        self.x.reset();
        self.y.reset();
        self.sample = None;
    }

    /// A lost or interrupted gesture must never click or leave a button down.
    pub fn reset(&mut self) -> Vec<Action> {
        self.taps = tap::Taps::default();
        self.zoom = None;
        self.reanchor();
        self.pointer = None;
        self.label = "No hand";
        let release = matches!(self.mode, Mode::Dragging);
        self.mode = match self.mode {
            Mode::Ready | Mode::VSign(_) | Mode::Scrolling(_) | Mode::Fist(_) => Mode::Ready,
            Mode::HeldFist => Mode::HeldFist,
            _ => Mode::WaitForRelease,
        };
        if release {
            vec![Action::LeftUp]
        } else {
            Vec::new()
        }
    }

    fn cursor(&mut self, hand: &Hand, now: Duration, bounds: Bounds) -> Action {
        let point = hand[if self.config.palm_cursor { 9 } else { 8 }];
        let sensitivity = self.config.sensitivity;
        let sample = [
            self.x.sample(1. - point[0], now),
            self.y.sample(point[1], now),
        ];
        let previous = self.sample.unwrap_or(if self.pointer.is_some() {
            sample
        } else {
            [0.5; 2]
        });
        self.sample = Some(sample);
        self.move_by(
            [sample[0] - previous[0], sample[1] - previous[1]],
            sensitivity,
            bounds,
        )
    }

    fn move_by(&mut self, travel: [f32; 2], sensitivity: f32, bounds: Bounds) -> Action {
        let origin = self.pointer.unwrap_or([0.5; 2]);
        let pointer = std::array::from_fn(|i| (origin[i] + travel[i] * sensitivity).clamp(0., 1.));
        self.pointer = Some(pointer);
        let position = |fraction: f32, origin: i32, size: i32| {
            origin.saturating_add((fraction * (size - 1) as f32).round() as i32)
        };
        Action::Move(
            position(pointer[0], bounds.x, bounds.width),
            position(pointer[1], bounds.y, bounds.height),
        )
    }

    pub fn change_mode(&mut self) -> Vec<Action> {
        let pointer = self.pointer;
        let release = self.reset();
        self.pointer = pointer;
        self.mode = Mode::WaitForRelease;
        release
    }

    pub fn pair(
        &mut self,
        a: &Hand,
        b: &Hand,
        now: Duration,
        paused: bool,
        bounds: Bounds,
    ) -> Vec<Action> {
        let previous = self.zoom;
        let gap = |h: &Hand| {
            let palm = palm_size(h);
            if palm >= 0.01 && palm.is_finite() && h.iter().flatten().all(|p| p.is_finite()) {
                distance(h[4], h[8]) / palm
            } else {
                f32::INFINITY
            }
        };
        let threshold = self.config.pinch * if previous.is_some() { 1.45 } else { 1. };
        let first = gap(a);
        let second = gap(b);
        let both = first <= threshold && second <= threshold;
        if previous.is_none() && !both {
            // The two pinches seldom close in the same frame.
            if first <= threshold
                && second < threshold * 1.6
                && !paused
                && matches!(
                    self.mode,
                    Mode::Ready | Mode::Pinching(_) | Mode::WaitForRelease
                )
            {
                let actions = self.change_mode();
                self.label = "Waiting for second pinch";
                return actions;
            }
            return self.update(Some(a), now, bounds, paused);
        }
        let mut actions = self.change_mode();
        self.label = if paused { "Paused" } else { "Release" };
        if paused || !both {
            return actions;
        }
        let current = Zoom {
            span: distance(a[8], b[8]),
            scale: (palm_size(a) + palm_size(b)) * 0.5,
            time: now,
        };
        let anchor = previous.unwrap_or(current);
        let change = current.span - anchor.span;
        // Moving toward the camera enlarges both palms and their separation.
        let relative = current.span - anchor.span * current.scale / anchor.scale;
        self.label = "Zoom ready";
        if change.abs() >= 0.055
            && relative * change.signum() >= 0.025
            && now.saturating_sub(anchor.time) >= Duration::from_millis(100)
        {
            if change > 0. {
                self.label = "Zoom in";
                actions.push(Action::ZoomIn);
            } else {
                self.label = "Zoom out";
                actions.push(Action::ZoomOut);
            }
            self.zoom = Some(current);
        } else {
            self.zoom = Some(anchor);
        }
        actions
    }

    /// Pass unmirrored camera coordinates and a monotonic time. A positive
    /// wheel step scrolls down. Keep calling this while paused to allow resume.
    pub fn update(
        &mut self,
        hand: Option<&Hand>,
        now: Duration,
        bounds: Bounds,
        paused: bool,
    ) -> Vec<Action> {
        let Some(h) = hand else {
            let pointer = self.pointer;
            let actions = self.reset();
            self.pointer = pointer;
            return actions;
        };
        self.zoom = None;
        let palm = palm_size(h);
        if !h.iter().flatten().all(|v| v.is_finite()) || !palm.is_finite() || palm < 0.01 {
            return self.reset();
        }
        let fingers = [8, 12, 16, 20].map(|tip| extended(h, tip));
        if fingers == [false; 4] {
            self.label = "Fist";
            match self.mode {
                Mode::HeldFist => {}
                Mode::Fist(start) => {
                    if now.saturating_sub(start) >= Duration::from_millis(1500) {
                        self.mode = Mode::HeldFist;
                        return vec![Action::TogglePause];
                    }
                }
                _ => {
                    let actions = self.change_mode();
                    self.label = "Fist";
                    self.mode = Mode::Fist(now);
                    return actions;
                }
            }
            return Vec::new();
        }

        let index = distance(h[4], h[8]);
        let middle = distance(h[4], h[12]);
        let pinch = self.config.pinch * palm;
        let release = pinch * 1.45;
        // Leave room for a close two-finger pointing pose with air taps on.
        let spread = if self.steering.is_some() {
            0.5
        } else if self.config.air_taps {
            0.30
        } else {
            0.22
        };
        let scrolling =
            fingers == [true, true, false, false] && distance(h[8], h[12]) > palm * spread;
        if paused || bounds.width < 1 || bounds.height < 1 {
            let actions = self.reset();
            self.mode = if index <= release || middle <= release {
                Mode::WaitForRelease
            } else {
                Mode::Ready
            };
            self.label = if paused { "Paused" } else { "No display" };
            return actions;
        }

        // Cancel competing pinches before committing to either button.
        // Once dragging, only releasing the index pinch should drop the item.
        if !matches!(self.mode, Mode::Dragging) && index <= pinch && middle <= pinch {
            let actions = self.change_mode();
            self.label = "Separate fingers";
            return actions;
        }
        match self.mode {
            Mode::Pinching(_) if middle <= pinch && middle < index => {
                self.mode = Mode::WaitForRelease;
                self.label = "Release";
                return Vec::new();
            }
            Mode::Pinching(_) | Mode::Dragging if index > release => {
                let dragging = matches!(self.mode, Mode::Dragging);
                let tap = matches!(self.mode, Mode::Pinching(p)
                    if p.confirmed && now.saturating_sub(p.start) >= Duration::from_millis(32));
                self.reanchor();
                if !dragging && (middle <= release || scrolling) {
                    self.mode = Mode::WaitForRelease;
                    self.label = "Release";
                    return Vec::new();
                }
                self.mode = if middle > release {
                    Mode::Ready
                } else {
                    Mode::WaitForRelease
                };
                if !dragging && !tap {
                    self.label = "Release";
                    return Vec::new();
                }
                self.label = if dragging { "Drop" } else { "Click" };
                return vec![if dragging {
                    Action::LeftUp
                } else {
                    Action::LeftClick
                }];
            }
            Mode::Pinching(mut p) => {
                let held = now.saturating_sub(p.start);
                let moving = held >= Duration::from_millis(70) && p.moving_together(h, palm);
                if moving || held > Duration::from_millis(250) {
                    self.mode = Mode::Dragging;
                    self.label = "Drag";
                    if moving && self.pointer.is_some() {
                        let initial = if self.config.palm_cursor {
                            p.knuckle
                        } else {
                            p.tip
                        };
                        self.sample = Some([1. - initial[0], initial[1]]);
                    }
                    return vec![Action::LeftDown, self.cursor(h, now, bounds)];
                }
                p.confirmed = true;
                self.mode = Mode::Pinching(p);
                self.label = "Release to click";
                return Vec::new();
            }
            Mode::Dragging => return vec![self.cursor(h, now, bounds)],
            Mode::RightPending(start) => {
                if middle <= release && fingers[1] && middle < index {
                    if now.saturating_sub(start) >= Duration::from_millis(40) {
                        self.mode = Mode::Right;
                        self.label = "Right click";
                        return vec![Action::RightClick];
                    }
                    return Vec::new();
                }
                if index <= release || middle <= release {
                    self.mode = Mode::WaitForRelease;
                    self.label = "Release";
                    return Vec::new();
                }
            }
            Mode::Right if middle <= release && fingers[1] => return Vec::new(),
            Mode::Right | Mode::WaitForRelease | Mode::Fist(_) | Mode::HeldFist => {
                // When pointing, the folded middle finger often rests on the thumb.
                if index <= release
                    || (middle <= release && (fingers[1] || self.steering.is_none()))
                {
                    self.mode = Mode::WaitForRelease;
                    self.label = "Release";
                    return Vec::new();
                }
            }
            Mode::Ready | Mode::VSign(_) | Mode::Scrolling(_) => {}
        }

        // A pinch takes priority. A dip must finish before scrolling begins.
        if self.config.air_taps
            && matches!(self.mode, Mode::Ready | Mode::VSign(_))
            && index > release
            && middle > release
        {
            if let Some(event) = self.taps.update(h, palm, fingers, now) {
                self.reanchor();
                self.mode = Mode::Ready;
                let (label, action) = match event {
                    tap::Event::Hold => ("Hold still", None),
                    tap::Event::Dip(Finger::Index) => ("Lift index for left click", None),
                    tap::Event::Dip(Finger::Middle) => ("Lift middle for right click", None),
                    tap::Event::Cancel => ("Move", None),
                    tap::Event::Click(Finger::Index) => ("Left click", Some(Action::LeftClick)),
                    tap::Event::Click(Finger::Middle) => ("Right click", Some(Action::RightClick)),
                };
                self.label = label;
                return action.into_iter().collect();
            }
        } else {
            self.taps = tap::Taps::default();
        }
        if index <= pinch {
            self.reanchor();
            self.mode = Mode::Pinching(Pinch {
                start: now,
                tip: h[8],
                knuckle: h[9],
                confirmed: false,
            });
            self.label = "Pinch";
            return Vec::new();
        }
        if middle <= pinch && fingers[1] {
            self.reanchor();
            self.mode = Mode::RightPending(now);
            self.label = "Right pinch";
            return Vec::new();
        }
        if !scrolling && let Some(steering) = &mut self.steering {
            self.mode = Mode::Ready;
            // A second finger parks the cursor before either fingertip dips.
            if !fingers[0] || fingers[1] || index < release * 1.4 {
                self.reanchor();
                self.label = if fingers[0] && fingers[1] {
                    "Ready to click"
                } else {
                    "Hold still"
                };
                return Vec::new();
            }
            let travel = steering.travel(h, now);
            if travel == [0.; 2] {
                self.label = if steering.ready(now) {
                    "Resting"
                } else {
                    "Finding rest position"
                };
                return Vec::new();
            }
            self.label = "Steering";
            return vec![self.move_by(travel, self.config.sensitivity, bounds)];
        }
        if scrolling {
            let x = (h[8][0] + h[12][0]) / 2.;
            let y = (h[8][1] + h[12][1]) / 2.0;
            let step = self.config.scroll_step;
            let anchor = match self.mode {
                Mode::Scrolling(anchor) => anchor,
                Mode::VSign([ax, ay]) => {
                    let dx = (x - ax).abs();
                    let dy = (y - ay).abs();
                    if dx > dy && dx >= step * 0.5 {
                        if self.steering.is_some() {
                            self.mode = Mode::VSign([x, y]);
                            self.label = "Ready to click";
                            return Vec::new();
                        }
                        if self.sample.is_none() && self.pointer.is_some() {
                            let tip = h[if self.config.palm_cursor { 9 } else { 8 }];
                            self.sample = Some([1. - tip[0] + x - ax, tip[1] - y + ay]);
                        }
                        self.mode = Mode::VSign([x, y]);
                        self.label = "Move";
                        return vec![self.cursor(h, now, bounds)];
                    }
                    if dy < step || dy < dx * 1.2 {
                        return Vec::new();
                    }
                    self.reanchor();
                    ay
                }
                _ => {
                    self.reanchor();
                    self.mode = Mode::VSign([x, y]);
                    self.label = "Scroll ready";
                    return Vec::new();
                }
            };
            self.label = "Scroll";
            let delta = y - anchor;
            let ticks = (delta / step) as i32;
            if ticks != 0 {
                self.taps = tap::Taps::default();
                self.mode = Mode::Scrolling(y - delta % step);
                return vec![Action::Scroll(ticks.clamp(-5, 5))];
            }
            return Vec::new();
        }
        self.label = "Move";
        self.mode = Mode::Ready;
        vec![self.cursor(h, now, bounds)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action::*;

    const DESKTOP: Bounds = Bounds {
        x: -3840,
        y: -360,
        width: 6400,
        height: 2160,
    };

    fn open() -> Hand {
        let mut hand = [[0.5, 0.8, 0.0]; 21];
        hand[4] = [0.2, 0.5, 0.0];
        for (i, finger) in hand[5..].as_chunks_mut::<4>().0.iter_mut().enumerate() {
            for (j, p) in finger.iter_mut().enumerate() {
                *p = [0.4 + i as f32 * 0.1, 0.5 - j as f32 * 0.1, 0.0];
            }
        }
        hand
    }

    fn curled(count: usize) -> Hand {
        let mut h = open();
        for tip in [20, 16, 12, 8].into_iter().take(count) {
            h[tip][1] = 0.56;
        }
        h
    }

    fn pinch(tip: usize) -> Hand {
        let mut h = open();
        h[4] = h[tip];
        h
    }

    fn step(g: &mut Gestures, h: &Hand, ms: u64, paused: bool) -> Vec<Action> {
        g.update(Some(h), Duration::from_millis(ms), DESKTOP, paused)
    }

    fn shifted(mut hand: Hand, dx: f32, dy: f32) -> Hand {
        for p in &mut hand {
            p[0] += dx;
            p[1] += dy;
        }
        hand
    }

    #[test]
    fn dipping_one_finger_clicks_on_lift_and_keeps_the_original_target() {
        for dt in [16, 33, 50, 80] {
            for (tip, finger, click) in [
                (8, Finger::Index, LeftClick),
                (12, Finger::Middle, RightClick),
            ] {
                let mut g = Gestures::new(GestureConfig::default());
                let original = step(&mut g, &open(), 0, false);
                let mut down = open();
                down[tip][1] += 0.075;
                assert!(step(&mut g, &down, dt, false).is_empty());
                assert_eq!(g.pending_tap(), Some(finger));
                assert!(step(&mut g, &down, 2 * dt, false).is_empty());
                assert_eq!(step(&mut g, &open(), 3 * dt, false), [click]);
                assert_eq!(g.pending_tap(), None);
                assert_eq!(step(&mut g, &open(), 4 * dt, false), original);
            }
        }
    }

    #[test]
    fn depth_taps_work_in_a_rotated_hand_and_can_switch_buttons() {
        let mut g = Gestures::new(GestureConfig::default());
        let rest = open().map(|[x, y, z]| [y, 1. - x, z]);
        step(&mut g, &rest, 0, false);
        for (i, tip) in [8, 8, 12, 8].into_iter().enumerate() {
            let time = (i as u64) * 150;
            let mut h = rest;
            h[tip][2] -= 0.08;
            assert!(step(&mut g, &h, time + 50, false).is_empty());
            assert!(step(&mut g, &h, time + 100, false).is_empty());
            assert_eq!(
                step(&mut g, &rest, time + 150, false),
                [if tip == 8 { LeftClick } else { RightClick }]
            );
        }
    }

    #[test]
    fn noisy_ambiguous_and_interrupted_taps_do_not_click() {
        let rest = open();
        let mut down = rest;
        down[8][1] += 0.08;
        let mut both = down;
        both[12][1] += 0.08;
        for (next, t, paused) in [
            (Some(rest), 100, false),
            (Some(both), 100, false),
            (Some(shifted(down, 0.12, 0.)), 100, false),
            (Some(down), 100, true),
            (Some(down), 400, false),
            (Some(curled(4)), 100, false),
            (None, 100, false),
        ] {
            let mut g = Gestures::new(GestureConfig::default());
            step(&mut g, &rest, 0, false);
            step(&mut g, &down, 50, false);
            let mut actions = g.update(next.as_ref(), Duration::from_millis(t), DESKTOP, paused);
            actions.extend(step(&mut g, &rest, t + 50, false));
            assert!(actions.iter().all(|a| matches!(a, Move(..))));
        }
    }

    #[test]
    fn pinch_and_zoom_take_priority_over_a_pending_tap() {
        let mut down = open();
        down[8][1] += 0.08;
        for zoom in [false, true] {
            let mut g = Gestures::new(GestureConfig::default());
            step(&mut g, &open(), 0, false);
            step(&mut g, &down, 50, false);
            step(&mut g, &down, 100, false);
            if zoom {
                assert!(
                    g.pair(
                        &pinch(8),
                        &shifted(pinch(8), 0.3, 0.),
                        Duration::from_millis(150),
                        false,
                        DESKTOP
                    )
                    .is_empty()
                );
                assert!(
                    step(&mut g, &open(), 200, false)
                        .iter()
                        .all(|a| matches!(a, Move(..)))
                );
            } else {
                assert!(step(&mut g, &pinch(8), 150, false).is_empty());
                assert!(step(&mut g, &pinch(8), 200, false).is_empty());
                assert_eq!(step(&mut g, &open(), 250, false), [LeftClick]);
            }
            assert_eq!(g.pending_tap(), None);
        }
    }

    #[test]
    fn a_gradual_dip_works_but_a_gap_before_lifting_cancels_the_click() {
        for delay in [16, 150] {
            let mut g = Gestures::new(GestureConfig::default());
            let mut time = 0;
            for n in [0, 1, 2, 3, 4, 5, 6, 5, 4, 3, 2] {
                let mut h = open();
                h[8][1] += 0.012 * n as f32;
                assert!(
                    step(&mut g, &h, time, false)
                        .iter()
                        .all(|a| matches!(a, Move(..)))
                );
                time += 16;
            }
            let events = step(&mut g, &open(), time - 16 + delay, false);
            assert_eq!(events.contains(&LeftClick), delay == 16);
        }
    }

    #[test]
    fn close_fingers_point_and_tap_but_a_spread_v_scrolls() {
        let mut g = Gestures::new(GestureConfig::default());
        let mut rest = curled(2);
        rest[12][0] -= 0.03;
        let start = step(&mut g, &rest, 0, false);
        let rest = shifted(rest, 0., 0.08);
        let next = step(&mut g, &rest, 50, false);
        assert!(matches!(next[..], [Move(..)]));
        assert_ne!(start, next);
        let mut down = rest;
        down[12][1] += 0.08;
        assert!(step(&mut g, &down, 100, false).is_empty());
        assert!(step(&mut g, &down, 150, false).is_empty());
        assert_eq!(step(&mut g, &rest, 200, false), [RightClick]);
        assert!(step(&mut g, &curled(2), 250, false).is_empty());
        assert_eq!(
            step(&mut g, &shifted(curled(2), 0., 0.09), 300, false),
            [Scroll(2)]
        );
    }

    #[test]
    fn the_first_bend_of_a_slow_tap_cannot_move_the_target() {
        let mut g = Gestures::new(GestureConfig::default());
        let h = shifted(open(), 0., -0.035);
        let point = step(&mut g, &h, 0, false);
        for (i, dy) in [0.011, 0.018, 0.07, 0.08, 0.025].into_iter().enumerate() {
            let mut down = h;
            down[8][1] += dy;
            assert!(step(&mut g, &down, 50 * (i as u64 + 1), false).is_empty());
        }
        assert_eq!(step(&mut g, &h, 300, false), [LeftClick]);
        assert_eq!(step(&mut g, &h, 350, false), point);
    }

    #[test]
    fn steering_can_start_with_the_thumb_on_a_folded_middle_finger() {
        let mut g = Gestures::new(GestureConfig::default());
        g.set_steering(true);
        g.change_mode();
        let mut h = curled(3);
        h[4] = h[12];
        for t in [0, 50, 100, 150] {
            assert!(step(&mut g, &h, t, false).is_empty());
        }
        h[8][0] += 0.1;
        assert!(matches!(step(&mut g, &h, 200, false)[..], [Move(..)]));
    }

    #[test]
    fn a_resting_arm_can_reach_every_edge_then_stop() {
        for (dx, dy, edge) in [
            (0.105, 0., -3840),
            (-0.105, 0., 2559),
            (0., -0.105, -360),
            (0., 0.105, 1799),
        ] {
            let mut g = Gestures::new(GestureConfig::default());
            g.set_steering(true);
            g.use_pointer((-640, 720), DESKTOP);
            let h = curled(3);
            for ms in [0, 50, 100, 150] {
                assert!(step(&mut g, &h, ms, false).is_empty());
            }
            let mut tilt = h;
            tilt[8][0] += dx;
            tilt[8][1] += dy;
            let mut movement = vec![];
            for i in 4..=30 {
                movement = step(&mut g, &tilt, i * 50, false);
            }
            let [Move(x, y)] = movement[..] else {
                panic!("did not move")
            };
            assert_eq!(if dx == 0. { y } else { x }, edge);
            assert!(step(&mut g, &h, 1550, false).is_empty());
            assert!(step(&mut g, &shifted(h, 0.1, -0.1), 1600, false).is_empty());
        }
    }

    #[test]
    fn steering_parks_for_either_click_and_restarts_without_a_jump() {
        for (tip, click) in [(8, LeftClick), (12, RightClick)] {
            let mut g = Gestures::new(GestureConfig::default());
            g.set_steering(true);
            let rest = curled(3);
            step(&mut g, &rest, 0, false);
            let mut up = open();
            up[8][0] += 0.03;
            assert!(step(&mut g, &up, 50, false).is_empty());
            let mut down = up;
            down[tip][1] += 0.08;
            assert!(step(&mut g, &down, 100, false).is_empty());
            assert!(step(&mut g, &down, 150, false).is_empty());
            assert_eq!(step(&mut g, &up, 200, false), [click]);
            assert!(step(&mut g, &rest, 250, false).is_empty());
        }
    }

    #[test]
    fn moving_the_hand_or_both_fingers_together_never_taps() {
        let mut g = Gestures::new(GestureConfig::default());
        for i in 0..100 {
            let mut h = shifted(open(), i as f32 * 0.001, 0.);
            let y = if i % 4 < 2 { 0.1 } else { 0. };
            h[8][1] += y;
            h[12][1] += y;
            assert!(
                step(&mut g, &h, i * 50, false)
                    .iter()
                    .all(|a| matches!(a, Move(..)))
            );
        }
    }

    #[test]
    fn disabling_air_taps_still_allows_pinch_clicks() {
        let mut g = Gestures::new(GestureConfig::default());
        g.set_air_taps(false);
        let mut down = open();
        down[12][1] += 0.08;
        for (i, h) in [open(), down, down, open()].iter().enumerate() {
            assert!(matches!(
                step(&mut g, h, i as u64 * 50, false)[..],
                [Move(..)]
            ));
        }
        assert!(step(&mut g, &pinch(12), 200, false).is_empty());
        assert_eq!(step(&mut g, &pinch(12), 250, false), [RightClick]);
    }

    #[test]
    fn a_single_frame_of_contact_never_clicks_but_a_deliberate_tap_does() {
        for interval in [16, 33, 50, 80] {
            for (finger, expected) in [(8, LeftClick), (12, RightClick)] {
                let mut g = Gestures::new(GestureConfig::default());
                let h = pinch(finger);
                assert!(step(&mut g, &h, 0, false).is_empty());
                assert!(
                    step(&mut g, &open(), interval, false)
                        .iter()
                        .all(|a| matches!(a, Move(..)))
                );
                let mut taps = Vec::new();
                for t in (0..=100).step_by(interval as usize) {
                    taps.extend(step(&mut g, &h, 200 + t, false));
                }
                taps.extend(step(&mut g, &open(), 320, false));
                taps.retain(|a| !matches!(a, Move(..)));
                assert_eq!(taps, [expected]);
            }
        }
    }

    #[test]
    fn a_second_finger_joining_before_confirmation_cancels_either_click() {
        for (first, other) in [(8, 12), (12, 8)] {
            let mut g = Gestures::new(GestureConfig::default());
            let mut h = pinch(first);
            assert!(step(&mut g, &h, 0, false).is_empty());
            h[other] = h[4];
            h[other][1] += 0.02;
            assert!(step(&mut g, &h, 50, false).is_empty());
            assert!(step(&mut g, &pinch(first), 310, false).is_empty());
            assert!(matches!(step(&mut g, &open(), 350, false)[..], [Move(..)]));
        }
    }

    #[test]
    fn pinch_and_travel_grabs_early_but_bending_the_finger_does_not() {
        let mut g = Gestures::new(GestureConfig::default());
        let Move(x, _) = step(&mut g, &open(), 0, false)[0] else {
            panic!()
        };
        step(&mut g, &pinch(8), 50, false);
        let mut bent = pinch(8);
        bent[4][0] -= 0.06;
        bent[8] = bent[4];
        assert!(step(&mut g, &bent, 130, false).is_empty());
        let moving = shifted(pinch(8), -0.07, 0.);
        assert!(matches!(step(&mut g,&moving,150,false)[..],[LeftDown,Move(end,_)] if end>x));
        assert_eq!(step(&mut g, &open(), 200, false), [LeftUp]);
    }

    #[test]
    fn sideways_v_moves_the_cursor_before_vertical_motion_starts_a_scroll() {
        let mut g = Gestures::new(GestureConfig::default());
        let Move(x, _) = step(&mut g, &open(), 0, false)[0] else {
            panic!()
        };
        let v = curled(2);
        assert!(step(&mut g, &v, 50, false).is_empty());
        assert!(matches!(step(&mut g,&shifted(v,0.15,0.05),100,false)[..],[Move(end,_)] if end<x));
        assert_eq!(
            step(&mut g, &shifted(v, 0.15, 0.14), 150, false),
            [Scroll(2)]
        );
    }

    #[test]
    fn staggered_pinches_prepare_zoom_without_starting_a_drag() {
        let mut g = Gestures::new(GestureConfig::default());
        let a = pinch(8);
        let b = shifted(a, 0.3, 0.);
        let mut closing = b;
        closing[4][1] += 0.1;
        step(&mut g, &a, 0, false);
        let mut pair = |h: &Hand, t| g.pair(&a, h, Duration::from_millis(t), false, DESKTOP);
        assert!(pair(&closing, 100).is_empty());
        assert!(pair(&closing, 300).is_empty());
        assert!(pair(&b, 350).is_empty());
        assert_eq!(pair(&shifted(b, 0.1, 0.), 480), [ZoomIn]);
        assert!(pair(&open(), 520).is_empty());
        assert!(step(&mut g, &a, 570, false).is_empty());
    }

    #[test]
    fn coming_closer_to_the_camera_does_not_zoom() {
        let mut g = Gestures::new(GestureConfig::default());
        let a = pinch(8);
        let b = shifted(a, 0.3, 0.);
        g.pair(&a, &b, Duration::ZERO, false, DESKTOP);
        let closer = |h: Hand| h.map(|[x, y, z]| [0.5 + (x - 0.5) * 1.3, 0.5 + (y - 0.5) * 1.3, z]);
        assert!(
            g.pair(
                &closer(a),
                &closer(b),
                Duration::from_millis(150),
                false,
                DESKTOP
            )
            .is_empty()
        );
    }

    #[test]
    fn pinches_zoom_both_ways_without_repeating_or_clicking() {
        let mut g = Gestures::new(GestureConfig::default());
        let a = pinch(8);
        let mut zoom = |span: f32, ms| {
            let mut b = a;
            for p in &mut b {
                p[0] += span;
            }
            g.pair(&a, &b, Duration::from_millis(ms), false, DESKTOP)
        };
        assert!(zoom(0.25, 0).is_empty());
        assert!(zoom(0.26, 50).is_empty());
        assert_eq!(zoom(0.34, 120), [ZoomIn]);
        assert!(zoom(0.34, 250).is_empty());
        assert_eq!(zoom(0.22, 350), [ZoomOut]);
        assert!(
            g.pair(&a, &open(), Duration::from_millis(400), false, DESKTOP)
                .is_empty()
        );
        assert!(step(&mut g, &a, 450, false).is_empty());
        assert!(!step(&mut g, &open(), 500, false).contains(&LeftClick));
    }

    #[test]
    fn zoom_cancels_drag_and_reanchors_after_pause_or_loss() {
        let mut g = Gestures::new(GestureConfig::default());
        let a = pinch(8);
        let mut b = a;
        for p in &mut b {
            p[0] += 0.3;
        }
        step(&mut g, &a, 0, false);
        assert!(step(&mut g, &a, 300, false).contains(&LeftDown));
        assert_eq!(
            g.pair(&a, &b, Duration::from_millis(350), false, DESKTOP),
            [LeftUp]
        );
        assert!(
            g.pair(&a, &b, Duration::from_millis(500), true, DESKTOP)
                .is_empty()
        );
        assert!(g.zoom.is_none());
        g.pair(&a, &b, Duration::from_millis(600), false, DESKTOP);
        g.reset();
        assert!(g.zoom.is_none());
    }

    #[test]
    fn cursor_mirrors_and_stays_on_large_displays_with_negative_origins() {
        let mut g = Gestures::new(GestureConfig::default());
        for (dx, dy, x, y) in [(-0.5, -0.4, 2559, -360), (0.7, 1.0, -3840, 1799)] {
            let mut hand = open();
            for p in &mut hand {
                p[0] += dx;
                p[1] += dy;
            }
            g.reset();
            assert_eq!(step(&mut g, &hand, 10, false), [Move(x, y)]);
        }
        let mut g = Gestures::new(GestureConfig {
            palm_cursor: true,
            ..Default::default()
        });
        assert_eq!(step(&mut g, &open(), 0, false), [Move(-640, 720)]);
    }

    #[test]
    fn pinch_clicks_once_on_release_and_ignores_small_fluctuations() {
        let mut g = Gestures::new(GestureConfig::default());
        let mut h = pinch(8);
        assert!(step(&mut g, &h, 0, false).is_empty());
        h[4][1] += 0.09;
        assert!(step(&mut g, &h, 250, false).is_empty());
        assert_eq!(step(&mut g, &open(), 251, false), [LeftClick]);
        assert!(step(&mut g, &pinch(8), 270, false).is_empty());
        assert!(step(&mut g, &open(), 290, false).is_empty());
        assert!(matches!(step(&mut g, &open(), 310, false)[..], [Move(..)]));
    }

    fn begin_drag() -> Gestures {
        let mut g = Gestures::new(GestureConfig::default());
        assert!(step(&mut g, &pinch(8), 0, false).is_empty());
        assert!(matches!(
            step(&mut g, &pinch(8), 251, false)[..],
            [LeftDown, Move(..)]
        ));
        assert!(matches!(
            step(&mut g, &pinch(8), 300, false)[..],
            [Move(..)]
        ));
        g
    }

    #[test]
    fn passing_the_middle_finger_by_a_held_drag_does_not_drop_it() {
        let mut g = begin_drag();
        let mut h = pinch(8);
        h[12] = h[8];
        assert!(matches!(step(&mut g, &h, 350, false)[..], [Move(..)]));
        assert_eq!(step(&mut g, &open(), 400, false), [LeftUp]);
    }

    #[test]
    fn drag_releases_once_on_open_pause_fist_missing_or_corrupt_hand() {
        assert_eq!(step(&mut begin_drag(), &open(), 400, false), [LeftUp]);
        assert_eq!(step(&mut begin_drag(), &pinch(8), 400, true), [LeftUp]);
        assert_eq!(step(&mut begin_drag(), &curled(4), 400, false), [LeftUp]);
        let mut bad = open();
        bad[16][1] = f32::NAN;
        assert_eq!(step(&mut begin_drag(), &bad, 400, false), [LeftUp]);
        let mut g = begin_drag();
        assert_eq!(
            g.update(None, Duration::from_secs(1), DESKTOP, false),
            [LeftUp]
        );
        assert!(g.reset().is_empty());
        assert!(step(&mut g, &pinch(8), 2000, false).is_empty());
        assert!(matches!(step(&mut g, &open(), 2050, false)[..], [Move(..)]));
    }

    #[test]
    fn right_click_is_edge_triggered_even_when_fingers_overlap() {
        let mut g = Gestures::new(GestureConfig::default());
        let mut h = pinch(12);
        assert!(step(&mut g, &h, 0, false).is_empty());
        assert_eq!(step(&mut g, &h, 50, false), [RightClick]);
        h[8] = h[12];
        assert!(step(&mut g, &h, 500, false).is_empty());
        assert!(step(&mut g, &pinch(8), 600, false).is_empty());
        assert!(matches!(step(&mut g, &open(), 700, false)[..], [Move(..)]));
        assert!(step(&mut g, &pinch(12), 710, false).is_empty());
        assert_eq!(step(&mut g, &pinch(12), 760, false), [RightClick]);
    }

    #[test]
    fn peace_scroll_accumulates_vertical_motion_in_both_directions() {
        let mut g = Gestures::new(GestureConfig::default());
        let peace = |dy| {
            let mut hand = curled(2);
            for p in &mut hand {
                p[1] += dy;
            }
            hand
        };
        assert!(step(&mut g, &peace(0.0), 0, false).is_empty());
        assert!(step(&mut g, &peace(0.02), 100, false).is_empty());
        assert_eq!(step(&mut g, &peace(0.09), 200, false), [Scroll(2)]);
        assert!(step(&mut g, &peace(0.09), 300, false).is_empty());
        assert_eq!(step(&mut g, &peace(0.02), 400, false), [Scroll(-1)]);
        assert_eq!(step(&mut g, &peace(0.4), 500, false), [Scroll(5)]);
    }

    #[test]
    fn fist_requires_a_continuous_hold_and_rearms_only_after_opening() {
        let mut g = Gestures::new(GestureConfig::default());
        let fist = curled(4);
        assert!(step(&mut g, &fist, 0, false).is_empty());
        assert!(step(&mut g, &fist, 1499, false).is_empty());
        g.reset();
        assert!(step(&mut g, &fist, 1500, false).is_empty());
        assert_eq!(step(&mut g, &fist, 3000, false), [TogglePause]);
        g.reset();
        assert!(step(&mut g, &fist, 5000, true).is_empty());
        assert!(step(&mut g, &open(), 5100, true).is_empty());
        assert!(step(&mut g, &pinch(12), 5200, true).is_empty());
        assert!(step(&mut g, &fist, 5300, true).is_empty());
        assert_eq!(step(&mut g, &fist, 6800, true), [TogglePause]);
        assert!(step(&mut g, &fist, 8500, false).is_empty());
    }

    #[test]
    fn reload_cannot_repeat_a_click_or_resume_a_held_fist() {
        let mut g = Gestures::new(GestureConfig::default());
        assert!(step(&mut g, &pinch(12), 0, false).is_empty());
        assert_eq!(step(&mut g, &pinch(12), 50, false), [RightClick]);
        g.reset();
        g.reconfigure(GestureConfig::default());
        assert!(step(&mut g, &pinch(12), 70, false).is_empty());
        step(&mut g, &curled(4), 80, false);
        assert_eq!(step(&mut g, &curled(4), 1580, false), [TogglePause]);
        g.reset();
        g.reconfigure(GestureConfig::default());
        assert!(step(&mut g, &curled(4), 1600, true).is_empty());
        assert!(step(&mut g, &curled(4), 3300, true).is_empty());
    }

    #[test]
    fn pointing_past_a_curled_middle_finger_does_not_right_click() {
        let mut g = Gestures::new(GestureConfig::default());
        let mut pointing = curled(3);
        pointing[4] = pointing[12];
        assert!(matches!(step(&mut g, &pointing, 0, false)[..], [Move(..)]));
    }

    #[test]
    fn changing_pose_does_not_jump_or_send_an_extra_click() {
        let mut g = Gestures::new(GestureConfig::default());
        let initial = step(&mut g, &open(), 0, false);
        assert!(step(&mut g, &pinch(8), 50, false).is_empty());
        assert!(step(&mut g, &pinch(12), 100, false).is_empty());
        assert_eq!(step(&mut g, &open(), 150, false), initial);
        assert!(step(&mut g, &pinch(8), 200, false).is_empty());
        assert!(step(&mut g, &curled(2), 250, false).is_empty());
        assert!(step(&mut g, &curled(2), 300, false).is_empty());
        let mut moved = open();
        for p in &mut moved {
            p[0] += 0.22;
        }
        assert_eq!(step(&mut g, &moved, 350, false), initial);
        assert!(
            g.update(None, Duration::from_millis(400), DESKTOP, false)
                .is_empty()
        );
        assert_eq!(step(&mut g, &open(), 450, false), initial);
    }

    #[test]
    fn sensitivity_changes_travel_without_a_jump_and_second_hand_allows_pointing() {
        let travel = |gain| {
            let mut g = Gestures::new(GestureConfig::default());
            let initial = step(&mut g, &open(), 0, false);
            g.set_sensitivity(gain);
            assert_eq!(
                g.pair(&open(), &open(), Duration::from_millis(50), false, DESKTOP),
                initial
            );
            let mut moved = open();
            moved[8][0] -= 0.04;
            let Move(x, _) = step(&mut g, &moved, 100, false)[0] else {
                panic!()
            };
            let Move(start, _) = initial[0] else { panic!() };
            x - start
        };
        assert!(travel(1.) > 0);
        assert!((travel(2.) - 2 * travel(1.)).abs() <= 1);
    }

    #[test]
    fn entering_drag_keeps_the_grab_point_and_zoom_exit_keeps_the_drop_point() {
        let mut g = Gestures::new(GestureConfig::default());
        let initial = step(&mut g, &open(), 0, false)[0];
        let mut p = pinch(8);
        for point in &mut p {
            point[0] += 0.1;
        }
        step(&mut g, &p, 50, false);
        assert_eq!(step(&mut g, &p, 350, false), [LeftDown, initial]);
        assert_eq!(
            g.pair(&p, &pinch(8), Duration::from_millis(400), false, DESKTOP),
            [LeftUp]
        );
        assert_eq!(step(&mut g, &open(), 450, false), [initial]);
    }

    #[test]
    fn rejects_bad_thresholds_and_zero_step() {
        assert!(GestureConfig::default().validate().is_ok());
        let mut c = GestureConfig {
            pinch: f32::NAN,
            ..Default::default()
        };
        assert!(c.validate().is_err());
        c.pinch = 0.2;
        c.scroll_step = 0.0;
        assert!(c.validate().is_err());
    }
}
