//! macOS backend. Not written yet: see `docs/platforms.md`.

use crate::NotSupported;

/// Starts the wallpaper on this backend.
pub fn start() -> Result<(), NotSupported> {
    Err(NotSupported {
        what: "the wallpaper on macOS",
        when: "after the first version",
    })
}
