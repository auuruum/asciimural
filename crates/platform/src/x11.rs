//! X11 backend. Not written yet: see `docs/platforms.md`.

use crate::NotSupported;

/// Starts the wallpaper on this backend.
pub fn start() -> Result<(), NotSupported> {
    Err(NotSupported {
        what: "the wallpaper on X11",
        when: "after the first version",
    })
}
