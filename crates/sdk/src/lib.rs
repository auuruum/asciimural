//! Write live ASCII wallpapers for asciimural in Rust.
//!
//! A script wallpaper is a small Rust crate compiled to
//! `wasm32-unknown-unknown` and packed into an `.asc` file with
//! `asciimural build`. asciimural runs it in a sandbox: it can't read files,
//! use the network or see anything but what the host passes in (time, grid
//! size, input events and a random seed).
//!
//! ```no_run
//! use asciimural_sdk::{Canvas, Rgb, Size, Wallpaper, wallpaper};
//!
//! struct Hello;
//!
//! impl Wallpaper for Hello {
//!     fn new(_seed: u64) -> Self {
//!         Hello
//!     }
//!
//!     fn draw(&mut self, canvas: &mut Canvas, t: f64) {
//!         canvas.clear(Rgb::BLACK);
//!         let col = ((t * 8.0) as usize) % canvas.cols().max(1);
//!         let row = canvas.rows() / 2;
//!         canvas.text(col, row, "hello", Rgb::WHITE, Rgb::BLACK);
//!     }
//! }
//!
//! wallpaper!(Hello);
//! ```
//!
//! The host interface itself (what [`wallpaper!`] exports) is described in
//! `docs/script-abi.md`; script authors don't need it.

pub mod abi;
pub mod math;
mod rt;

pub use math::Rng;

/// The host interface version this SDK targets. `asciimural build` writes
/// it into the `.asc` header as `abi`.
pub const ABI: u32 = 1;

/// An sRGB color.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Rgb = Rgb::new(0, 0, 0);
    pub const WHITE: Rgb = Rgb::new(255, 255, 255);

    pub const fn new(r: u8, g: u8, b: u8) -> Rgb {
        Rgb { r, g, b }
    }

    /// `0xrrggbb` as a color.
    pub const fn hex(v: u32) -> Rgb {
        Rgb::new((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }

    /// Linear interpolation towards `other`; `t` is clamped to 0..=1.
    pub fn lerp(self, other: Rgb, t: f32) -> Rgb {
        let t = t.clamp(0.0, 1.0);
        let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t + 0.5) as u8;
        Rgb::new(
            mix(self.r, other.r),
            mix(self.g, other.g),
            mix(self.b, other.b),
        )
    }

    /// The color darkened towards black: `k` = 1 keeps it, 0 is black.
    pub fn scale(self, k: f32) -> Rgb {
        Rgb::BLACK.lerp(self, k)
    }
}

/// One character cell as the host reads it: 12 bytes, little-endian.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    /// A Unicode scalar value, one column wide. `' '` draws only `bg`.
    pub ch: u32,
    /// Foreground: red, green, blue, unused.
    pub fg: [u8; 4],
    /// Background: red, green, blue, unused.
    pub bg: [u8; 4],
}

impl Cell {
    pub const fn new(ch: char, fg: Rgb, bg: Rgb) -> Cell {
        Cell {
            ch: ch as u32,
            fg: [fg.r, fg.g, fg.b, 0],
            bg: [bg.r, bg.g, bg.b, 0],
        }
    }

    pub fn ch(&self) -> char {
        char::from_u32(self.ch).unwrap_or(' ')
    }

    pub fn fg(&self) -> Rgb {
        Rgb::new(self.fg[0], self.fg[1], self.fg[2])
    }

    pub fn bg(&self) -> Rgb {
        Rgb::new(self.bg[0], self.bg[1], self.bg[2])
    }
}

/// The grid size the script draws, and the shape of a cell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    pub cols: usize,
    pub rows: usize,
    /// Cell width divided by cell height (about 0.5 for most fonts). Multiply
    /// column distances by it to compare them with row distances.
    pub aspect: f32,
}

impl Default for Size {
    fn default() -> Size {
        Size {
            cols: 0,
            rows: 0,
            aspect: 0.5,
        }
    }
}

/// A mouse button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

/// A key on the keyboard, without shift applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// A key that types a character, in lowercase: `'a'`, `'1'`, `' '`.
    Char(char),
    Escape,
    Enter,
    Tab,
    Backspace,
    Delete,
    Insert,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    /// F1 to F12.
    F(u8),
    /// Any other key.
    Other,
}

