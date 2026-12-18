//! The terminal command: an explicit, reversible per-user setup that lets a
//! terminal run `asciimural` from any folder (`docs/cli-path.md`, ADR 0035).
//!
//! Every change is recorded when it is made, and only recorded changes that
//! are still exactly as written are undone. Something already there, even
//! if it runs this very copy, is never claimed. Reading state never writes.
//! Shared by Settings, `asciimural path` and the Windows installer.

use std::io;
use std::path::{Path, PathBuf};

#[cfg(unix)]
mod unix;
#[cfg(any(windows, test))]
mod user_env;
#[cfg(windows)]
mod windows;
#[cfg(any(windows, test))]
pub mod windows_path;

#[cfg(unix)]
pub use unix::Unix;
#[cfg(any(windows, test))]
pub use user_env::{Environment, Owned, UserPath, WindowsCli};
#[cfg(windows)]
pub use windows::Registry;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// Nothing is set up. Turning it on makes exactly the change described.
    Off(String),
    /// This profile's setup is in place.
    On(Reach),
    /// Terminals already run this copy, without a setup of ours.
    Present,
    /// Another copy, which still exists, set it up.
    Foreign(String),
    /// A copy that no longer exists set it up. Turning it off removes what
    /// is left of it.
    Stale,
    /// Edited outside asciimural, so it is left alone. Says what to fix.
    Changed(String),
    /// Can't be set up safely here. Says why.
    Unavailable(String),
    Portable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reach {
    /// This process already finds this copy as `asciimural`.
    Ready,
    /// New terminals will. Says what to do.
    NewTerminal(String),
    /// Another program with the same name comes first.
    Shadowed(String),
}

impl State {
    /// Whether asciimural set it up for this profile: the switch position.
    pub fn owned(&self) -> bool {
        matches!(self, State::On(_) | State::Stale | State::Changed(_))
    }

    /// Whether turning the switch is safe now.
    pub fn changeable(&self) -> bool {
        matches!(self, State::Off(_) | State::On(_) | State::Stale)
    }

    /// One sentence for Settings and `asciimural path`.
    pub fn hint(&self) -> String {
        match self {
            State::Off(plan) => plan.clone(),
            State::On(Reach::Ready) => "Terminals can run asciimural from any folder.".into(),
            State::On(Reach::NewTerminal(what)) => what.clone(),
            State::On(Reach::Shadowed(other)) => {
                format!("Set up, but {other} comes first on PATH and runs instead.")
            }
            State::Present => {
                "Terminals already run this copy. asciimural didn't set that up, so it leaves it alone."
                    .into()
            }
            State::Foreign(copy) => {
                format!("Another copy ({copy}) set this up. Turn it off from that copy.")
            }
            State::Stale => {
                "A copy that no longer exists set this up. Turn this off to remove what it left."
                    .into()
            }
            State::Changed(what) | State::Unavailable(what) => what.clone(),
            State::Portable => "Portable copies never change your terminal setup.".into(),
        }
    }
}

/// This copy's terminal command on this computer, for the current user.
pub struct System {
    exe: PathBuf,
    portable: bool,
    #[cfg_attr(not(unix), allow(dead_code))]
    record: Option<PathBuf>,
}

impl System {
    /// `exe` is this executable. `record` is where the installed profile
    /// keeps what was changed on Linux and macOS; Windows keeps it in the
    /// registry. Portable copies are never read or changed.
    pub fn new(exe: &Path, portable: bool, record: Option<PathBuf>) -> Self {
        Self {
            exe: exe.to_path_buf(),
            portable,
            record,
        }
    }

    pub fn state(&self) -> io::Result<State> {
        if self.portable {
            return Ok(State::Portable);
        }
        self.native_state()
    }

    /// Turn it on or off. Returns what happened, in one sentence.
    pub fn set(&self, on: bool) -> io::Result<String> {
        if self.portable {
            return Err(io::Error::other(State::Portable.hint()));
        }
        self.native_set(on)
    }

    #[cfg(unix)]
    fn unix(&self) -> io::Result<Unix> {
        let record = self
            .record
            .clone()
            .ok_or_else(|| io::Error::other("can't find the profile's data folder"))?;
        Unix::from_env(&self.exe, record)
    }

    #[cfg(unix)]
    fn native_state(&self) -> io::Result<State> {
        self.unix()?.state()
    }

    #[cfg(unix)]
    fn native_set(&self, on: bool) -> io::Result<String> {
        self.unix()?.set(on)
    }

    #[cfg(windows)]
    fn native_state(&self) -> io::Result<State> {
        match windows::folder(&self.exe)? {
            Ok(dir) => WindowsCli::new(&dir).state(&Registry::user()),
            Err(state) => Ok(state),
        }
    }

    /// Uninstallation must not clean up a different copy's stale record,
    /// even if that copy disappeared since Setup last checked.
    #[cfg(windows)]
    pub fn remove_current(&self) -> io::Result<()> {
        if self.portable {
            return Err(io::Error::other(State::Portable.hint()));
        }
        let dir = windows::folder(&self.exe)?.map_err(|s| io::Error::other(s.hint()))?;
        let _mutation = windows::Mutation::lock()?;
        WindowsCli::new(&dir).remove_current(&mut Registry::user())
    }

    #[cfg(windows)]
    fn native_set(&self, on: bool) -> io::Result<String> {
        match windows::folder(&self.exe)? {
            Ok(dir) => {
                let _mutation = windows::Mutation::lock()?;
                WindowsCli::new(&dir).set(&mut Registry::user(), on)
            }
            Err(state) => Err(io::Error::other(state.hint())),
        }
    }
}
