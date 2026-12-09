//! The heart of asciimural: the character grid, the `.asc` wallpaper format,
//! fill/fit layout and the built-in effects (glow, ripple, lens).
//!
//! Everything here is pure and platform independent: no files, no windows,
//! no clocks. Callers pass in time and input.

pub mod asc;
mod color;
pub mod effects;
mod grid;
pub mod layout;

pub use asc::{Content, Kind, Meta, Wallpaper};
pub use color::Rgb;
pub use effects::{Effects, InputState};
pub use grid::{Cell, Grid};
pub use layout::{CellMetrics, Fit, Placement};
