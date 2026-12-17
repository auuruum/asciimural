//! `asciimural path`: the terminal command, shared with Settings and the
//! Windows installer (`docs/cli-path.md`).

use std::path::Path;

use asciimural_platform::cli_path::System;

use crate::{BoxError, PathAction};

pub(crate) fn run(action: PathAction) -> Result<(), BoxError> {
    let profile = asciimural_ipc::Profile::current()?;
    let exe = std::env::current_exe()?;
    let system = System::new(
        &exe,
        profile.portable(),
        profile.cli_path_record().map(Path::to_path_buf),
    );
    let message = match action {
        PathAction::Status => system.state()?.hint(),
        PathAction::Add => system.set(true)?,
        PathAction::Remove => system.set(false)?,
    };
    println!("{message}");
    Ok(())
}
