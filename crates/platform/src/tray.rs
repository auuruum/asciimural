//! The Windows notification-area icon's policy: what the menu offers for the
//! current state, and how the icon is registered again after Explorer
//! restarts. Everything here is portable and testable; the Win32 icon that
//! follows this policy lives in `native` (Windows only).

use std::time::Duration;

use crate::login::State;

#[cfg(windows)]
mod native;
#[cfg(windows)]
pub use native::{Tray, start};

/// What a menu entry asks the daemon to do. Pause and Resume, like turning
/// login on and off, are explicit so a repeated or stale click converges on
/// the same state instead of flipping it back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Open,
    Pause,
    Resume,
    Next,
    LoginOn,
    LoginOff,
    Quit,
}

/// One menu entry. `action` is `None` for a separator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub action: Option<Action>,
    pub label: String,
    pub checked: bool,
    pub enabled: bool,
}

/// Receives what the user does with the icon. Both methods run on the icon's
/// own thread: keep them quick. Reads used to populate the menu are fine;
/// dispatch playback requests, registry writes and process launches off-thread.
pub trait Handler: Send + 'static {
    /// The entries for the menu about to be shown, read from current state.
    fn menu(&mut self) -> Vec<Item>;
    /// A menu entry was chosen, or the icon itself was activated (`Open`).
    fn run(&mut self, action: Action);
}

/// The menu for the current playback and login state. `login` is the result
/// of reading the shared login integration.
pub fn menu(paused: bool, login: &Result<State, String>) -> Vec<Item> {
    let entry = |action, label: &str| Item {
        action: Some(action),
        label: label.into(),
        checked: false,
        enabled: true,
    };
    let separator = Item {
        action: None,
        label: String::new(),
        checked: false,
        enabled: false,
    };
    let startup = |action, label: &str, checked, enabled| Item {
        checked,
        enabled,
        ..entry(action, label)
    };
    let startup = match login {
        Ok(State::Off) => startup(Action::LoginOn, "Start with Windows", false, true),
        Ok(State::On) => startup(Action::LoginOff, "Start with Windows", true, true),
        Ok(State::Blocked) => startup(
            Action::LoginOff,
            "Start with Windows (blocked in Windows Settings)",
            true,
            true,
        ),
        Ok(State::Foreign) => startup(
            Action::LoginOn,
            "Start with Windows (set by another copy)",
            false,
            false,
        ),
        Ok(State::Portable) => startup(
            Action::LoginOn,
            "Start with Windows (not in portable mode)",
            false,
            false,
        ),
        Err(_) => startup(
            Action::LoginOn,
            "Start with Windows (unavailable)",
            false,
            false,
        ),
    };
    vec![
        entry(Action::Open, "Open asciimural"),
        if paused {
            entry(Action::Resume, "Resume")
        } else {
            entry(Action::Pause, "Pause")
        },
        entry(Action::Next, "Next wallpaper"),
        separator.clone(),
        startup,
        separator,
        entry(Action::Quit, "Quit asciimural"),
    ]
}

/// Retry delays after a failed registration, as for Explorer recovery: one
/// attempt plus four retries, then wait for the next shell restart.
pub const RETRY: [Duration; 4] = [
    Duration::from_millis(200),
    Duration::from_millis(400),
    Duration::from_millis(800),
    Duration::from_millis(1600),
];

/// Tracks whether Explorer currently holds our icon.
#[derive(Debug, Default)]
pub struct Registration {
    present: bool,
    failures: usize,
    exhausted: bool,
}

impl Registration {
    /// The icon window exists, or Explorer announced `TaskbarCreated`: any
    /// icon it held is gone. Returns whether to add the icon now.
    pub fn shell_started(&mut self) -> bool {
        *self = Registration::default();
        true
    }

    /// The result of adding the icon. A failure returns how long to wait
    /// before the next attempt, or `None` once the burst is used up.
    pub fn added(&mut self, ok: bool) -> Option<Duration> {
        if ok {
            self.present = true;
            self.failures = 0;
            return None;
        }
        self.present = false;
        match RETRY.get(self.failures) {
            Some(&delay) => {
                self.failures += 1;
                Some(delay)
            }
            None => {
                self.exhausted = true;
                None
            }
        }
    }

