//! The heart of asciimural: the character grid, the `.asc` wallpaper format,
//! fill/fit layout and the built-in effects (glow, ripple, lens).
//!
//! Everything here is pure and platform independent: no files, no windows,
//! no clocks. Callers pass in text, time and input. That includes the
//! settings file, `config.toml`, and the built-in wallpapers.

pub mod asc;
pub mod builtin;
mod color;
pub mod config;
pub mod effects;
mod grid;
pub mod input;
pub mod layout;

pub use asc::{Content, Kind, Meta, Wallpaper};
pub use color::Rgb;
pub use config::Config;
pub use effects::{Effects, InputState};
pub use grid::{Cell, ChangedCells, Grid, changed_cells};
pub use layout::{CellMetrics, Fit, Placement};
