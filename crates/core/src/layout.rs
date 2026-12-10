//! Where a grid lands on a screen.
//!
//! - Static and frames art keeps its own grid. The character size is chosen
//!   so the art either covers the screen (`Fill`, edges may be cropped) or is
//!   fully visible (`Fit`, the rest is background).
//! - Scripts get a grid that covers the screen at the user's character size.
//!
//! The art is always centered.

use std::fmt;
use std::ops::Range;
use std::str::FromStr;

use crate::Grid;

/// How art is scaled to the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Fit {
    /// Cover the whole screen; edges may be cropped.
    #[default]
    Fill,
    /// Show all of the art; the rest is background.
    Fit,
}

impl FromStr for Fit {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "fill" => Ok(Fit::Fill),
            "fit" => Ok(Fit::Fit),
            _ => Err(format!("`{s}` is not a layout; expected fill or fit")),
        }
    }
}

impl fmt::Display for Fit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Fit::Fill => "fill",
            Fit::Fit => "fit",
        })
    }
}

/// The size of one cell at a font size of 1 px, from the font's metrics.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellMetrics {
    /// Advance width of a character.
    pub width: f32,
    /// Line height (ascent minus descent).
    pub height: f32,
}

/// The result of layout: font size, cell size, grid size and offset, all in
/// pixels of the target surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub font_px: f32,
    pub cell_w: f32,
    pub cell_h: f32,
    pub cols: usize,
    pub rows: usize,
    /// Position of the grid's top-left corner. Negative when cropped.
    pub off_x: f32,
    pub off_y: f32,
}

impl Placement {
    /// Places `cols` × `rows` art on a `width` × `height` pixel surface.
    pub fn for_art(
        cols: usize,
        rows: usize,
        width: u32,
        height: u32,
        metrics: CellMetrics,
        fit: Fit,
    ) -> Placement {
        let (cols, rows) = (cols.max(1), rows.max(1));
        let sx = width as f32 / (cols as f32 * metrics.width);
        let sy = height as f32 / (rows as f32 * metrics.height);
        let font_px = match fit {
            Fit::Fill => sx.max(sy),
            Fit::Fit => sx.min(sy),
        };
        Placement::centered(font_px, cols, rows, width, height, metrics)
    }

    /// A grid that covers a `width` × `height` surface at `font_px`, for
    /// scripts.
    pub fn covering(font_px: f32, width: u32, height: u32, metrics: CellMetrics) -> Placement {
        let font_px = font_px.max(1.0);
        let cols = (width as f32 / (metrics.width * font_px)).ceil().max(1.0) as usize;
        let rows = (height as f32 / (metrics.height * font_px)).ceil().max(1.0) as usize;
        Placement::centered(font_px, cols, rows, width, height, metrics)
    }

    fn centered(
        font_px: f32,
        cols: usize,
        rows: usize,
        width: u32,
        height: u32,
        metrics: CellMetrics,
    ) -> Placement {
        let cell_w = metrics.width * font_px;
        let cell_h = metrics.height * font_px;
        Placement {
            font_px,
            cell_w,
            cell_h,
            cols,
            rows,
            off_x: (width as f32 - cols as f32 * cell_w) / 2.0,
            off_y: (height as f32 - rows as f32 * cell_h) / 2.0,
        }
    }

    /// Column and row ranges whose cells touch the target.
    pub fn visible_cells(
        &self,
        grid: &Grid,
        width: u32,
        height: u32,
    ) -> (Range<usize>, Range<usize>) {
        let visible = |off: f32, size: f32, limit: u32, count: usize| {
            let first = ((-off / size).floor().max(0.0) as usize).min(count);
            let last = (((limit as f32 - off) / size).ceil().max(0.0) as usize).min(count);
            first..last
        };
        (
            visible(self.off_x, self.cell_w, width, grid.cols()),
            visible(self.off_y, self.cell_h, height, grid.rows()),
        )
    }

    /// Converts a pixel position to fractional cell coordinates (column,
    /// row). The result may lie outside the grid.
    pub fn cell_at(&self, x: f32, y: f32) -> (f32, f32) {
        (
            (x - self.off_x) / self.cell_w,
            (y - self.off_y) / self.cell_h,
        )
    }

    /// Cell width divided by cell height; effects use it to draw round
    /// circles.
    pub fn cell_aspect(&self) -> f32 {
        self.cell_w / self.cell_h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: CellMetrics = CellMetrics {
        width: 0.6,
        height: 1.2,
    };

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn fit_shows_everything_centered() {
        // 100 × 20 art on 1920 × 1080: width limits (1920 / 60 = 32 px).
        let p = Placement::for_art(100, 20, 1920, 1080, M, Fit::Fit);
        assert!(close(p.font_px, 32.0));
        assert!(close(p.off_x, 0.0));
        assert!(close(p.off_y, (1080.0 - 20.0 * 38.4) / 2.0));
        // 100 × 50: height limits (1080 / 60 = 18 px).
        let p = Placement::for_art(100, 50, 1920, 1080, M, Fit::Fit);
        assert!(close(p.font_px, 18.0));
        assert!(close(p.off_y, 0.0));
        assert!(p.off_x > 0.0);
    }

    #[test]
    fn fill_covers_and_crops() {
        let p = Placement::for_art(100, 50, 1920, 1080, M, Fit::Fill);
        assert!(p.cols as f32 * p.cell_w >= 1920.0 - 1e-3);
        assert!(p.rows as f32 * p.cell_h >= 1080.0 - 1e-3);
        assert!(p.off_x <= 1e-3 && p.off_y <= 1e-3);
    }

    #[test]
    fn portrait_screen() {
        let p = Placement::for_art(80, 24, 1080, 1920, M, Fit::Fit);
        assert!(p.cols as f32 * p.cell_w <= 1080.0 + 1e-3);
        assert!(p.off_y > 0.0);
    }

    #[test]
    fn covering_grid_reaches_every_edge() {
        let p = Placement::covering(10.0, 1920, 1080, M);
        assert_eq!((p.cols, p.rows), (320, 90));
        let p = Placement::covering(10.0, 1925, 1085, M);
        assert_eq!((p.cols, p.rows), (321, 91));
        assert!(p.off_x <= 0.0 && p.off_y <= 0.0);
    }

    #[test]
    fn pixel_to_cell() {
        let p = Placement::covering(10.0, 1920, 1080, M);
        let (c, r) = p.cell_at(6.0 * 3.5, 12.0 * 2.5);
        assert!(close(c, 3.5) && close(r, 2.5));
    }
}
