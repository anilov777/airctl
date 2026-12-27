use crate::{
    commands::WindowAction,
    gestures::{Hand, distance, extended, palm_size},
};
use std::time::Duration;

pub type Corners = [[f32; 2]; 2];

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    One,
    Two,
    Pinches,
}

#[derive(Clone, Copy)]
struct Frame {
    shape: Shape,
    corners: Corners,
    span: f32,
    scale: f32,
    time: Duration,
}

fn opening(hand: &Hand) -> Option<f32> {
    let size = palm_size(hand);
    if size < 0.01 || !hand.iter().flatten().all(|v| v.is_finite()) {
        return None;
    }
    Some(distance(hand[4], hand[8]) / size)
}

fn open_corner(hand: &Hand, gap: f32) -> bool {
    gap >= 0.55
        && (extended(hand, 8)
            || (gap >= 0.75 && distance(hand[0], hand[8]) > 0.85 * palm_size(hand)))
}

fn frame(a: &Hand, b: Option<&Hand>, time: Duration) -> Option<Frame> {
    let gap = opening(a)?;
    let (shape, corners, scale) = if let Some(b) = b {
        let other = opening(b)?;
        let shape = if gap <= 0.32 && other <= 0.32 {
            Shape::Pinches
        } else if open_corner(a, gap) && open_corner(b, other) {
            Shape::Two
        } else {
            return None;
        };
        // Use knuckles so bending a finger alone cannot change a two-hand box.
        let points = [a, b].map(|h| [h[5][0], h[5][1]]);
        (shape, points, (palm_size(a) + palm_size(b)) * 0.5)
    } else {
        if gap < 0.5 || !extended(a, 8) || extended(a, 16) || extended(a, 20) {
            return None;
        }
        (
            Shape::One,
            [[a[4][0], a[4][1]], [a[8][0], a[8][1]]],
            palm_size(a),
        )
    };
    let [[x, y], [u, v]] = corners;
    Some(Frame {
        shape,
        corners,
        span: (x - u).hypot(y - v),
        scale,
        time,
    })
}

#[derive(Default)]
pub struct Framing {
    start: Option<Frame>,
    last: Option<Frame>,
}

impl Framing {
    pub fn corners(&self) -> Option<Corners> {
        self.last.map(|f| f.corners)
    }

    pub fn update(
        &mut self,
        a: Option<&Hand>,
        b: Option<&Hand>,
        time: Duration,
    ) -> Option<WindowAction> {
        let Some(next) = a.and_then(|h| frame(h, b, time)) else {
            *self = Self::default();
            return None;
        };
        let previous = self.last.replace(next);
        if previous.is_none_or(|f| {
            f.shape != next.shape || time.saturating_sub(f.time) > Duration::from_millis(160)
        }) {
            self.start = Some(next);
            return None;
        }
        let start = self.start?;
        let change = next.span - start.span;
        let adjusted = next.span / next.scale - start.span / start.scale;
        let threshold = if next.shape == Shape::One { 0.18 } else { 0.29 };
        if time.saturating_sub(start.time) < Duration::from_millis(120)
            || change.abs() < 0.018
            || adjusted * change.signum() < threshold
        {
            return None;
        }
        self.start = Some(next);
        Some(if change > 0. {
            WindowAction::ZoomOut
        } else {
            WindowAction::ZoomIn
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use WindowAction::{ZoomIn, ZoomOut};

    fn corner(x: f32, gap: f32) -> Hand {
        let mut h = [[x, 0.6, 0.]; 21];
        h[0][1] = 0.8;
        h[6][1] = 0.5;
        h[8][1] = 0.4;
        h[4] = [x + gap, 0.4, 0.];
        h
    }

    #[test]
    fn opening_a_single_box_zooms_out_and_closing_zooms_in() {
        let mut zoom = Framing::default();
        let mut step =
            |ms, gap| zoom.update(Some(&corner(0.3, gap)), None, Duration::from_millis(ms));
        assert_eq!(step(0, 0.18), None);
        assert_eq!(step(50, 0.24), None);
        assert_eq!(step(150, 0.24), Some(ZoomOut));
        assert_eq!(step(300, 0.24), None);
        assert_eq!(step(450, 0.15), Some(ZoomIn));
        assert_eq!(step(590, 0.01), None);
        assert_eq!(step(720, 0.22), None);
    }

    #[test]
    fn hands_can_trade_sides_or_switch_to_pinches_without_a_zoom_jump() {
        let mut zoom = Framing::default();
        let mut step = |ms, x, y, gap| {
            zoom.update(
                Some(&corner(x, gap)),
                Some(&corner(y, gap)),
                Duration::from_millis(ms),
            )
        };
        assert_eq!(step(0, 0.25, 0.65, 0.15), None);
        assert_eq!(step(140, 0.65, 0.25, 0.15), None);
        assert_eq!(step(280, 0.75, 0.15, 0.15), Some(ZoomOut));
        assert_eq!(step(420, 0.35, 0.6, 0.), None);
        assert_eq!(step(560, 0.25, 0.7, 0.), Some(ZoomOut));
        assert_eq!(step(700, 0.35, 0.6, 0.), Some(ZoomIn));
        assert_eq!(step(1200, 0.25, 0.7, 0.), None);
    }

    #[test]
    fn a_moving_camera_lost_hand_or_invalid_points_do_not_zoom() {
        let mut zoom = Framing::default();
        let a = corner(0.25, 0.15);
        let b = corner(0.65, 0.15);
        let closer =
            |hand: Hand| hand.map(|[x, y, z]| [(x - 0.5) * 1.3 + 0.5, (y - 0.5) * 1.3 + 0.5, z]);
        assert_eq!(zoom.update(Some(&a), Some(&b), Duration::ZERO), None);
        assert_eq!(
            zoom.update(
                Some(&closer(a)),
                Some(&closer(b)),
                Duration::from_millis(130)
            ),
            None
        );
        assert_eq!(zoom.update(None, None, Duration::from_millis(150)), None);
        assert!(zoom.corners().is_none());
        assert_eq!(
            zoom.update(
                Some(&a),
                Some(&corner(f32::NAN, 0.2)),
                Duration::from_millis(180)
            ),
            None
        );
        assert!(zoom.corners().is_none());
    }
}
