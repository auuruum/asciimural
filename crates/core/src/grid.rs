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

    /// Nonzero if the cells differ. Branch-free, so a run of comparisons
    /// vectorizes.
    #[inline]
    fn difference(&self, other: &Cell) -> u64 {
        let pack = |c: &Cell| {
            u64::from(u32::from(c.ch))
                | u64::from(c.fg.r) << 32
                | u64::from(c.fg.g) << 40
                | u64::from(c.fg.b) << 48
                | u64::from(c.bg.r) << 56
        };
        let rest = |c: &Cell| u16::from(c.bg.g) | u16::from(c.bg.b) << 8;
        (pack(self) ^ pack(other)) | u64::from(rest(self) ^ rest(other))
    }
}

/// The indexes where `new` and `old` differ, in order, up to the shorter
/// length. Much faster than comparing cell by cell when few cells change.
pub fn changed_cells<'a>(new: &'a [Cell], old: &'a [Cell]) -> ChangedCells<'a> {
    let n = new.len().min(old.len());
    ChangedCells {
        new: &new[..n],
        old: &old[..n],
        next: 0,
        base: 0,
        mask: 0,
    }
}

/// See [`changed_cells`].
pub struct ChangedCells<'a> {
    new: &'a [Cell],
    old: &'a [Cell],
    /// The first cell not yet compared.
    next: usize,
    /// The first cell `mask` covers.
    base: usize,
    /// Bit `i` set: cell `base + i` differs.
    mask: u64,
}

impl Iterator for ChangedCells<'_> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        const LANES: usize = 64;
        while self.mask == 0 {
            let start = self.next;
            if start == self.new.len() {
                return None;
            }
            let end = self.new.len().min(start + LANES);
            self.next = end;
            self.base = start;
            let (new, old) = (&self.new[start..end], &self.old[start..end]);
            // Test the whole lane first: most lanes don't change.
            if new
                .iter()
                .zip(old)
                .fold(0, |acc, (a, b)| acc | a.difference(b))
                != 0
            {
                self.mask = new
                    .iter()
                    .zip(old)
                    .enumerate()
                    .fold(0, |m, (i, (a, b))| m | u64::from(a.difference(b) != 0) << i);
            }
        }
        let i = self.mask.trailing_zeros() as usize;
        self.mask &= self.mask - 1;
        Some(self.base + i)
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

    #[test]
    fn changed_cells_match_plain_comparison() {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for len in [0, 1, 63, 64, 65, 200] {
            let old: Vec<Cell> = (0..len).map(|_| B).collect();
            for changes in [0, 1, 5, len] {
                let mut new = old.clone();
                for _ in 0..changes {
                    let i = next() as usize % len.max(1);
                    if len == 0 {
                        break;
                    }
                    // Change one field at a time, each byte position.
                    let c = &mut new[i];
                    match next() % 7 {
                        0 => c.ch = 'x',
                        1 => c.fg.r ^= 1,
                        2 => c.fg.g ^= 0x80,
                        3 => c.fg.b ^= 1,
                        4 => c.bg.r ^= 1,
                        5 => c.bg.g ^= 0x80,
                        _ => c.bg.b ^= 1,
                    }
                }
                let plain: Vec<usize> = (0..len).filter(|&i| new[i] != old[i]).collect();
                assert_eq!(changed_cells(&new, &old).collect::<Vec<_>>(), plain);
            }
        }
        assert_eq!(changed_cells(&[B, B], &[B]).count(), 0);
    }
}
