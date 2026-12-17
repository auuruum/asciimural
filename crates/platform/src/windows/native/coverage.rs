//! Which screens a fullscreen app covers. Only proof counts: a window that
//! might let the desktop show through never pauses a screen, so a missed
//! saving is preferred to a frozen wallpaper someone can see (ADR 0034).

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

/// Window events come in bursts: look once, this long after the first.
const SETTLE: Duration = Duration::from_millis(100);

use crate::{Area, ScreenId};

/// A top-level window, in physical virtual-screen pixels.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Window {
    /// DWM's frame bounds: `None` when they couldn't be read.
    pub bounds: Option<Bounds>,
    pub visible: bool,
    pub minimized: bool,
    pub maximized: bool,
    /// `None` when DWM couldn't say. Windows on other virtual desktops are
    /// cloaked.
    pub cloaked: Option<bool>,
    /// Layered, click-through, DirectComposition, tool or shaped: what is
    /// behind it may show through.
    pub see_through: bool,
    /// Explorer's desktop, or one of our own windows.
    pub desktop: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Bounds {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Bounds {
    fn contains(self, area: Area) -> bool {
        let (right, bottom) = (
            i64::from(area.x) + i64::from(area.width),
            i64::from(area.y) + i64::from(area.height),
        );
        self.left <= area.x
            && self.top <= area.y
            && i64::from(self.right) >= right
            && i64::from(self.bottom) >= bottom
    }
}

impl Window {
    /// Nothing behind it can show, as far as Windows can tell us.
    fn opaque(&self) -> bool {
        self.visible
            && !self.minimized
            && !self.maximized
            && self.cloaked == Some(false)
            && !self.see_through
            && !self.desktop
    }
}

/// Which screens are covered, and when to look again.
#[derive(Default)]
pub(super) struct Coverage {
    covered: BTreeSet<ScreenId>,
    due: Option<Instant>,
}

impl Coverage {
    /// Windows changed: look again soon, once for a whole burst.
    pub fn changed(&mut self, now: Instant) {
        self.due.get_or_insert(now + SETTLE);
    }

    /// When to look again, besides the shell's regular check.
    pub fn deadline(&self) -> Option<Instant> {
        self.due
    }

    /// A screen is covered when one opaque window spans all of it. The
    /// wallpaper is below every window, so their order doesn't matter.
    /// Returns the screens whose coverage changed; screens that are gone
    /// are forgotten.
    pub fn check(
        &mut self,
        screens: &[(ScreenId, Area)],
        windows: &[Window],
    ) -> Vec<(ScreenId, bool)> {
        self.due = None;
        let opaque: Vec<Bounds> = windows
            .iter()
            .filter(|w| w.opaque())
            .filter_map(|w| w.bounds)
            .collect();
        self.covered
            .retain(|id| screens.iter().any(|(screen, _)| screen == id));
        let mut changes = Vec::new();
        for &(id, area) in screens {
            let covered = opaque.iter().any(|bounds| bounds.contains(area));
            let changed = if covered {
                self.covered.insert(id)
            } else {
                self.covered.remove(&id)
            };
            if changed {
                changes.push((id, covered));
            }
        }
        changes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(id: ScreenId, x: i32) -> (ScreenId, Area) {
        let area = Area {
            x,
            y: 0,
            width: 1920,
            height: 1080,
        };
        (id, area)
    }

    /// A borderless game or video filling the screen at `x`.
    fn fullscreen(x: i32) -> Window {
        Window {
            bounds: Some(Bounds {
                left: x,
                top: 0,
                right: x + 1920,
                bottom: 1080,
            }),
            visible: true,
            cloaked: Some(false),
            ..Window::default()
        }
    }

    #[test]
    fn only_the_screen_under_a_fullscreen_window_is_covered() {
        let mut coverage = Coverage::default();
        let screens = [screen(1, 0), screen(2, 1920), screen(3, -1920)];
        assert_eq!(coverage.check(&screens, &[fullscreen(1920)]), [(2, true)]);
        // Nothing changed: nothing to report.
        assert!(coverage.check(&screens, &[fullscreen(1920)]).is_empty());
        assert_eq!(coverage.check(&screens, &[]), [(2, false)]);
        let spanning = Window {
            bounds: Some(Bounds {
                left: -1920,
                top: 0,
                right: 1920,
                bottom: 1080,
            }),
            ..fullscreen(0)
        };
        assert_eq!(
            coverage.check(&screens, &[spanning]),
            [(1, true), (3, true)]
        );
    }

    #[test]
    fn windows_that_may_let_the_wallpaper_show_never_cover_it() {
        let screens = [screen(1, 0)];
        let unsure = [
            Window {
                maximized: true,
                ..fullscreen(0)
            },
            Window {
                see_through: true,
                ..fullscreen(0)
            },
            Window {
                minimized: true,
                ..fullscreen(0)
            },
            Window {
                visible: false,
                ..fullscreen(0)
            },
            Window {
                cloaked: Some(true),
                ..fullscreen(0)
            },
            Window {
                cloaked: None,
                ..fullscreen(0)
            },
            Window {
                bounds: None,
                ..fullscreen(0)
            },
            Window {
                desktop: true,
                ..fullscreen(0)
            },
            // One pixel short of the screen.
            Window {
                bounds: Some(Bounds {
                    left: 0,
                    top: 1,
                    right: 1920,
                    bottom: 1080,
                }),
                ..fullscreen(0)
            },
        ];
        for window in unsure {
            let mut coverage = Coverage::default();
            assert!(coverage.check(&screens, &[window]).is_empty(), "{window:?}");
        }
        // A transparent overlay above a game doesn't hide the game.
        let overlay = Window {
            see_through: true,
            ..fullscreen(0)
        };
        let mut coverage = Coverage::default();
        assert_eq!(
            coverage.check(&screens, &[overlay, fullscreen(0)]),
            [(1, true)]
        );
    }

    #[test]
    fn a_reconnected_display_is_reported_again_and_a_moved_one_uncovered() {
        let mut coverage = Coverage::default();
        let game = [fullscreen(1920)];
        assert_eq!(
            coverage.check(&[screen(1, 0), screen(2, 1920)], &game),
            [(2, true)]
        );
        // Unplugged while covered: nothing to report for a screen that's gone.
        assert!(coverage.check(&[screen(1, 0)], &game).is_empty());
        // Plugged in again under a new id, still behind the game.
        assert_eq!(
            coverage.check(&[screen(1, 0), screen(3, 1920)], &game),
            [(3, true)]
        );
        // The arrangement changed and the game no longer spans it.
        assert_eq!(
            coverage.check(&[screen(1, 0), screen(3, 3840)], &game),
            [(3, false)]
        );
    }

    #[test]
    fn a_burst_of_window_events_is_looked_at_once() {
        let mut coverage = Coverage::default();
        assert_eq!(
            coverage.deadline(),
            None,
            "no wake-ups while nothing changes"
        );
        let start = Instant::now();
        coverage.changed(start);
        let due = coverage.deadline().unwrap();
        assert!(due > start && due <= start + Duration::from_millis(250));
        coverage.changed(start + Duration::from_millis(50));
        assert_eq!(coverage.deadline(), Some(due));
        coverage.check(&[screen(1, 0)], &[]);
        assert_eq!(coverage.deadline(), None);
    }
}
