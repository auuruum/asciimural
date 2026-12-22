//! Shared by the tests that run the shipped binary from a scratch profile.

use std::path::Path;

/// Puts the binary under test at `exe`: a link, or a copy when `exe` is on
/// another filesystem.
pub fn place_exe(exe: &Path) {
    let source = Path::new(env!("CARGO_BIN_EXE_asciimural"));
    std::fs::hard_link(source, exe)
        .or_else(|_| copy(source, exe))
        .unwrap();
}

/// `cp` holds the writable file, not this process: a child that a parallel
/// test forks meanwhile would inherit it, and running the copy would fail
/// with "Text file busy".
#[cfg(unix)]
fn copy(source: &Path, exe: &Path) -> std::io::Result<()> {
    let status = std::process::Command::new("cp")
        .arg(source)
        .arg(exe)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!("cp: {status}")))
    }
}

#[cfg(windows)]
fn copy(source: &Path, exe: &Path) -> std::io::Result<()> {
    std::fs::copy(source, exe).map(|_| ())
}
