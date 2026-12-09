//! Windows backend. Not written yet: see `docs/platforms.md`.

use crate::{Error, Host, NotSupported};

/// Runs the wallpaper on this backend.
pub fn run(_host: Box<dyn Host>) -> Result<(), Error> {
    Err(Error::NotSupported(NotSupported {
        what: "the wallpaper on Windows",
        when: "after the first version",
    }))
}
