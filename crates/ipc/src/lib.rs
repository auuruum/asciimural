//! Versioned local IPC shared by the daemon, CLI, and future app.
//! See `docs/ipc.md` for the wire contract.

mod client;
mod endpoint;
mod lines;

pub use client::{Client, ClientError, Subscription};
pub use endpoint::{AppLock, Endpoint, Listener, Stream};
pub use lines::{FrameError, Lines, MAX_LINE_BYTES};

use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
pub struct RequestFrame {
    pub version: u32,
    pub id: u64,
    #[serde(flatten)]
    pub request: Request,
}

impl RequestFrame {
    /// Reject mismatched versions before interpreting the request payload.
    pub fn decode(line: &[u8]) -> Result<Self, (Option<u64>, Failure)> {
        let protocol = |detail: String| {
            Failure::new(
                ErrorCode::Protocol,
                format!("invalid IPC request: {detail}"),
            )
        };
        let text = std::str::from_utf8(line).map_err(|e| (None, protocol(e.to_string())))?;
        if !text.trim_start().starts_with('{') {
            return Err((None, protocol("expected a JSON object".into())));
        }
        #[derive(Deserialize)]
        struct Header {
            version: u32,
            id: Option<u64>,
        }
        let Header { version, id } =
            serde_json::from_str(text).map_err(|e| (None, protocol(e.to_string())))?;
        if version != PROTOCOL_VERSION {
            return Err((
                id,
                Failure::new(
                    ErrorCode::Version,
                    format!(
                        "IPC version mismatch: daemon speaks {PROTOCOL_VERSION}, client speaks {version}"
                    ),
                ),
            ));
        }
        serde_json::from_str(text).map_err(|e| (id, protocol(e.to_string())))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "snake_case")]
pub enum Request {
    Set {
        wallpaper: String,
        screen: Option<String>,
    },
    Next,
    Pause,
    Resume,
    List,
    Status,
    GetSettings,
    SetSettings {
        expected: String,
        toml: String,
    },
    Subscribe,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ServerFrame {
    pub version: u32,
    pub id: Option<u64>,
    #[serde(flatten)]
    pub message: Message,
}

impl ServerFrame {
    pub fn new(id: Option<u64>, message: Message) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            id,
            message,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "message", rename_all = "snake_case")]
pub enum Message {
    Response { response: Response },
    Error { error: Failure },
    Event { event: Event },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Response {
    Ok,
    Library {
        wallpapers: Vec<LibraryEntry>,
    },
    Status {
        status: Status,
    },
    Settings {
        toml: String,
        disk_error: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryEntry {
    pub name: String,
    /// Value accepted by `set` and by `config.toml`.
    pub wallpaper: String,
    pub builtin: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    ScreenAdded { screen: ScreenStatus },
    ScreenRemoved { id: u32 },
    ScreenChanged { screen: ScreenStatus },
    WallpaperChanged { id: u32, wallpaper: WallpaperStatus },
    RendererChanged { id: u32, renderer: Option<Renderer> },
    PlaybackChanged { paused: bool },
    SettingsChanged { disk_error: Option<String> },
    Fps { id: u32, fps: f64 },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Renderer {
    Cpu,
    Gpu,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WallpaperStatus {
    pub selection: String,
    pub name: String,
    pub error: bool,
}

/// Where a screen sits in the desktop's layout, in logical (scaled)
/// coordinates.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScreenArea {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ScreenStatus {
    pub id: u32,
    pub name: String,
    pub description: String,
    pub width: u32,
    pub height: u32,
    /// `null` when the desktop doesn't say where the screen is.
    #[serde(default)]
    pub area: Option<ScreenArea>,
    /// Refresh rate in millihertz, `null` when unknown.
    #[serde(default)]
    pub refresh_mhz: Option<u32>,
    pub wallpaper: Option<WallpaperStatus>,
    pub renderer: Option<Renderer>,
    pub covered: bool,
    pub fps: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Status {
    pub paused: bool,
    pub screens: Vec<ScreenStatus>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Protocol,
    Version,
    Busy,
    InvalidWallpaper,
    UnknownScreen,
    InvalidSettings,
    SettingsConflict,
    Io,
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Failure {
    pub code: ErrorCode,
    pub detail: String,
}

impl Failure {
    pub fn new(code: ErrorCode, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}

impl std::error::Error for Failure {}
