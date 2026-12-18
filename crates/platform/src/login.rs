//! Owned Windows login startup, shared by Settings, tray and installers.
//! Native storage is a boundary so callers can exercise policy without ever
//! modifying a user's startup registrations.

use std::io;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{RUN_KEY, RUN_VALUE};

fn blocked_error() -> io::Error {
    io::Error::other(
        "Windows has disabled login startup or its approval could not be verified. Enable asciimural in Windows Settings → Apps → Startup.",
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunEntry {
    Command(String),
    /// A value of an unexpected type or malformed encoding.
    Other,
}

/// The single asciimural value in the per-user Run key, not the entire key.
pub trait RunStore {
    fn read(&self) -> io::Result<Option<RunEntry>>;
    fn write(&mut self, command: &str) -> io::Result<()>;
    fn remove(&mut self) -> io::Result<()>;
    /// Whether Windows has disabled or cannot verify this entry's approval.
    fn blocked(&self) -> io::Result<bool> {
        Ok(false)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Off,
    On,
    /// A different copy, command or value type owns the name.
    Foreign,
    Portable,
    Blocked,
}

pub struct WindowsStartup {
    executable: String,
    portable: bool,
}

impl WindowsStartup {
    /// Supply the absolute executable path and the centrally resolved profile.
    pub fn new(executable: &str, portable: bool) -> Self {
        Self {
            executable: executable.into(),
            portable,
        }
    }

    fn command(&self) -> String {
        format!("\"{}\" daemon --login", self.executable)
    }

    pub fn state(&self, store: &impl RunStore) -> io::Result<State> {
        if self.portable {
            return Ok(State::Portable);
        }
        Ok(match store.read()? {
            None => State::Off,
            Some(RunEntry::Command(command)) if command == self.command() => {
                if store.blocked()? {
                    State::Blocked
                } else {
                    State::On
                }
            }
            Some(_) => State::Foreign,
        })
    }

    /// Changing login startup never starts or stops a running daemon.
    pub fn set(&self, store: &mut impl RunStore, on: bool) -> io::Result<()> {
        match (self.state(store)?, on) {
            (State::Portable, _) => Err(io::Error::other(
                "Start at login isn't available in portable mode.",
            )),
            (State::Foreign, _) => Err(io::Error::other(
                "Another copy or a stale entry owns Start at login. Disable it from that copy or inspect the Windows Run entry; it was left unchanged.",
            )),
            (State::Blocked, true) => Err(blocked_error()),
            (State::Off, true) => {
                let bytes = self.executable.as_bytes();
                let absolute = self.executable.starts_with(r"\\")
                    || (bytes.len() >= 3
                        && bytes[0].is_ascii_alphabetic()
                        && bytes[1] == b':'
                        && matches!(bytes[2], b'\\' | b'/'));
                if !absolute || self.executable.contains(['"', '\0', '\r', '\n']) {
                    return Err(io::Error::other(
                        "Start at login needs an absolute, safely quoted Windows executable path.",
                    ));
                }
                let command = self.command();
                if command.encode_utf16().count() > 260 {
                    return Err(io::Error::other(
                        "Windows limits login commands to 260 characters. Move asciimural to a shorter path.",
                    ));
                }
                store.write(&command)?;
                if store.blocked()? {
                    Err(blocked_error())
                } else {
                    Ok(())
                }
            }
            (State::On | State::Blocked, false) => store.remove(),
            _ => Ok(()),
        }
    }
}
