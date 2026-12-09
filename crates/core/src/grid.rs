//! The character grid every wallpaper produces.

use crate::Rgb;

/// One character cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Cell {
    pub ch: char,
    pub fg: Rgb,
    pub bg: Rgb,
}

impl Cell {
    /// An empty cell: a space, so only `bg` is drawn.
    pub const fn blank(fg: Rgb, bg: Rgb) -> Cell {
        Cell { ch: ' ', fg, bg }
    }

    pub fn is_blank(&self) -> bool {
        self.ch == ' '
    }
}

/// A rectangle of cells, stored row by row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grid {
    cols: usize,
    rows: usize,
    cells: Vec<Cell>,
}

impl Grid {
    /// A `cols` × `rows` grid filled with `fill`.
    pub fn new(cols: usize, rows: usize, fill: Cell) -> Grid {
        Grid {
            cols,
            rows,
            cells: vec![fill; cols * rows],
        }
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }

    pub fn cells_mut(&mut self) -> &mut [Cell] {
        &mut self.cells
    }

    /// The cell at (`col`, `row`), or `None` outside the grid.
    pub fn get(&self, col: usize, row: usize) -> Option<&Cell> {
        if col < self.cols && row < self.rows {
            self.cells.get(row * self.cols + col)
        } else {
            None
        }
    }

    /// Mutable access to the cell at (`col`, `row`), or `None` outside the grid.
    pub fn get_mut(&mut self, col: usize, row: usize) -> Option<&mut Cell> {
        if col < self.cols && row < self.rows {
            self.cells.get_mut(row * self.cols + col)
        } else {
            None
        }
    }

    /// Sets a cell; positions outside the grid are ignored.
    pub fn set(&mut self, col: usize, row: usize, cell: Cell) {
        if let Some(c) = self.get_mut(col, row) {
            *c = cell;
        }
    }

    /// One row of cells.
    pub fn row(&self, row: usize) -> &[Cell] {
        &self.cells[row * self.cols..(row + 1) * self.cols]
    }

    /// Resizes to `cols` × `rows`, keeping the top-left content and filling
    /// new cells with `fill`.
    pub fn resize(&mut self, cols: usize, rows: usize, fill: Cell) {
        if cols == self.cols && rows == self.rows {
            return;
        }
        let mut out = Grid::new(cols, rows, fill);
        for r in 0..rows.min(self.rows) {
            let n = cols.min(self.cols);
            out.cells[r * cols..r * cols + n].copy_from_slice(&self.row(r)[..n]);
        }
        *self = out;
    }

    /// Writes `text` from (`col`, `row`) to the right, clipped to the grid.
    pub fn put_str(&mut self, col: usize, row: usize, text: &str, fg: Rgb, bg: Rgb) {
        for (i, ch) in text.chars().enumerate() {
            self.set(col + i, row, Cell { ch, fg, bg });
        }
    }

    /// The characters of each row as strings (for tests and debugging).
    pub fn to_lines(&self) -> Vec<String> {
        (0..self.rows)
            .map(|r| self.row(r).iter().map(|c| c.ch).collect())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const B: Cell = Cell::blank(Rgb::WHITE, Rgb::BLACK);

    #[test]
    fn set_get_and_clip() {
        let mut g = Grid::new(3, 2, B);
        g.put_str(1, 1, "abc", Rgb::WHITE, Rgb::BLACK);
        assert_eq!(g.to_lines(), ["   ", " ab"]);
        assert!(g.get(3, 0).is_none());
        assert!(g.get(0, 2).is_none());
    }

    #[test]
    fn resize_keeps_top_left() {
        let mut g = Grid::new(2, 2, B);
        g.put_str(0, 0, "ab", Rgb::WHITE, Rgb::BLACK);
        g.put_str(0, 1, "cd", Rgb::WHITE, Rgb::BLACK);
        g.resize(3, 1, B);
        assert_eq!(g.to_lines(), ["ab "]);
    }
}
