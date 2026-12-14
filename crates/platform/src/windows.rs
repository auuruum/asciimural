//! Windows desktop behind Explorer's icons.

mod layout;

#[cfg(windows)]
mod native;
#[cfg(windows)]
pub use native::run;
