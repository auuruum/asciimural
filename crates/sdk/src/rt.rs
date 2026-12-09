//! The glue [`wallpaper!`](crate::wallpaper) expands to: it keeps the
//! wallpaper and its cells, and decodes the host's calls. The interface is
//! specified in `docs/script-abi.md`.

use std::sync::Once;

use crate::abi::decode;
use crate::{Canvas, Cell, Rgb, Size, Wallpaper};

/// The last panic message: a little-endian `u32` length, then UTF-8.
static mut PANIC: Vec<u8> = Vec::new();
static HOOK: Once = Once::new();

/// Where the last panic message is, or 0 if there was none.
pub fn panic_message() -> usize {
    let p = &raw const PANIC;
    // SAFETY: single-threaded; no other reference to PANIC is alive.
    let buf = unsafe { &*p };
    if buf.is_empty() {
        0
    } else {
        buf.as_ptr() as usize
    }
}

fn install_panic_hook() {
    HOOK.call_once(|| {
        std::panic::set_hook(Box::new(|info| {
            let mut text = info.to_string();
            text.truncate(text.floor_char_boundary(1000));
            let mut buf = Vec::with_capacity(4 + text.len());
            buf.extend_from_slice(&(text.len() as u32).to_le_bytes());
            buf.extend_from_slice(text.as_bytes());
            let p = &raw mut PANIC;
            // SAFETY: single-threaded; no other reference to PANIC is alive.
            unsafe { *p = buf };
        }));
    });
}

/// A wallpaper and the cells it draws into.
pub struct Runtime<W> {
    wallpaper: Option<W>,
    cells: Vec<Cell>,
    size: Size,
}

impl<W: Wallpaper> Runtime<W> {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Runtime {
            wallpaper: None,
            cells: Vec::new(),
            size: Size {
                cols: 0,
                rows: 0,
                aspect: 0.5,
            },
        }
    }

    fn wallpaper(&mut self) -> &mut W {
        self.wallpaper.get_or_insert_with(|| W::new(0))
    }

    pub fn init(&mut self, seed: u64) {
        install_panic_hook();
        self.wallpaper = Some(W::new(seed));
    }

    /// Resizes the cells and returns where they are.
    pub fn resize(&mut self, cols: u32, rows: u32, aspect: f32) -> usize {
        let size = Size {
            cols: cols as usize,
            rows: rows as usize,
            aspect,
        };
        self.size = size;
        self.cells.clear();
        self.cells.resize(
            size.cols * size.rows,
            Cell::new(' ', Rgb::BLACK, Rgb::BLACK),
        );
        self.wallpaper().resize(size);
        self.cells.as_mut_ptr() as usize
    }

    pub fn event(&mut self, kind: u32, a: f32, b: f32, code: u32) {
        if let Some(e) = decode(kind, a, b, code) {
            self.wallpaper().event(e);
        }
    }

    pub fn frame(&mut self, t: f64) {
        let size = self.size;
        let wallpaper = self.wallpaper.get_or_insert_with(|| W::new(0));
        wallpaper.draw(&mut Canvas::new(size, &mut self.cells), t);
    }

    /// The cells, for tests.
    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Canvas, Event, Rgb, Wallpaper};

    struct Dot {
        at: (usize, usize),
        events: Vec<Event>,
    }

    impl Wallpaper for Dot {
        fn new(_: u64) -> Self {
            Dot {
                at: (0, 0),
                events: Vec::new(),
            }
        }
        fn event(&mut self, e: Event) {
            if let Event::MouseMove { col, row } = e {
                self.at = (col as usize, row as usize);
            }
            self.events.push(e);
        }
        fn draw(&mut self, canvas: &mut Canvas, _: f64) {
            canvas.clear(Rgb::BLACK);
            canvas.set(self.at.0, self.at.1, '@', Rgb::WHITE, Rgb::BLACK);
        }
    }

    #[test]
    fn draws_where_the_mouse_is() {
        let mut rt = Runtime::<Dot>::new();
        rt.init(1);
        rt.resize(4, 3, 0.5);
        rt.event(crate::abi::kind::MOUSE_MOVE, 2.5, 1.2, 0);
        rt.frame(0.0);
        let at: Vec<usize> = rt
            .cells()
            .iter()
            .enumerate()
            .filter(|(_, c)| c.ch() == '@')
            .map(|(i, _)| i)
            .collect();
        assert_eq!(at, [4 + 2]);
    }

    #[test]
    fn cell_layout_is_twelve_bytes() {
        assert_eq!(std::mem::size_of::<Cell>(), 12);
        assert_eq!(std::mem::align_of::<Cell>(), 4);
    }
}