    /// Whether our icon was added to the current Explorer instance.
    #[cfg(windows)]
    fn is_present(&self) -> bool {
        self.present
    }

    /// The retry timer fired. Returns whether to add the icon again.
    pub fn retry(&mut self) -> bool {
        !self.present && !self.exhausted
    }

    /// The icon window is closing. Returns whether to delete the icon.
    pub fn closing(&mut self) -> bool {
        std::mem::take(&mut self.present)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(items: &[Item]) -> Vec<&str> {
        items.iter().map(|i| i.label.as_str()).collect()
    }

    fn find(items: &[Item], action: Action) -> &Item {
        items.iter().find(|i| i.action == Some(action)).unwrap()
    }

    #[test]
    fn menu_follows_playback_and_places_quit_last() {
        let playing = menu(false, &Ok(State::Off));
        assert_eq!(
            labels(&playing),
            [
                "Open asciimural",
                "Pause",
                "Next wallpaper",
                "",
                "Start with Windows",
                "",
                "Quit asciimural"
            ]
        );
        assert_eq!(playing.last().unwrap().action, Some(Action::Quit));
        assert!(
            playing
                .iter()
                .all(|i| i.action.is_some() == !i.label.is_empty())
        );
        let paused = menu(true, &Ok(State::Off));
        assert_eq!(find(&paused, Action::Resume).label, "Resume");
        assert!(paused.iter().all(|i| i.action != Some(Action::Pause)));
    }

    #[test]
    fn login_entry_agrees_with_the_shared_state() {
        let entry = |state| {
            menu(false, &state)
                .into_iter()
                .find(|i| i.label.starts_with("Start with Windows"))
                .unwrap()
        };
        let off = entry(Ok(State::Off));
        assert_eq!(
            (off.action, off.checked, off.enabled),
            (Some(Action::LoginOn), false, true)
        );
        let on = entry(Ok(State::On));
        assert_eq!(
            (on.action, on.checked, on.enabled),
            (Some(Action::LoginOff), true, true)
        );
        // Windows disabled the entry: it is still ours to remove, but never
        // claimed as working.
        let blocked = entry(Ok(State::Blocked));
        assert_eq!(blocked.action, Some(Action::LoginOff));
        assert!(blocked.checked && blocked.enabled);
        assert!(blocked.label.contains("Windows Settings"));
        for state in [
            Ok(State::Foreign),
            Ok(State::Portable),
            Err("denied".to_string()),
        ] {
            let item = entry(state);
            assert!(!item.enabled && !item.checked, "{item:?}");
            assert!(item.label.contains('('), "explains why: {item:?}");
        }
    }

    #[test]
    fn shell_restart_adds_the_icon_once_per_announcement() {
        let mut icon = Registration::default();
        assert!(icon.shell_started());
        assert_eq!(icon.added(true), None);
        // A late retry timer never adds a second icon.
        assert!(!icon.retry());
        // Explorer restarted: its icons are gone, add ours again, once.
        assert!(icon.shell_started());
        assert_eq!(icon.added(true), None);
        assert!(!icon.retry());
        assert!(icon.closing());
        assert!(!icon.closing(), "deleted once");
    }

    #[test]
    fn registration_retries_with_bounded_backoff_then_waits_for_the_shell() {
        let mut icon = Registration::default();
        assert!(icon.shell_started());
        for delay in RETRY {
            assert_eq!(icon.added(false), Some(delay));
            assert!(icon.retry());
        }
        assert_eq!(icon.added(false), None, "burst exhausted");
        assert!(!icon.retry(), "no timer-driven spinning");
        assert!(!icon.closing(), "nothing to delete");
        // The next shell announcement gets a fresh budget.
        assert!(icon.shell_started());
        assert_eq!(icon.added(false), Some(RETRY[0]));
        assert!(icon.retry());
        assert_eq!(icon.added(true), None);
        assert!(icon.closing());
    }
}
