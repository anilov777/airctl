use crate::filter::OneEuro;
use serde::{Deserialize, Serialize};
use std::time::Duration;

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
    Pinching(Duration),
    Dragging,
    Right,
    Scrolling(f32),
    Fist(Duration),
    HeldFist,
    WaitForRelease,
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

// Require both a straight finger and a tip pointing away from the wrist.
// Comparing lengths keeps this independent of hand rotation and handedness.
fn extended(hand: &Hand, tip: usize) -> bool {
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
    zoom: Option<(f32, Duration)>,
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

    fn reanchor(&mut self) {
        self.x.reset();
        self.y.reset();
        self.sample = None;
    }

    /// A lost or interrupted gesture must never click or leave a button down.
    pub fn reset(&mut self) -> Vec<Action> {
        self.zoom = None;
        self.reanchor();
        self.pointer = None;
        self.label = "No hand";
        let release = matches!(self.mode, Mode::Dragging);
        self.mode = match self.mode {
            Mode::Ready | Mode::Scrolling(_) | Mode::Fist(_) => Mode::Ready,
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
        let origin = self.pointer.unwrap_or([0.5; 2]);
        let pointer = std::array::from_fn(|i| {
            (origin[i] + (sample[i] - previous[i]) * sensitivity).clamp(0., 1.)
        });
        self.pointer = Some(pointer);
        self.sample = Some(sample);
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
        let pinched = |h: &Hand| {
            let palm = distance(h[5], h[17]).max(distance(h[0], h[9]));
            palm >= 0.01
                && h.iter().flatten().all(|p| p.is_finite())
                && distance(h[4], h[8])
                    <= self.config.pinch * palm * if previous.is_some() { 1.45 } else { 1. }
        };
        let both = pinched(a) && pinched(b);
        if previous.is_none() && !both {
            return self.update(Some(a), now, bounds, paused);
        }
        let mut actions = self.change_mode();
        self.label = if paused { "Paused" } else { "Release" };
        if paused || !both {
            return actions;
        }
        let span = distance(a[8], b[8]);
        let (anchor, last) = previous.unwrap_or((span, now));
        self.label = "Zoom ready";
        if (span - anchor).abs() >= 0.055 && now.saturating_sub(last) >= Duration::from_millis(100)
        {
            if span > anchor {
                self.label = "Zoom in";
                actions.push(Action::ZoomIn);
            } else {
                self.label = "Zoom out";
                actions.push(Action::ZoomOut);
            }
            self.zoom = Some((span, now));
        } else {
            self.zoom = Some((anchor, last));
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
        let palm = distance(h[5], h[17]).max(distance(h[0], h[9]));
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
        let scrolling =
            fingers == [true, true, false, false] && distance(h[8], h[12]) > palm * 0.22;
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

        // Once a pinch starts, retain its finger until it clearly opens.
        // This also prevents a quick left-to-right switch from clicking twice.
        match self.mode {
            Mode::Pinching(_) if middle <= pinch && middle < index && index > pinch => {
                self.mode = Mode::WaitForRelease;
                self.label = "Release";
                return Vec::new();
            }
            Mode::Pinching(_) | Mode::Dragging if index > release => {
                let dragging = matches!(self.mode, Mode::Dragging);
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
                self.label = if dragging { "Drop" } else { "Click" };
                return vec![if dragging {
                    Action::LeftUp
                } else {
                    Action::LeftClick
                }];
            }
            Mode::Pinching(start) => {
                if now.saturating_sub(start) > Duration::from_millis(250) {
                    self.mode = Mode::Dragging;
                    self.label = "Drag";
                    return vec![Action::LeftDown, self.cursor(h, now, bounds)];
                }
                return Vec::new();
            }
            Mode::Dragging => return vec![self.cursor(h, now, bounds)],
            Mode::Right if middle <= release => return Vec::new(),
            Mode::Right | Mode::WaitForRelease | Mode::Fist(_) | Mode::HeldFist => {
                if index <= release || middle <= release {
                    self.mode = Mode::WaitForRelease;
                    self.label = "Release";
                    return Vec::new();
                }
            }
            Mode::Ready | Mode::Scrolling(_) => {}
        }

        if index <= pinch && index <= middle {
            self.reanchor();
            self.mode = Mode::Pinching(now);
            self.label = "Pinch";
            return Vec::new();
        }
        if middle <= pinch && fingers[1] {
            self.reanchor();
            self.mode = Mode::Right;
            self.label = "Right click";
            return vec![Action::RightClick];
        }
        if scrolling {
            self.label = "Scroll";
            let y = (h[8][1] + h[12][1]) / 2.0;
            if let Mode::Scrolling(anchor) = self.mode {
                let delta = y - anchor;
                let step = self.config.scroll_step;
                let ticks = (delta / step) as i32;
                if ticks != 0 {
                    self.mode = Mode::Scrolling(y - delta % step);
                    return vec![Action::Scroll(ticks.clamp(-5, 5))];
                }
            } else {
                self.reanchor();
                self.mode = Mode::Scrolling(y);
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
        assert_eq!(step(&mut g, &open(), 290, false), [LeftClick]);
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
        assert_eq!(step(&mut g, &h, 0, false), [RightClick]);
        h[8] = h[12];
        assert!(step(&mut g, &h, 500, false).is_empty());
        assert!(step(&mut g, &pinch(8), 600, false).is_empty());
        assert!(matches!(step(&mut g, &open(), 700, false)[..], [Move(..)]));
        assert_eq!(step(&mut g, &pinch(12), 710, false), [RightClick]);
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
        assert_eq!(step(&mut g, &pinch(12), 0, false), [RightClick]);
        g.reset();
        g.reconfigure(GestureConfig::default());
        assert!(step(&mut g, &pinch(12), 20, false).is_empty());
        step(&mut g, &curled(4), 30, false);
        assert_eq!(step(&mut g, &curled(4), 1530, false), [TogglePause]);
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
