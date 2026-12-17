//! Desktop notifications the daemon sends: at most one per
//! wallpaper per session, so a problem is told once, not every frame.

use std::collections::HashSet;
use std::path::PathBuf;

use asciimural_platform::notify::{Notification, Urgency};

use crate::scene::View;

type Delivery = Box<dyn Fn(Notification) -> Result<(), String> + Send>;

#[derive(Default)]
pub(crate) struct Notices {
    attempted: HashSet<PathBuf>,
    deliver: Option<Delivery>,
}

impl Notices {
    pub fn new(deliver: impl Fn(Notification) -> Result<(), String> + Send + 'static) -> Self {
        Self {
            deliver: Some(Box::new(deliver)),
            ..Self::default()
        }
    }

    /// Sends a notification about `wallpaper` unless already attempted.
    /// A failed attempt is not retried on each frame or on another screen.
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
        if !self.attempted.insert(key) {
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
