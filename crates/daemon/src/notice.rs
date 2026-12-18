//! Desktop notifications the daemon sends: at most one per wallpaper per
//! session, so a problem is told once, not every frame. The one exception
//! is escalation: a wallpaper that warned (slowed, edit rejected) and then
//! stops or fails is told once more, as critical.

use std::collections::HashMap;
use std::path::PathBuf;

use asciimural_platform::notify::{Notification, Urgency};

use crate::scene::View;

type Delivery = Box<dyn Fn(Notification) -> Result<(), String> + Send>;

#[derive(Default)]
pub(crate) struct Notices {
    /// The most urgent notification attempted for each wallpaper.
    attempted: HashMap<PathBuf, Urgency>,
    deliver: Option<Delivery>,
}

/// Whether a notification about `key` at `urgency` is attempted now: the
/// first one, and a critical one after a normal one. Records the attempt.
fn admit(attempted: &mut HashMap<PathBuf, Urgency>, key: PathBuf, urgency: Urgency) -> bool {
    match attempted.get(&key) {
        None => {}
        Some(Urgency::Normal) if urgency == Urgency::Critical => {}
        Some(_) => return false,
    }
    attempted.insert(key, urgency);
    true
}

impl Notices {
    pub fn new(deliver: impl Fn(Notification) -> Result<(), String> + Send + 'static) -> Self {
        Self {
            deliver: Some(Box::new(deliver)),
            ..Self::default()
        }
    }

    /// Sends a notification about `wallpaper` unless one this urgent was
    /// already attempted. A failed attempt is not retried on each frame or
    /// on another screen.
    pub fn once(&mut self, view: &View, urgency: Urgency, summary: String, body: String) {
        let Some(deliver) = &self.deliver else {
            return;
        };
        let selection = &view.settings.wallpaper;
        // Match settings' path expansion without filesystem I/O on the host.
        let key = crate::settings::wallpaper_path(selection)
            .ok()
            .flatten()
            .unwrap_or_else(|| PathBuf::from(selection));
        if !admit(&mut self.attempted, key, urgency) {
            return;
        }
        if let Err(error) = deliver(Notification {
            summary,
            body,
            urgency,
        }) {
            log::debug!("desktop wallpaper notification not sent: {error}");
        }
    }

    pub fn failure(&mut self, view: &View) {
        self.once(
            view,
            Urgency::Critical,
            format!("Can't show wallpaper on {}", view.screen.name),
            "Open asciimural → Screens. Choose another wallpaper or check its source and renderer settings.".into(),
        );
    }

    pub fn reload_rejected(&mut self, view: &View) {
        self.once(
            view,
            Urgency::Normal,
            format!("Wallpaper edit rejected on {}", view.screen.name),
            "The previous version is still running. See asciimural → Screens, then fix and save the file again.".into(),
        );
    }

    pub fn budget(&mut self, view: &View, stopped: bool) {
        self.once(
            view,
            if stopped { Urgency::Critical } else { Urgency::Normal },
            if stopped {
                format!("Wallpaper stopped on {}", view.screen.name)
            } else {
                format!("Wallpaper slowed on {}", view.screen.name)
            },
            "Over budget. In asciimural → Screens, lower the frame rate in Customize or choose a lighter wallpaper.".into(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Urgency::{Critical, Normal};

    #[test]
    fn a_warning_escalates_once_and_nothing_repeats() {
        let mut seen = HashMap::new();
        let mut admit = |key: &str, urgency| admit(&mut seen, PathBuf::from(key), urgency);
        // Slowed, slowed again, then stopped, then stopped and failing again.
        assert!(admit("a", Normal));
        assert!(!admit("a", Normal));
        assert!(admit("a", Critical), "escalation is told");
        assert!(!admit("a", Critical));
        assert!(!admit("a", Normal), "no step down after critical");
        // Critical first: never followed by anything.
        assert!(admit("b", Critical));
        assert!(!admit("b", Normal));
        assert!(!admit("b", Critical));
        // Each wallpaper on its own.
        assert!(admit("c", Normal));
        assert!(admit("d", Normal));
    }
}
