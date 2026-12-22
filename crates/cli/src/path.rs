//! `asciimural path`: the terminal command, shared with Settings and the
//! Windows installer (`docs/cli-path.md`).

use asciimural_platform::cli_path::System;

use crate::{BoxError, PathAction};

pub(crate) fn run(action: PathAction) -> Result<(), BoxError> {
    let exe = std::env::current_exe()?;
    let (portable, record) = asciimural_ipc::Profile::terminal_setup(&exe)?;
    let system = System::new(&exe, portable, record);
    let message = match action {
        PathAction::Status => system.state()?.hint(),
        PathAction::Add => system.set(true)?,
        PathAction::Remove => system.set(false)?,
    };
    println!("{message}");
    Ok(())
}
