//! Desktop backends, one module per platform, selected with `cfg`.
//!
//! A backend owns the screens and the event loop. It asks a [`Host`] (the
//! daemon) when each screen needs a new frame, draws and presents that frame,
//! and reports screens coming and going, the mouse, and fullscreen apps.
//!
//! A backend that is not written yet returns [`Error::NotSupported`], never
//! panics.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub use asciimural_core::config::{GpuPreference, MouseMode, RendererMode};
use asciimural_core::{Grid, Placement, Rgb};
pub use asciimural_sdk::{Button, Key};
pub use asciimural_shader::{AdapterId, GpuBackend, GpuClass, ShaderFrame};

#[cfg(any(windows, test, all(unix, not(target_os = "macos"))))]
mod auto;
pub mod cli_path;
pub mod diagnostics;
#[cfg(any(windows, test, all(unix, not(target_os = "macos"))))]
mod failure;
#[cfg(all(unix, not(target_os = "macos")))]
pub mod gnome;
#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
mod gpu;
#[cfg(all(unix, not(target_os = "macos")))]
mod hyprland;
#[cfg(windows)]
pub mod installer;
pub mod login;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod manager;
pub mod notify;
pub mod power;
pub mod process;
pub mod tray;
pub mod video_memory;
#[cfg(all(unix, not(target_os = "macos")))]
pub mod wayland;
#[cfg(any(windows, test))]
pub mod windows;
#[cfg(all(unix, not(target_os = "macos")))]
pub mod x11;

/// Returned by any platform feature that is not available yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotSupported {
    /// What was attempted, for example "wallpaper on Wayland".
    pub what: &'static str,
    /// When it is expected, for example "milestone 2, feat/wayland".
    pub when: &'static str,
}

impl fmt::Display for NotSupported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} is not supported yet (planned: {})",
            self.what, self.when
        )
    }
}

impl std::error::Error for NotSupported {}

/// Why a backend stopped or could not start.
#[derive(Debug)]
pub enum Error {
    DesktopOwned,
    NotSupported(NotSupported),
    /// Something went wrong talking to the desktop.
    Failed(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::DesktopOwned => f.write_str("Another asciimural profile owns this desktop. Quit that profile before starting this one. Offline work is still available."),
            Error::NotSupported(n) => n.fmt(f),
            Error::Failed(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for Error {}

impl From<NotSupported> for Error {
    fn from(n: NotSupported) -> Self {
        Error::NotSupported(n)
    }
}

/// Identifies a screen for as long as it is connected.
pub type ScreenId = u32;

/// One monitor, as the backend sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub id: ScreenId,
    /// True for the desktop's primary output, if the OS designates one.
    pub primary: bool,
    /// A connector or stable output key, or a temporary label if ambiguous.
    pub name: String,
    /// When present, only the defaults apply. Never persist by this label.
    pub assignment_warning: Option<String>,
    /// Make and model, when the desktop reports them.
    pub description: String,
    /// Size of the image to draw, in pixels.
    pub width: u32,
    pub height: u32,
    /// Position and size in the desktop's logical layout, when known.
    pub area: Option<Area>,
    /// Refresh rate in millihertz, when known.
    pub refresh_mhz: Option<u32>,
}

impl Screen {
    pub fn settings_key(&self) -> &str {
        if self.assignment_warning.is_some() {
            "default"
        } else {
            &self.name
        }
    }
}

/// A rectangle in the desktop's logical (scaled) coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Mouse input on one screen. Positions are in the screen's image pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PointerEvent {
    Moved {
        x: f32,
        y: f32,
    },
    /// The cursor left the screen, or went over a window.
    Left,
    Button {
        button: Button,
        pressed: bool,
        x: f32,
        y: f32,
    },
    /// Scroll in lines, positive `dy` down.
    Scroll {
        dx: f32,
        dy: f32,
    },
}

/// Keyboard events from a focused wallpaper surface only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyboardEvent {
    Down(Key),
    Up(Key),
    Text(char),
    Left,
}

/// Wakes the backend's event loop from any thread; it then calls
/// [`Host::woken`].
#[derive(Clone)]
pub struct Waker(Arc<dyn Fn() + Send + Sync>);

impl Waker {
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Waker {
        Waker(Arc::new(wake))
    }

    pub fn wake(&self) {
        (self.0)()
    }
}

impl fmt::Debug for Waker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Waker")
    }
}

/// A wallpaper frame ready to draw, after scripts, layout and effects.
pub struct Frame<'a> {
    pub picture: Picture<'a>,
    pub placement: Placement,
    pub background: Rgb,
}

/// What a frame shows.
pub enum Picture<'a> {
    /// Cells ready to draw (static, frames and scripts).
    Grid(&'a Grid),
    /// A shader still to run: on the GPU it never leaves the GPU; on the
    /// CPU the backend runs it on the software adapter first.
    Shader(ShaderFrame<'a>),
}

/// Process CPU time since `before`, all threads. Zero when unavailable.
#[cfg(any(windows, test, all(unix, not(target_os = "macos"))))]
pub(crate) fn spent(before: Option<Duration>, now: Option<Duration>) -> Duration {
    before
        .zip(now)
        .map(|(before, now)| now.saturating_sub(before))
        .unwrap_or_default()
}

/// What drawing one frame cost, reported with [`Host::shown`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Drawn {
    /// The frame reached the screen; `false` if the screen already showed
    /// it and the backend skipped the duplicate.
    pub presented: bool,
    /// CPU time of the whole process while preparing and drawing it.
    pub cpu: Duration,
    /// GPU time of a recent shader frame on this screen, when the GPU can
    /// measure it.
    pub gpu: Option<Duration>,
    /// The shader ran on the software adapter.
    pub software: bool,
    /// Bytes of video memory this screen holds (its swapchain, buffers and
    /// shader state; the shared glyph atlas is in [`Adapters`]).
    pub video_memory: u64,
}

