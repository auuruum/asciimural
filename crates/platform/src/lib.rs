//! Desktop backends, one module per platform, selected with `cfg`.
//!
//! A backend that is not written yet returns [`NotSupported`], never panics.

use std::fmt;

#[cfg(all(unix, not(target_os = "macos")))]
pub mod gnome;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(all(unix, not(target_os = "macos")))]
pub mod wayland;
#[cfg(windows)]
pub mod windows;
#[cfg(all(unix, not(target_os = "macos")))]
pub mod x11;

/// Returned by any platform feature that is not available yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotSupported {
    /// What was attempted, for example "wallpaper on Wayland".
    pub what: &'static str,
    /// When it is expected, for example "milestone 2, feat/wayland".
    pub when: &'static str,
}

impl fmt::Display for NotSupported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} is not supported yet (planned: {})",
            self.what, self.when
        )
    }
}

impl std::error::Error for NotSupported {}

/// Starts drawing the wallpaper with the backend for the current desktop.
pub fn start_wallpaper() -> Result<(), NotSupported> {
    #[cfg(all(unix, not(target_os = "macos")))]
    return wayland::start();
    #[cfg(windows)]
    return windows::start();
    #[cfg(target_os = "macos")]
    return macos::start();
    #[allow(unreachable_code)]
    Err(NotSupported {
        what: "this operating system",
        when: "not planned",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stub_backend_reports_not_supported() {
        let err = start_wallpaper().unwrap_err();
        assert!(err.to_string().contains("not supported yet"));
    }
}
