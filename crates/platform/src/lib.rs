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
use std::time::Instant;

pub use asciimural_core::config::{MouseMode, RendererMode};
use asciimural_core::{Grid, Placement, Rgb};
pub use asciimural_sdk::{Button, Key};

#[cfg(all(unix, not(target_os = "macos")))]
pub mod gnome;
#[cfg(all(unix, not(target_os = "macos")))]
mod hyprland;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod power;
#[cfg(all(unix, not(target_os = "macos")))]
pub mod wayland;
#[cfg(windows)]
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
    NotSupported(NotSupported),
    /// Something went wrong talking to the desktop.
    Failed(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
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
    /// Connector name such as `DP-1`, used to pick per-screen settings.
    pub name: String,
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
    pub grid: &'a Grid,
    pub placement: Placement,
    pub background: Rgb,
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
    /// How the backend should handle the mouse. Read after every call.
    fn mouse_mode(&self) -> MouseMode;
    fn renderer_mode(&self) -> RendererMode;
    /// A presentation path was selected, or cleared while it is being replaced.
    fn renderer_changed(&mut self, id: ScreenId, renderer: Option<ActiveRenderer>);
    /// Request a fresh frame, e.g. after changing the presentation path.
    fn redraw(&mut self, id: ScreenId);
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
    /// The frame is now shown; `presented` is false if its pixels were already
    /// on the surface and the backend skipped submitting a duplicate.
    fn shown(&mut self, id: ScreenId, now: Instant, presented: bool);
}

/// Runs the wallpaper with the backend for the current desktop until an
/// error stops it.
pub fn run(host: Box<dyn Host>) -> Result<(), Error> {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            wayland::run(host)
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
