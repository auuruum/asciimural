//! Desktop notifications, each desktop's own way.
//!
//! - Linux and the BSDs: the freedesktop `org.freedesktop.Notifications`
//!   D-Bus service. Every notification daemon speaks it: KDE, GNOME,
//!   COSMIC, Noctalia, mako, swaync, dunst.
//! - Windows: the daemon's existing notification-area icon (see [crate::tray]).
//! - macOS (`UNUserNotificationCenter`): not implemented yet.
//!
//! [`send`] never blocks the caller: it delivers on a background thread
//! and logs a failure.

use crate::NotSupported;

/// How much the notification matters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Urgency {
    Normal,
    Critical,
}

/// One notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    /// One line, for example "asciimural: Plasma is heavy on DP-1".
    pub summary: String,
    /// What happened and what to do, plain text.
    pub body: String,
    pub urgency: Urgency,
}

/// Shows `n` on the desktop, in the background.
pub fn send(n: Notification) {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let spawned = std::thread::Builder::new()
            .name("notify".into())
            .spawn(move || {
                if let Err(e) = freedesktop::send(&n) {
                    log::warn!("can't show a desktop notification ({e}): {}", n.summary);
                }
            });
        if let Err(e) = spawned {
            log::warn!("can't show a desktop notification: {e}");
        }
    }
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    {
        log::info!("{}: {}", n.summary, n.body);
        log::debug!("{}", unsupported());
    }
}

/// Whether the standalone [`send`] reaches the desktop here.
/// Windows routes warnings through its tray handle instead.
pub fn supported() -> Result<(), NotSupported> {
    if cfg!(all(unix, not(target_os = "macos"))) {
        Ok(())
    } else {
        Err(unsupported())
    }
}

fn unsupported() -> NotSupported {
    NotSupported {
        what: "desktop notifications on this system",
        when: "with the Windows and macOS backends",
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod freedesktop {
    use std::collections::HashMap;

    use zbus::zvariant::Value;

    use super::{Notification, Urgency};

    pub fn send(n: &Notification) -> Result<(), String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        runtime.block_on(async {
            let conn = zbus::Connection::session()
                .await
                .map_err(|e| e.to_string())?;
            let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
            let urgency: u8 = match n.urgency {
                Urgency::Normal => 1,
                Urgency::Critical => 2,
            };
            hints.insert("urgency", Value::from(urgency));
            hints.insert("desktop-entry", Value::from("asciimural"));
            let actions: Vec<&str> = Vec::new();
            conn.call_method(
                Some("org.freedesktop.Notifications"),
                "/org/freedesktop/Notifications",
                Some("org.freedesktop.Notifications"),
                "Notify",
                &(
                    "asciimural",
                    0u32,
                    "asciimural",
                    n.summary.as_str(),
                    n.body.as_str(),
                    actions,
                    hints,
                    -1i32,
                ),
            )
            .await
            .map_err(|e| e.to_string())?;
            Ok(())
        })
    }
}
