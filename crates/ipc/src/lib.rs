//! Versioned local IPC shared by the daemon, CLI, and future app.
//! See `docs/ipc.md` for the wire contract.

mod client;
mod endpoint;
mod lines;
mod profile;

pub use client::{Client, ClientError, Subscription};
pub use endpoint::{AppIdentity, AppLock, Endpoint, Listener, Stream};
pub use lines::{FrameError, Lines, MAX_LINE_BYTES};
pub use profile::Profile;

use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 3;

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
        /// The revision of the file a client checked (`asciimural set`
        /// measures its cost first). The daemon refuses the request if the
        /// file changed since, so what it shows is what was checked.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        checked: Option<String>,
    },
    Next,
    Pause,
    Resume,
    /// Stop this profile's daemon and manager, without changing login settings.
    Quit,
    List,
    Status,
    GetSettings,
    SetSettings {
        expected: String,
        toml: String,
    },
    Subscribe,
    /// What the daemon and each screen cost (`asciimural resources`).
    Resources,
    /// The text of the version of a selected wallpaper file the daemon
    /// shows, which may be older than the file (a later save failed) or
    /// newer than an event the client is handling.
    Source {
        wallpaper: String,
    },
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
    Resources {
        resources: Resources,
    },
    Source {
        text: String,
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
    Quit,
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
    /// `static`, `frames`, `script` or `shader`; `null` for the error
    /// wallpaper.
    #[serde(default)]
    pub kind: Option<String>,
    /// Something the user should know that didn't stop it: an edit of the
    /// file that couldn't be loaded (the previous version keeps running), or
    /// a shader slowed down to stay in budget.
    #[serde(default)]
    pub warning: Option<String>,
}

/// Why a screen costs more than it should (ADR 0024).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HeavyReason {
    /// A shader runs on the software adapter because there is no working
    /// GPU.
    SoftwareNoGpu,
    /// A shader runs on the software adapter because `renderer = "cpu"`.
    SoftwareChosen,
    /// A shader goes over its budget.
    SlowShader,
    /// Drawing takes more than 5% of a core, averaged over 10 seconds.
    Busy,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Heavy {
    pub reason: HeavyReason,
    /// For people: "software adapter: no GPU · 7.5% of a core".
    pub detail: String,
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
    /// Set only when the desktop designates a primary display.
    #[serde(default)]
    pub primary: bool,
    /// A temporary label, not a settings key. Only defaults can be used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignment_warning: Option<String>,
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
    /// The hardware GPU that presents it now, by name and API. Absent on
    /// the CPU, and from daemons that don't report it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<String>,
    /// Why this screen can't use the GPU it was set to use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_problem: Option<String>,
    pub covered: bool,
    pub fps: f64,
    /// Set when the screen is heavy; `null` otherwise.
    #[serde(default)]
    pub heavy: Option<Heavy>,
}

/// One process's use of the machine.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProcessUsage {
    pub pid: u32,
    /// Share of one core, in percent, averaged over the last 10 seconds.
    pub cpu_percent: Option<f64>,
    /// Resident memory in bytes, or unavailable.
    pub memory_bytes: Option<u64>,
    /// Local video memory the driver reports for the process, on all
    /// adapters: the sum of `video.adapters[].local`. Zero is measured;
    /// `null` means that any part of it is unknown.
    pub video_driver_bytes: Option<u64>,
    /// The same measurement in detail. Absent from older daemons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<VideoMemory>,
}

/// What the OS or the driver counts as one process's video memory. Never an
/// estimate.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct VideoMemory {
    pub state: VideoState,
    /// Why there is no measurement, for people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The adapters the process holds memory on, each once. Empty with
    /// `measured`: it holds none.
    #[serde(default)]
    pub adapters: Vec<AdapterMemory>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VideoState {
    Measured,
    /// This can't be measured from here, now or later.
    Unsupported,
    /// Measuring failed this time, or the driver lacks the counter.
    #[default]
    Unavailable,
}

/// One process on one adapter, shared by all its devices and screens there.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AdapterMemory {
    /// Tells adapters of the same name apart until the computer restarts.
    pub id: String,
    pub name: String,
    /// The counter: `dxgi`, `drm`, `nvml` or `metal`.
    pub source: String,
    /// The adapter's own memory, or system memory on one without any;
    /// `null` when the counter is missing.
    pub local: Option<MemorySegment>,
    /// System memory it uses besides that; `null` when the counter is missing.
    pub non_local: Option<MemorySegment>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemorySegment {
    pub used_bytes: u64,
    /// What the OS lets the process use at the moment, when it says.
    pub budget_bytes: Option<u64>,
}

