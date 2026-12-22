//! One sanitized, read-only report for diagnostics clients. Probe inputs
//! never become report strings: only fixed messages and typed facts do.

use std::io::Read;
use std::path::Path;
use std::time::Duration;
use std::{fmt, fs, io};

use asciimural_core::{Config, config::GpuPreference};
use asciimural_ipc::{
    Client, ClientError, Endpoint, ErrorCode, Failure, Profile, Request, Response,
};
use serde::Serialize;

mod native;
pub use native::run_native_probe;

#[derive(Debug, Serialize)]
pub struct Report {
    version: u32,
    os: &'static str,
    arch: &'static str,
    checks: Vec<Check>,
    #[serde(skip)]
    native_start: usize,
}

impl Report {
    pub fn platform(&self) -> (&'static str, &'static str) {
        (self.os, self.arch)
    }

    pub fn checks(&self) -> &[Check] {
        &self.checks
    }

    pub fn profile_checks(&self) -> &[Check] {
        &self.checks[..self.native_start]
    }

    pub fn native_checks(&self) -> &[Check] {
        &self.checks[self.native_start..]
    }

    pub fn has_errors(&self) -> bool {
        self.checks
            .iter()
            .any(|check| check.severity == Severity::Error)
    }
}

impl fmt::Display for Report {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(out, "asciimural doctor — {} ({})", self.os, self.arch)?;
        for check in &self.checks {
            writeln!(
                out,
                "[{}] {}: ({}) {}",
                check.severity, check.id, check.state, check.summary
            )?;
            if let Some(suggestion) = check.suggestion {
                writeln!(out, "  {suggestion}")?;
            }
        }
        Ok(())
    }
}

#[derive(Debug, Serialize)]
pub struct Check {
    pub id: &'static str,
    pub state: State,
    pub severity: Severity,
    pub summary: &'static str,
    pub suggestion: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Ok,
    Missing,
    Offline,
    Invalid,
    Incompatible,
    Unavailable,
    Unsupported,
    Failed,
    TimedOut,
    Denied,
}

impl fmt::Display for State {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::Ok => "ok",
            Self::Missing => "missing",
            Self::Offline => "offline",
            Self::Invalid => "invalid",
            Self::Incompatible => "incompatible",
            Self::Unavailable => "unavailable",
            Self::Unsupported => "unsupported",
            Self::Failed => "failed",
            Self::TimedOut => "timed_out",
            Self::Denied => "denied",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

impl fmt::Display for Severity {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Error => "error",
        })
    }
}

/// Inspect the selected profile on a worker, with Tokio I/O and time enabled.
/// Local file inspection is synchronous. Nothing prepares or starts a profile.
pub async fn collect() -> Report {
    collect_profile(Profile::current().ok().as_ref()).await
}

/// Check a profile the caller has already selected, without opening it for writing.
pub async fn collect_profile(profile: Option<&Profile>) -> Report {
    let (config_check, preferred) = profile
        .map(|p| config(p.config()))
        .unwrap_or_else(|| (not_checked("config"), None));
    let profile_checks = async {
        match profile {
            Some(profile) => vec![
                check(
                    "profile",
                    State::Ok,
                    Severity::Info,
                    if profile.portable() {
                        "Portable profile selected."
                    } else {
                        "Installed profile selected."
                    },
                    None,
                ),
                config_check,
                library(profile.library()),
                ipc(profile.endpoint()).await,
            ],
            None => vec![
                check(
                    "profile",
                    State::Unavailable,
                    Severity::Error,
                    "Could not locate the profile.",
                    Some(
                        "Check the executable directory, portable.flag and the absolute runtime directory override, if set.",
                    ),
                ),
                config_check,
                not_checked("library"),
                not_checked("ipc"),
            ],
        }
    };
    let (mut checks, native) = tokio::join!(
        profile_checks,
        native::collect(profile, preferred.as_deref())
    );
    let native_start = checks.len();
    checks.extend(native);
    Report {
        version: 1,
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        checks,
        native_start,
    }
}

fn check(
    id: &'static str,
    state: State,
    severity: Severity,
    summary: &'static str,
    suggestion: Option<&'static str>,
) -> Check {
    Check {
        id,
        state,
        severity,
        summary,
        suggestion,
    }
}

fn not_checked(id: &'static str) -> Check {
    check(
        id,
        State::Unavailable,
        Severity::Warning,
        "Could not check without a resolved profile.",
        Some("Resolve the profile problem and run doctor again."),
    )
}

