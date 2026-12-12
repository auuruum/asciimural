//! Turns raw pointer events into the smoothed [`InputState`] the effects
//! read. One [`Tracker`] per screen.
//!
//! Positions are in the pixels of the image being drawn. Time is seconds
//! from any fixed start, passed in by the caller.

use crate::effects::{InputState, Pointer, RIPPLE_LIFETIME, Ripple};

/// Seconds without movement before the glow fades out.
pub const IDLE_AFTER: f64 = 1.5;
/// Most ripples alive at once; a new click drops the oldest. The CPU and
/// GPU effects both draw all of them.
pub const MAX_RIPPLES: usize = 32;
/// How fast presence fades in and out (per second, exponential).
const FADE_RATE: f64 = 8.0;
/// How fast the smoothed position follows the cursor (per second).
const FOLLOW_RATE: f64 = 18.0;
/// Presence closer than this to its goal snaps to it.
const SNAP: f32 = 0.002;
/// Positions closer than this (pixels) to the cursor snap to it.
const SNAP_PX: f32 = 0.1;

/// The pointer on one screen.
#[derive(Clone, Debug, Default)]
pub struct Tracker {
    /// Where the cursor is, or `None` when it is on another screen or over a
    /// window.
    target: Option<(f32, f32)>,
    /// The smoothed position the effects use.
    pos: (f32, f32),
    presence: f32,
    last_move: f64,
    /// Click positions and times.
    ripples: Vec<((f32, f32), f64)>,
    /// When [`Tracker::update`] last ran.
    last: Option<f64>,
}

impl Tracker {
    /// The cursor is at (`x`, `y`).
    pub fn moved(&mut self, x: f32, y: f32, t: f64) {
        if self.target == Some((x, y)) {
            return;
        }
        self.update(t);
        if self.presence < SNAP {
            // Appearing: start here, don't slide in from an old spot.
            self.pos = (x, y);
        }
        self.target = Some((x, y));
        self.last_move = t;
    }

    /// The cursor left this screen (or went over a window).
    pub fn left(&mut self, t: f64) {
        self.update(t);
        self.target = None;
    }

    /// A click at the cursor's position starts a ripple.
    pub fn clicked(&mut self, t: f64) {
        self.update(t);
        if let Some(p) = self.target {
            self.pos = p;
            self.last_move = t;
            if self.ripples.len() == MAX_RIPPLES {
                self.ripples.remove(0);
            }
            self.ripples.push((p, t));
        }
    }

    fn goal(&self, t: f64) -> f32 {
        let active = self.target.is_some() && t - self.last_move < IDLE_AFTER;
        if active { 1.0 } else { 0.0 }
    }

    /// Advances the smoothing to time `t`.
    pub fn update(&mut self, t: f64) {
        let dt = self.last.map_or(0.0, |l| (t - l).max(0.0));
        self.last = Some(t);
        let goal = self.goal(t);
        self.presence += (goal - self.presence) * (1.0 - (-dt * FADE_RATE).exp()) as f32;
        if (goal - self.presence).abs() < SNAP {
            self.presence = goal;
        }
        if let Some((tx, ty)) = self.target {
            let k = (1.0 - (-dt * FOLLOW_RATE).exp()) as f32;
            self.pos.0 += (tx - self.pos.0) * k;
            self.pos.1 += (ty - self.pos.1) * k;
            if (tx - self.pos.0).abs() + (ty - self.pos.1).abs() < SNAP_PX {
                self.pos = (tx, ty);
            }
        }
        self.ripples
            .retain(|(_, t0)| t - t0 < f64::from(RIPPLE_LIFETIME));
    }

    /// Whether the effects change from moment to moment, so the screen
    /// should redraw at the full frame rate.
    pub fn animating(&self, t: f64) -> bool {
        let settled_pos = self.target.is_none_or(|p| p == self.pos);
        self.presence != self.goal(t) || !settled_pos || !self.ripples.is_empty()
    }

    /// When the effects will next change on their own, if they are not
    /// [animating](Tracker::animating) now: the glow fading after the
    /// cursor stops.
    pub fn next_change(&self, t: f64) -> Option<f64> {
        if self.animating(t) {
            Some(t)
        } else if self.goal(t) > 0.0 {
            Some(self.last_move + IDLE_AFTER)
        } else {
            None
        }
    }

    /// The input for the effects, with positions mapped to cells by
    /// `to_cell`.
    pub fn state(&self, t: f64, to_cell: impl Fn(f32, f32) -> (f32, f32)) -> InputState {
        let pointer = (self.presence > 0.0).then(|| {
            let (col, row) = to_cell(self.pos.0, self.pos.1);
            Pointer {
                col,
                row,
                presence: self.presence,
            }
        });
        let ripples = self
            .ripples
            .iter()
            .map(|&((x, y), t0)| {
                let (col, row) = to_cell(x, y);
                Ripple {
                    col,
                    row,
                    age: (t - t0) as f32,
                }
            })
            .collect();
        InputState { pointer, ripples }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells(x: f32, y: f32) -> (f32, f32) {
        (x / 10.0, y / 20.0)
    }

    #[test]
    fn untouched_tracker_is_idle() {
        let t = Tracker::default();
        assert!(!t.animating(0.0));
        assert_eq!(t.next_change(0.0), None);
        assert_eq!(t.state(0.0, cells), InputState::default());
    }

    #[test]
    fn glow_fades_in_then_out_after_idle() {
        let mut tr = Tracker::default();
        tr.moved(100.0, 200.0, 1.0);
        assert!(tr.animating(1.0));
        let mut t = 1.0;
        while tr.animating(t) {
            t += 1.0 / 60.0;
            tr.update(t);
            assert!(t < 2.2, "never settled");
        }
        let s = tr.state(t, cells);
        let p = s.pointer.unwrap();
        assert_eq!((p.col, p.row, p.presence), (10.0, 10.0, 1.0));
        // Resting: the next change is the idle fade.
        assert_eq!(tr.next_change(t), Some(1.0 + IDLE_AFTER));
        let mut t = 1.0 + IDLE_AFTER;
        assert!(tr.animating(t));
        while tr.animating(t) {
            t += 1.0 / 60.0;
            tr.update(t);
            assert!(t < 4.0, "never faded");
        }
        assert_eq!(tr.state(t, cells).pointer, None);
        assert_eq!(tr.next_change(t), None);
    }

    #[test]
    fn clicks_make_ripples_that_expire() {
        let mut tr = Tracker::default();
        tr.moved(50.0, 60.0, 0.0);
        tr.clicked(0.5);
        let s = tr.state(0.75, cells);
        assert_eq!(s.ripples.len(), 1);
        assert_eq!((s.ripples[0].col, s.ripples[0].row), (5.0, 3.0));
        assert!((s.ripples[0].age - 0.25).abs() < 1e-6);
        tr.update(0.5 + f64::from(RIPPLE_LIFETIME) + 0.01);
        assert!(tr.state(3.0, cells).ripples.is_empty());
    }

    #[test]
    fn leaving_fades_out() {
        let mut tr = Tracker::default();
        tr.moved(1.0, 1.0, 0.0);
        tr.update(1.0);
        tr.left(1.0);
        assert!(tr.animating(1.0));
        tr.update(3.0);
        assert!(!tr.animating(3.0));
        assert_eq!(tr.state(3.0, cells).pointer, None);
    }

    #[test]
    fn click_without_cursor_does_nothing() {
        let mut tr = Tracker::default();
        tr.clicked(0.0);
        assert!(tr.state(0.1, cells).ripples.is_empty());
    }
}
