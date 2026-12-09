//! Wayland (wlr-layer-shell) backend. Not written yet: see `docs/platforms.md`.

use crate::NotSupported;

/// Starts the wallpaper on this backend.
pub fn start() -> Result<(), NotSupported> {
    Err(NotSupported {
        what: "the wallpaper on Wayland (wlr-layer-shell)",
        when: "milestone 2, feat/wayland",
    })
}