impl VideoMemory {
    fn total(&self, segment: impl Fn(&AdapterMemory) -> Option<MemorySegment>) -> Option<u64> {
        if self.state != VideoState::Measured {
            return None;
        }
        self.adapters
            .iter()
            .try_fold(0, |sum, a| Some(sum + segment(a)?.used_bytes))
    }

    /// Local memory on all adapters, `None` if any of it is unknown.
    pub fn local(&self) -> Option<u64> {
        self.total(|a| a.local)
    }

    /// Non-local memory on all adapters, `None` if any of it is unknown.
    pub fn non_local(&self) -> Option<u64> {
        self.total(|a| a.non_local)
    }
}

impl std::fmt::Display for AdapterMemory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mib = |bytes: u64| format!("{:.0}", bytes as f64 / 1_048_576.0);
        write!(f, "{}: ", self.name)?;
        for (i, (kind, segment)) in [("local", self.local), ("non-local", self.non_local)]
            .into_iter()
            .enumerate()
        {
            if i > 0 {
                f.write_str(" · ")?;
            }
            match segment {
                Some(MemorySegment {
                    used_bytes,
                    budget_bytes: Some(budget),
                }) => write!(f, "{} of {} MiB {kind}", mib(used_bytes), mib(budget))?,
                Some(s) => write!(f, "{} MiB {kind}", mib(s.used_bytes))?,
                None => write!(f, "{kind} not reported")?,
            }
        }
        Ok(())
    }
}

/// The adapter that really draws a screen.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScreenAdapter {
    pub name: String,
    /// `dx12`, `vulkan`, `metal` or `gl`.
    pub backend: String,
    /// `integrated`, `discrete`, `virtual`, `software` or `other`.
    pub kind: String,
}

impl std::fmt::Display for ScreenAdapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let backend = match self.backend.as_str() {
            "dx12" => "DirectX 12",
            "vulkan" => "Vulkan",
            "metal" => "Metal",
            "gl" => "OpenGL",
            other => other,
        };
        write!(f, "{} · {backend} · {}", self.name, self.kind)
    }
}

/// What one screen costs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ScreenUsage {
    pub id: u32,
    pub name: String,
    pub wallpaper: Option<WallpaperStatus>,
    pub renderer: Option<Renderer>,
    /// The adapter that draws it now: the GPU, or the software adapter for a
    /// shader on the CPU. Absent when the CPU draws without one, while no
    /// path is selected, and from older daemons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter: Option<ScreenAdapter>,
    /// A shader on the software adapter.
    pub software: bool,
    /// Frames per second it aims for, and what it draws.
    pub fps_target: f64,
    pub fps: f64,
    /// Share of one core, in percent, averaged over the last 10 seconds.
    pub cpu_percent: f64,
    /// Average CPU and GPU time per drawn frame, in milliseconds.
    pub frame_cpu_ms: f64,
    pub frame_gpu_ms: Option<f64>,
    /// Video memory asciimural holds for this screen, in bytes. An estimate.
    pub video_bytes: u64,
    pub heavy: Option<Heavy>,
}

impl ScreenUsage {
    /// [`Self::video_bytes`] once the screen has drawn on the path it is on:
    /// a screen on the GPU never really holds nothing.
    pub fn video_estimate(&self) -> Option<u64> {
        match self.renderer {
            Some(Renderer::Gpu) => Some(self.video_bytes).filter(|&n| n > 0),
            Some(Renderer::Cpu) => Some(self.video_bytes),
            None => None,
        }
    }
}

/// The `resources` response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Resources {
    pub daemon: ProcessUsage,
    /// The hardware GPU in use, if any screen uses it.
    pub gpu: Option<String>,
    /// The software adapter in use, if a shader runs on the CPU.
    pub software: Option<String>,
    /// Video memory asciimural holds (screens plus the glyph atlas). An
    /// estimate, part of what `daemon` measures: never add the two.
    pub video_bytes: u64,
    pub screens: Vec<ScreenUsage>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Status {
    /// Why the desktop backend cannot attach, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_error: Option<String>,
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