fn config(path: &Path) -> (Check, Option<String>) {
    use crate::settings::MAX_SETTINGS;

    let read = || -> io::Result<Vec<u8>> {
        // Do not open a directory, device or FIFO as a settings file.
        if !path.metadata()?.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(MAX_SETTINGS as u64 + 1)
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    let status = match read() {
        Ok(bytes) => {
            let parsed = (bytes.len() <= MAX_SETTINGS)
                .then(|| std::str::from_utf8(&bytes).ok())
                .flatten()
                .and_then(|text| Config::parse(text).ok());
            return match parsed {
                Some(settings) => (
                    check(
                        "config",
                        State::Ok,
                        Severity::Info,
                        "Settings file is valid.",
                        None,
                    ),
                    match settings.config.gpu {
                        GpuPreference::Named(name) => Some(name),
                        _ => None,
                    },
                ),
                None => (invalid_config(), None),
            };
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => check(
            "config",
            State::Missing,
            Severity::Info,
            "No settings file; defaults apply on first run.",
            Some("No action is needed for a new profile."),
        ),
        Err(e) if e.kind() == io::ErrorKind::InvalidData => invalid_config(),
        Err(_) => check(
            "config",
            State::Unavailable,
            Severity::Warning,
            "Could not read the settings file.",
            Some("Check that config.toml and its parent directory are readable."),
        ),
    };
    (status, None)
}

fn invalid_config() -> Check {
    check(
        "config",
        State::Invalid,
        Severity::Error,
        "Settings are invalid.",
        Some(
            "Review config.toml for invalid values or TOML syntax. Use a regular UTF-8 file of at most 128 KiB.",
        ),
    )
}

fn library(path: &Path) -> Check {
    // Check directory access and the first iterator result without inspecting
    // entries or opening wallpaper sources.
    match fs::read_dir(path).and_then(|mut entries| entries.next().transpose()) {
        Ok(_) => check(
            "library",
            State::Ok,
            Severity::Info,
            "Wallpaper library is readable.",
            None,
        ),
        Err(e) if e.kind() == io::ErrorKind::NotFound => check(
            "library",
            State::Missing,
            Severity::Info,
            "No library directory; built-in wallpapers are available.",
            Some("Import a wallpaper if you want to populate the library."),
        ),
        Err(_) => check(
            "library",
            State::Unavailable,
            Severity::Warning,
            "Could not read the wallpaper library.",
            Some("Check that wallpapers is a directory and you have permission to read it."),
        ),
    }
}

async fn ipc(endpoint: &Endpoint) -> Check {
    // Doctor has no mutation to wait for. Budget the whole probe, not each
    // operation separately, and drop the connection on expiry.
    let result = tokio::time::timeout(Duration::from_secs(2), async {
        let mut client = Client::connect(endpoint).await?;
        client.request(Request::Status).await
    })
    .await
    .unwrap_or(Err(ClientError::Timeout));
    match result {
        Ok(Response::Status { .. }) => check(
            "ipc",
            State::Ok,
            Severity::Info,
            "Daemon answered a status request.",
            None,
        ),
        Err(
            ClientError::VersionMismatch { .. }
            | ClientError::Rejected(Failure {
                code: ErrorCode::Version,
                ..
            }),
        ) => check(
            "ipc",
            State::Incompatible,
            Severity::Error,
            "The daemon uses an incompatible IPC version.",
            Some(
                "Quit the old daemon from its own copy of asciimural, then use matching versions of the CLI and daemon.",
            ),
        ),
        Err(ClientError::Connect(e))
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            check(
                "ipc",
                State::Offline,
                Severity::Info,
                "No daemon is listening for this profile.",
                Some(
                    "No daemon is needed for offline commands. Open the manager if you want live playback.",
                ),
            )
        }
        Err(ClientError::Timeout) => check(
            "ipc",
            State::Unavailable,
            Severity::Warning,
            "The local IPC check timed out.",
            Some("Run doctor again once the daemon is responsive."),
        ),
        _ => check(
            "ipc",
            State::Unavailable,
            Severity::Warning,
            "Could not read daemon status.",
            Some(if cfg!(windows) {
                "Check that the same Windows account runs the CLI and daemon and that the local named pipe isn't busy."
            } else {
                "Check that the CLI and daemon use the same account and that the socket directory is private (mode 0700)."
            }),
        ),
    }
}