/// Input from the host. Positions are in cells and fractional: column 2.5
/// is the middle of the third column.
///
/// Mouse events arrive only if the wallpaper's header asks for `mouse`.
/// Keyboard events arrive only if it asks for `keyboard`, the user allowed
/// it, and the bare desktop has focus; usually they never come.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    /// The cursor moved over the wallpaper.
    MouseMove {
        col: f32,
        row: f32,
    },
    /// The cursor left the wallpaper (another screen, or over a window).
    MouseLeave,
    MouseDown {
        button: Button,
        col: f32,
        row: f32,
    },
    MouseUp {
        button: Button,
        col: f32,
        row: f32,
    },
    /// Wheel or touchpad scrolling, in lines; positive `dy` is down.
    Scroll {
        dx: f32,
        dy: f32,
    },
    KeyDown(Key),
    KeyUp(Key),
    /// Text typed (with the keyboard layout and shift applied).
    Text(char),
    /// The desktop lost keyboard focus: every key counts as released.
    KeyboardLeave,
}

/// What [`Wallpaper::draw`] draws into: `cols × rows` cells, row by row.
pub struct Canvas<'a> {
    size: Size,
    cells: &'a mut [Cell],
}

impl<'a> Canvas<'a> {
    /// A canvas over `cells`, which must hold `size.cols * size.rows` cells.
    pub fn new(size: Size, cells: &'a mut [Cell]) -> Canvas<'a> {
        assert_eq!(cells.len(), size.cols * size.rows, "cells don't match size");
        Canvas { size, cells }
    }

    pub fn size(&self) -> Size {
        self.size
    }

    pub fn cols(&self) -> usize {
        self.size.cols
    }

    pub fn rows(&self) -> usize {
        self.size.rows
    }

    /// Cell width divided by cell height.
    pub fn aspect(&self) -> f32 {
        self.size.aspect
    }

    pub fn cells(&self) -> &[Cell] {
        self.cells
    }

    pub fn cells_mut(&mut self) -> &mut [Cell] {
        self.cells
    }

    /// Fills every cell with a space on `bg`.
    pub fn clear(&mut self, bg: Rgb) {
        self.cells.fill(Cell::new(' ', bg, bg));
    }

    /// The cell at (`col`, `row`), or `None` outside the canvas.
    pub fn get(&self, col: usize, row: usize) -> Option<&Cell> {
        (col < self.size.cols && row < self.size.rows)
            .then(|| &self.cells[row * self.size.cols + col])
    }

    /// Sets a cell; positions outside the canvas are ignored.
    pub fn set(&mut self, col: usize, row: usize, ch: char, fg: Rgb, bg: Rgb) {
        if col < self.size.cols && row < self.size.rows {
            self.cells[row * self.size.cols + col] = Cell::new(ch, fg, bg);
        }
    }

    /// Writes `text` from (`col`, `row`) to the right, clipped.
    pub fn text(&mut self, col: usize, row: usize, text: &str, fg: Rgb, bg: Rgb) {
        for (i, ch) in text.chars().enumerate() {
            self.set(col + i, row, ch, fg, bg);
        }
    }
}

/// A script wallpaper. Implement it and pass the type to [`wallpaper!`].
pub trait Wallpaper: Sized + 'static {
    /// Called once. `seed` is random on every start (fixed when rendering
    /// test images), so two screens showing the same wallpaper differ.
    fn new(seed: u64) -> Self;

    /// The grid size changed. Always called before the first
    /// [`draw`](Wallpaper::draw).
    fn resize(&mut self, size: Size) {
        let _ = size;
    }

    /// Input arrived. See [`Event`] for when it does.
    fn event(&mut self, event: Event) {
        let _ = event;
    }

    /// Draws the frame for `t` seconds after the start. The canvas still
    /// holds the previous frame (blank after a resize). `t` never goes
    /// backwards.
    fn draw(&mut self, canvas: &mut Canvas, t: f64);
}

/// Exports a [`Wallpaper`] type to asciimural. Use it once per crate.
#[macro_export]
macro_rules! wallpaper {
    ($ty:ty) => {
        const _: () = {
            static mut RUNTIME: $crate::__rt::Runtime<$ty> = $crate::__rt::Runtime::new();

            fn runtime() -> &'static mut $crate::__rt::Runtime<$ty> {
                let p = &raw mut RUNTIME;
                // SAFETY: scripts are single-threaded and the host never
                // calls in re-entrantly, so this is the only reference.
                unsafe { &mut *p }
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn am_init(seed: u64) {
                runtime().init(seed)
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn am_resize(cols: u32, rows: u32, aspect: f32) -> usize {
                runtime().resize(cols, rows, aspect)
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn am_event(kind: u32, a: f32, b: f32, code: u32) {
                runtime().event(kind, a, b, code)
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn am_frame(t: f64) {
                runtime().frame(t)
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn am_panic_message() -> usize {
                $crate::__rt::panic_message()
            }
        };
    };
}

#[doc(hidden)]
pub mod __rt {
    pub use crate::rt::{Runtime, panic_message};
}
