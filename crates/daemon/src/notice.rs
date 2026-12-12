//! Desktop notifications the daemon sends: at most one per
//! wallpaper per session, so a problem is told once, not every frame.

use std::collections::HashSet;

use asciimural_platform::notify::{self, Notification, Urgency};

#[derive(Default)]
pub(crate) struct Notices {
    sent: HashSet<String>,
}

impl Notices {
    /// Sends a notification about `wallpaper` unless already notified.
    pub fn once(&mut self, wallpaper: &str, kind: &'static str, summary: String, body: String) {
        if !self.sent.insert(wallpaper.to_owned()) {
            return;
        }
        let urgency = if kind == "heavy" {
            Urgency::Normal
        } else {
            Urgency::Critical
        };
        notify::send(Notification {
            summary,
            body,
            urgency,
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn once_per_wallpaper() {
        let mut n = super::Notices::default();
        assert!(n.sent.insert("a".into()));
        assert!(!n.sent.insert("a".into()));
        assert!(n.sent.insert("b".into()));
    }
}