/// The GPU devices the backend has open.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Adapters {
    /// The hardware GPU, by name and API, when a screen uses it.
    pub gpu: Option<String>,
    /// Video memory the GPU renderer holds for all screens (glyph atlas).
    pub gpu_memory: u64,
    /// The software adapter, when a shader runs on the CPU.
    pub software: Option<AdapterId>,
}

/// The hardware GPU behind one screen, whatever the setting asked for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ScreenGpu {
    /// Nothing here needs a GPU (now).
    #[default]
    Unused,
    /// The adapter that presents it.
    Used(AdapterId),
    /// A GPU was asked for and can't be used here; the reason, for people.
    Unavailable(String),
}

/// A screen's selected presentation path, not its renderer preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveRenderer {
    Cpu,
    Gpu,
}

/// What a backend needs from the daemon. Every call happens on the
/// backend's thread.
pub trait Host {
    /// Called once, before anything else.
    fn started(&mut self, waker: Waker) -> Result<(), Error>;
    /// Someone called the [`Waker`]: reload whatever changed.
    fn woken(&mut self);
    /// Return from the event loop successfully when the user requests Quit.
    fn should_quit(&self) -> bool;
    /// System-wide loss of the desktop, independent of user pause and coverage.
    fn suspended(&mut self, suspended: bool);
    /// How the backend should handle the mouse. Read after every call.
    fn mouse_mode(&self) -> MouseMode;
    /// The renderer setting for this screen.
    fn renderer_mode(&self, id: ScreenId) -> RendererMode;
    /// Which GPU screens use when their renderer needs one.
    fn gpu_preference(&self) -> &GpuPreference;
    /// The screen shows a shader wallpaper: with `auto` it starts on the
    /// GPU, and on the CPU it runs on the software adapter.
    fn shows_shader(&self, id: ScreenId) -> bool;
    /// The wallpaper cannot run on this screen. Show `message` instead.
    fn wallpaper_failed(&mut self, id: ScreenId, message: &str);
    /// A presentation path was selected, or cleared while it is being replaced.
    fn renderer_changed(&mut self, id: ScreenId, renderer: Option<ActiveRenderer>);
    /// The GPU this screen really uses changed, or the reason it has none.
    /// Comes before [`Host::renderer_changed`].
    fn gpu_changed(&mut self, id: ScreenId, gpu: ScreenGpu);
    /// Request a fresh frame, e.g. after changing the presentation path.
    fn redraw(&mut self, id: ScreenId);
    /// Report a desktop attachment failure without stopping control requests.
    /// Clear it once presentation is safe again.
    fn desktop_error(&mut self, message: Option<&str>);
    /// A screen appeared, or its size changed.
    fn screen(&mut self, screen: &Screen);
    fn screen_removed(&mut self, id: ScreenId);
    /// A fullscreen app started or stopped covering the screen.
    fn covered(&mut self, id: ScreenId, covered: bool);
    fn pointer(&mut self, id: ScreenId, event: PointerEvent, now: Instant);
    fn wants_keyboard(&self, id: ScreenId) -> bool;
    fn keyboard(&mut self, id: ScreenId, event: KeyboardEvent);
    /// When the screen next needs drawing; `None` means not until something
    /// changes. A time in the past means now.
    fn next_frame(&mut self, id: ScreenId, now: Instant) -> Option<Instant>;
    /// Prepares the frame to present on this screen.
    fn frame(&mut self, id: ScreenId, now: Instant) -> Option<Frame<'_>>;
    /// The devices in use changed.
    fn adapters(&mut self, adapters: Adapters);
    /// The frame is now shown, and what it cost.
    fn shown(&mut self, id: ScreenId, now: Instant, drawn: Drawn);
}

/// A desktop reserved for this daemon's lifetime, independently of profile IPC.
pub struct Desktop {
    #[cfg(all(unix, not(target_os = "macos")))]
    wayland: Option<wayland::Desktop>,
    #[cfg(windows)]
    _windows: std::os::windows::io::OwnedHandle,
}

impl Desktop {
    /// Reserve before writing settings or accepting commands. Unsupported
    /// backends still report their existing errors from `run`.
    pub fn reserve() -> Result<Self, Error> {
        Ok(Self {
            #[cfg(all(unix, not(target_os = "macos")))]
            wayland: if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                Some(wayland::Desktop::reserve()?)
            } else {
                None
            },
            #[cfg(windows)]
            _windows: windows::reserve()?,
        })
    }

    /// Runs the wallpaper until the host requests exit or an error stops it.
    pub fn run(&self, host: Box<dyn Host>) -> Result<(), Error> {
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            if let Some(desktop) = &self.wayland {
                desktop.run(host)
            } else {
                x11::run(host)
            }
        }
        #[cfg(windows)]
        {
            windows::run(host)
        }
        #[cfg(target_os = "macos")]
        {
            macos::run(host)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = host;
            Err(Error::NotSupported(NotSupported {
                what: "this operating system",
                when: "not planned",
            }))
        }
    }
}
