//! Grid to pixels, in full or only where something changed.
//!
//! A full draw clears the target to the background, then visits every
//! visible cell in row-major order: the cell's own background (if it is not
//! the default) replaces its rectangle, then its glyph blends in, including
//! any part that overhangs neighbouring cells.
//!
//! [`Renderer::draw_update`] gives the same pixels while touching only what
//! differs from what the target already shows. Changed cells grow by how far
//! their old and new glyphs overhang; each dirty run is cleared and repainted
//! by replaying, in the same order and clipped to the run, every cell whose
//! glyph could reach it.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

use asciimural_core::{CellMetrics, Grid, Placement, Rgb};

use crate::{Font, Target};

/// A rasterized glyph: coverage bitmap, placement, and how far it reaches
/// past its cell.
struct Glyph {
    metrics: fontdue::Metrics,
    coverage: Vec<u8>,
    /// Per bitmap row: the columns from the first to the last inked pixel.
    ink: Vec<(u16, u16)>,
    reach: Reach,
}

/// Per row of a `width`-wide bitmap, the span of nonzero coverage.
fn ink_spans(coverage: &[u8], width: usize) -> Vec<(u16, u16)> {
    if width == 0 {
        return Vec::new();
    }
    coverage
        .chunks_exact(width)
        .map(|row| match row.iter().position(|&a| a != 0) {
            Some(first) => {
                let last = row.iter().rposition(|&a| a != 0).unwrap_or(first);
                (first as u16, last as u16 + 1)
            }
            None => (0, 0),
        })
        .collect()
}

/// Whole cells a glyph may cover beyond its own, per side.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Reach {
    left: usize,
    right: usize,
    up: usize,
    down: usize,
}

impl Reach {
    fn max(self, o: Reach) -> Reach {
        Reach {
            left: self.left.max(o.left),
            right: self.right.max(o.right),
            up: self.up.max(o.up),
            down: self.down.max(o.down),
        }
    }

    fn is_zero(self) -> bool {
        self == Reach::default()
    }
}

/// Glyphs at one font size.
struct SizeCache {
    px_bits: u32,
    /// Changes whenever glyphs are dropped, so a [`Shown`] from before can't
    /// be trusted to describe overhangs.
    generation: u64,
    ascii: Vec<Option<Glyph>>,
    other: HashMap<char, Glyph>,
    len: usize,
    /// Largest reach of any glyph cached so far.
    reach: Reach,
    /// Smallest cell size in whole pixels; 0 when cells are under a pixel.
    cell_px: (i32, i32),
    /// Smallest ascent and descent in whole pixels.
    ascent_px: i32,
    descent_px: i32,
}

fn next_generation() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl SizeCache {
    /// The most glyphs kept at one size before the cache starts over.
    const LIMIT: usize = 4096;

    fn new(font: &Font, px: f32) -> SizeCache {
        let m = font.cell_metrics();
        let (cw, ch) = (m.width * px, m.height * px);
        let ascent = font.ascent(px);
        SizeCache {
            px_bits: px.to_bits(),
            generation: next_generation(),
            ascii: (0..128).map(|_| None).collect(),
            other: HashMap::new(),
            len: 0,
            reach: Reach::default(),
            cell_px: (cw.floor() as i32, ch.floor() as i32),
            ascent_px: ascent.floor() as i32,
            descent_px: (ch - ascent).floor() as i32,
        }
    }

    fn get(&self, ch: char) -> Option<&Glyph> {
        match self.ascii.get(ch as usize) {
            Some(slot) => slot.as_ref(),
            None => self.other.get(&ch),
        }
    }

    fn glyph(&mut self, font: &Font, ch: char) -> &Glyph {
        if self.get(ch).is_none() {
            if self.len >= Self::LIMIT {
                self.ascii.iter_mut().for_each(|g| *g = None);
                self.other.clear();
                self.len = 0;
                self.reach = Reach::default();
                self.generation = next_generation();
            }
            let px = f32::from_bits(self.px_bits);
            let (metrics, coverage) = font.rasterize(ch, px);
            let reach = self.reach_of(&metrics);
            self.reach = self.reach.max(reach);
            self.len += 1;
            let g = Glyph {
                ink: ink_spans(&coverage, metrics.width),
                metrics,
                coverage,
                reach,
            };
            match self.ascii.get_mut(ch as usize) {
                Some(slot) => *slot = Some(g),
                None => {
                    self.other.insert(ch, g);
                }
            }
        }
        self.get(ch).expect("just cached")
    }

    /// How many cells `m` may cover past its own on each side. Rounded cell
    /// edges make a cell at least `cell_px` wide and tall, with at least
    /// `ascent_px` above the baseline and `descent_px` below it.
    fn reach_of(&self, m: &fontdue::Metrics) -> Reach {
        if m.width == 0 || m.height == 0 {
            return Reach::default();
        }
        let (cw, ch) = self.cell_px;
        if cw < 1 || ch < 1 {
            // Cells under a pixel: anything goes.
            return Reach {
                left: usize::MAX / 4,
                right: usize::MAX / 4,
                up: usize::MAX / 4,
                down: usize::MAX / 4,
            };
        }
        let cells = |px: i32, size: i32| (px.max(0) as usize).div_ceil(size as usize);
        let (w, h) = (m.width as i32, m.height as i32);
        Reach {
            left: cells(-m.xmin, cw),
            right: cells(m.xmin + w - cw, cw),
            up: cells(m.ymin + h - self.ascent_px, ch),
            down: cells(-m.ymin - self.descent_px, ch),
        }
    }
}

/// What a target shows, so the next draw can repaint only what changed.
#[derive(Clone, Debug)]
pub struct Shown {
    grid: Grid,
    placement: Placement,
    background: Rgb,
    size: (u32, u32),
    generation: u64,
}

impl Shown {
    /// The picture: its cells, their placement and the background.
    pub fn picture(&self) -> (&Grid, &Placement, Rgb) {
        (&self.grid, &self.placement, self.background)
    }
}

/// What changed in a target, in pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Damage {
    /// Nothing; no need to show the frame again.
    None,
    /// Everything.
    Full,
    /// These rectangles: x, y, width, height.
    Rects(Vec<[u32; 4]>),
}

/// Draws grids into canvases. Keeps rasterized glyphs, so reuse one
/// renderer across frames and screens.
pub struct Renderer {
    font: Font,
    /// Most recently used first.
    sizes: Vec<SizeCache>,
    /// Scratch: dirty cells of the visible area, row-major.
    dirty: Vec<bool>,
    /// Scratch: dirty runs (row, first column, end column).
    runs: Vec<(usize, usize, usize)>,
}

/// The visible part of a grid on a target and how to find cell edges.
struct Layout {
    cols: Range<usize>,
    rows: Range<usize>,
    p: Placement,
    ascent: f32,
}

impl Layout {
    fn edge_x(&self, c: usize) -> i32 {
        (self.p.off_x + c as f32 * self.p.cell_w).round() as i32
    }

    fn edge_y(&self, r: usize) -> i32 {
        (self.p.off_y + r as f32 * self.p.cell_h).round() as i32
    }

    fn baseline(&self, r: usize) -> i32 {
        (self.p.off_y + r as f32 * self.p.cell_h + self.ascent).round() as i32
    }
}

/// A clip rectangle in pixels: x0..x1 × y0..y1.
#[derive(Clone, Copy)]
struct Clip {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
}

impl Renderer {
    /// Font sizes kept at once (screens may differ).
    const SIZES: usize = 4;

    pub fn new(font: Font) -> Renderer {
        Renderer {
            font,
            sizes: Vec::new(),
            dirty: Vec::new(),
            runs: Vec::new(),
        }
    }

    pub fn cell_metrics(&self) -> CellMetrics {
        self.font.cell_metrics()
    }

    /// The glyph cache for `px`, moved to the front.
    fn size(&mut self, px: f32) -> &mut SizeCache {
        let bits = px.to_bits();
        match self.sizes.iter().position(|s| s.px_bits == bits) {
            Some(0) => {}
            Some(i) => {
                let s = self.sizes.remove(i);
                self.sizes.insert(0, s);
            }
            None => {
                self.sizes.truncate(Self::SIZES - 1);
                self.sizes.insert(0, SizeCache::new(&self.font, px));
            }
        }
        &mut self.sizes[0]
    }

    fn layout(&self, grid: &Grid, p: &Placement, w: u32, h: u32) -> Layout {
        let (cols, rows) = p.visible_cells(grid, w, h);
        Layout {
            cols,
            rows,
            p: *p,
            ascent: self.font.ascent(p.font_px),
        }
    }

    /// Draws `grid` at `placement` into `canvas`. Pixels outside the grid
    /// get `background`.
    pub fn draw(
        &mut self,
        grid: &Grid,
        placement: &Placement,
        background: Rgb,
        canvas: &mut crate::Canvas,
    ) {
        self.draw_into(grid, placement, background, &mut canvas.target());
    }

    /// Like [`Renderer::draw`], into pixels owned by someone else.
    pub fn draw_into(
        &mut self,
        grid: &Grid,
        placement: &Placement,
        background: Rgb,
        canvas: &mut Target<'_>,
    ) {
        let l = self.layout(grid, placement, canvas.width, canvas.height);
        canvas.fill(background);
        let all = Clip {
            x0: 0,
            y0: 0,
            x1: canvas.width as i32,
            y1: canvas.height as i32,
        };
        let (cols, rows) = (l.cols.clone(), l.rows.clone());
        self.replay(grid, &l, background, canvas, all, cols, rows);
    }

    /// Draws `grid` into a target that currently shows `shown` (`None` if
    /// unknown), repainting only what differs, and records the new content
    /// in `shown`. Returns the area that changed.
    pub fn draw_update(
        &mut self,
        grid: &Grid,
        placement: &Placement,
        background: Rgb,
        canvas: &mut Target<'_>,
        shown: &mut Option<Shown>,
    ) -> Damage {
        let size = (canvas.width, canvas.height);
        let generation_before = self.size(placement.font_px).generation;
        let damage = self.changes(shown.as_ref(), grid, placement, background, size);
        match &damage {
            Damage::None => {}
            Damage::Full => self.draw_into(grid, placement, background, canvas),
            Damage::Rects(_) => {
                let l = self.layout(grid, placement, size.0, size.1);
                let runs = std::mem::take(&mut self.runs);
                for &(r, c0, c1) in &runs {
                    let clip = Clip {
                        x0: l.edge_x(c0).max(0),
                        y0: l.edge_y(r).max(0),
                        x1: l.edge_x(c1).min(size.0 as i32),
                        y1: l.edge_y(r + 1).min(size.1 as i32),
                    };
                    if clip.x0 >= clip.x1 || clip.y0 >= clip.y1 {
                        continue;
                    }
                    canvas.fill_rect(clip.x0, clip.y0, clip.x1, clip.y1, background);
                    // Every cell whose glyph could reach this run.
                    let reach = self.sizes[0].reach;
                    let cols = c0.saturating_sub(reach.right).max(l.cols.start)
                        ..(c1 + reach.left).min(l.cols.end);
                    let rows = r.saturating_sub(reach.down).max(l.rows.start)
                        ..(r + 1 + reach.up).min(l.rows.end);
                    self.replay(grid, &l, background, canvas, clip, cols, rows);
                }
                self.runs = runs;
            }
        }
        let generation = self.size(placement.font_px).generation;
        if generation != generation_before {
            // The cache restarted mid-draw: overhangs of glyphs drawn
            // before that are forgotten, so don't trust this content.
            *shown = None;
            return damage;
        }
        match shown {
            Some(s) if s.grid.cols() == grid.cols() && s.grid.rows() == grid.rows() => {
                s.grid.cells_mut().copy_from_slice(grid.cells());
                s.placement = *placement;
                s.background = background;
                s.size = size;
                s.generation = generation;
            }
            _ => {
                *shown = Some(Shown {
                    grid: grid.clone(),
                    placement: *placement,
                    background,
                    size,
                    generation,
                })
            }
        }
        damage
    }

    /// What drawing `grid` would change in a target showing `from`. Fills
    /// `self.runs` with the dirty runs when the answer is [`Damage::Rects`].
    pub fn changes(
        &mut self,
        from: Option<&Shown>,
        grid: &Grid,
        placement: &Placement,
        background: Rgb,
        (w, h): (u32, u32),
    ) -> Damage {
        let font = self.font.clone();
        let l = self.layout(grid, placement, w, h);
        self.size(placement.font_px);
        let (cache, dirty, runs) = (&mut self.sizes[0], &mut self.dirty, &mut self.runs);
        let Some(from) = from.filter(|s| {
            s.placement == *placement
                && s.background == background
                && s.size == (w, h)
                && s.generation == cache.generation
                && s.grid.cols() == grid.cols()
                && s.grid.rows() == grid.rows()
        }) else {
            return Damage::Full;
        };
        let (vc, vr) = (l.cols.len(), l.rows.len());
        if vc == 0 || vr == 0 {
            return Damage::None;
        }
        dirty.clear();
        dirty.resize(vc * vr, false);
        let mut any = false;
        let cols = grid.cols();
        for r in l.rows.clone() {
            let row = r * cols;
            let new = &grid.cells()[row + l.cols.start..row + l.cols.end];
            let old = &from.grid.cells()[row + l.cols.start..row + l.cols.end];
            for i in asciimural_core::changed_cells(new, old) {
                let (n, o) = (&new[i], &old[i]);
                any = true;
                let c = l.cols.start + i;
                // Blank cells draw no glyph, whatever their character.
                let mut reach_of = |cell: &asciimural_core::Cell| {
                    if cell.is_blank() {
                        Reach::default()
                    } else {
                        cache.glyph(&font, cell.ch).reach
                    }
                };
                let reach = reach_of(o).max(reach_of(n));
                if reach.is_zero() {
                    dirty[(r - l.rows.start) * vc + i] = true;
                    continue;
                }
                // Overhang past the visible grid could touch margins that
                // no cell repaints: start over.
                if c < l.cols.start + reach.left
                    || c + reach.right >= l.cols.end
                    || r < l.rows.start + reach.up
                    || r + reach.down >= l.rows.end
                {
                    return Damage::Full;
                }
                for rr in r - reach.up..=r + reach.down {
                    let base = (rr - l.rows.start) * vc;
                    for cc in c - reach.left..=c + reach.right {
                        dirty[base + cc - l.cols.start] = true;
                    }
                }
            }
        }
        // Caching a glyph may have restarted the cache, losing what the
        // old glyphs reach.
        if cache.generation != from.generation {
            return Damage::Full;
        }
        if !any {
            return Damage::None;
        }
        runs.clear();
        for (ri, row) in dirty.chunks_exact(vc).enumerate() {
            let mut c = 0;
            while c < vc {
                if !row[c] {
                    c += 1;
                    continue;
                }
                let start = c;
                while c < vc && row[c] {
                    c += 1;
                }
                runs.push((l.rows.start + ri, l.cols.start + start, l.cols.start + c));
            }
        }
        let rects = self
            .runs
            .iter()
            .filter_map(|&(r, c0, c1)| {
                let x0 = l.edge_x(c0).clamp(0, w as i32);
                let x1 = l.edge_x(c1).clamp(0, w as i32);
                let y0 = l.edge_y(r).clamp(0, h as i32);
                let y1 = l.edge_y(r + 1).clamp(0, h as i32);
                (x0 < x1 && y0 < y1)
                    .then(|| [x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32])
            })
            .collect();
        Damage::Rects(merge_rects(rects))
    }

    /// Paints cells `cols` × `rows` in drawing order, clipped to `clip`,
    /// which must already hold the background.
    #[allow(clippy::too_many_arguments)]
    fn replay(
        &mut self,
        grid: &Grid,
        l: &Layout,
        background: Rgb,
        canvas: &mut Target<'_>,
        clip: Clip,
        cols: Range<usize>,
        rows: Range<usize>,
    ) {
        let font = self.font.clone();
        let cache = self.size(l.p.font_px);
        let gcols = grid.cols();
        for r in rows {
            let (top, bottom) = (l.edge_y(r), l.edge_y(r + 1));
            let baseline = l.baseline(r);
            let row = &grid.cells()[r * gcols..(r + 1) * gcols];
            for c in cols.clone() {
                let cell = row[c];
                let (left, right) = (l.edge_x(c), l.edge_x(c + 1));
                if cell.bg != background {
                    canvas.fill_rect(
                        left.max(clip.x0),
                        top.max(clip.y0),
                        right.min(clip.x1),
                        bottom.min(clip.y1),
                        cell.bg,
                    );
                }
                if cell.is_blank() {
                    continue;
                }
                let g = cache.glyph(&font, cell.ch);
                let gx = left + g.metrics.xmin;
                let gy = baseline - g.metrics.ymin - g.metrics.height as i32;
                blend(canvas, g, gx, gy, cell.fg, clip);
            }
        }
    }
}

/// Joins rectangles of consecutive rows that span the same columns, and
/// gives up on precision past a few hundred.
fn merge_rects(rects: Vec<[u32; 4]>) -> Vec<[u32; 4]> {
    let mut out: Vec<[u32; 4]> = Vec::with_capacity(rects.len());
    for r in rects {
        // Rows come in order; look back over the previous row's runs.
        let joined = out
            .iter_mut()
            .rev()
            .take(8)
            .find(|o| o[0] == r[0] && o[2] == r[2] && o[1] + o[3] == r[1]);
        match joined {
            Some(o) => o[3] += r[3],
            None => out.push(r),
        }
    }
    const MOST: usize = 256;
    if out.len() > MOST {
        let x0 = out.iter().map(|r| r[0]).min().unwrap_or(0);
        let y0 = out.iter().map(|r| r[1]).min().unwrap_or(0);
        let x1 = out.iter().map(|r| r[0] + r[2]).max().unwrap_or(0);
        let y1 = out.iter().map(|r| r[1] + r[3]).max().unwrap_or(0);
        out = vec![[x0, y0, x1 - x0, y1 - y0]];
    }
    out
}

/// Blends `fg` into the canvas through the glyph's coverage, inside `clip`.
fn blend(canvas: &mut Target<'_>, g: &Glyph, gx: i32, gy: i32, fg: Rgb, clip: Clip) {
    let (gw, gh) = (g.metrics.width as i32, g.metrics.height as i32);
    let x0 = (clip.x0 - gx).max(0);
    let x1 = (clip.x1 - gx).min(gw);
    let y0 = (clip.y0 - gy).max(0);
    let y1 = (clip.y1 - gy).min(gh);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    // Opaque targets: alpha blends 255 into 255 and stays 255.
    let [s0, s1, s2, _] = canvas.bytes(fg);
    let src = [u16::from(s0), u16::from(s1), u16::from(s2), 255];
    let stride = canvas.width as usize * 4;
    // Measured: branching pays off once glyphs are this wide.
    let solid = gw >= 12;
    for by in y0..y1 {
        let (first, end) = g.ink[by as usize];
        let (x0, x1) = (x0.max(i32::from(first)), x1.min(i32::from(end)));
        if x0 >= x1 {
            continue;
        }
        let y = (gy + by) as usize;
        let cov = &g.coverage[(by * gw + x0) as usize..(by * gw + x1) as usize];
        let start = y * stride + (gx + x0) as usize * 4;
        let row = &mut canvas.pixels[start..start + cov.len() * 4];
        let pixels = row.as_chunks_mut::<4>().0.iter_mut().zip(cov);
        if solid {
            // Big glyphs: long runs of empty and full coverage.
            for (px, &a) in pixels {
                match a {
                    0 => {}
                    255 => *px = [src[0] as u8, src[1] as u8, src[2] as u8, 255],
                    a => {
                        let a = u16::from(a);
                        for k in 0..4 {
                            px[k] = div255(src[k] * a + u16::from(px[k]) * (255 - a) + 127);
                        }
                    }
                }
            }
        } else {
            // Small glyphs: mostly edges. No branches, so it vectorizes.
            // Exact for every coverage, including 0 and 255.
            for (px, &a) in pixels {
                let a = u16::from(a);
                for k in 0..4 {
                    px[k] = div255(src[k] * a + u16::from(px[k]) * (255 - a) + 127);
                }
            }
        }
    }
}

/// `v / 255` for any `v` a blend can produce (at most 255 × 255 + 127).
#[inline(always)]
fn div255(v: u16) -> u8 {
    let v = u32::from(v);
    ((v + 1 + (v >> 8)) >> 8) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Canvas, PixelFormat};
    use asciimural_core::{Cell, Fit};

    struct Rng(u32);

    impl Rng {
        fn next(&mut self) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            self.0
        }

        fn below(&mut self, n: usize) -> usize {
            self.next() as usize % n
        }
    }

    const CHARS: &[char] = &[
        ' ', ' ', ' ', '.', ':', '#', '@', 'W', 'j', '_', 'Á', 'ǅ', '│', '─', '┼', '█', '▀', '╬',
        '⣿', '⠁', '⢕',
    ];

    fn mutate(rng: &mut Rng, g: &mut Grid, changes: usize) {
        let n = g.cells().len();
        let palette = [
            Rgb::BLACK,
            Rgb::WHITE,
            Rgb::new(200, 30, 90),
            Rgb::new(9, 9, 9),
        ];
        for _ in 0..changes {
            let i = rng.below(n);
            let c = &mut g.cells_mut()[i];
            c.ch = CHARS[rng.below(CHARS.len())];
            c.fg = palette[rng.below(4)];
            c.bg = palette[rng.below(4)];
        }
    }

    /// Covered by one of `rects`?
    fn covered(rects: &[[u32; 4]], x: u32, y: u32) -> bool {
        rects
            .iter()
            .any(|r| x >= r[0] && x < r[0] + r[2] && y >= r[1] && y < r[1] + r[3])
    }

    #[test]
    fn updates_match_full_draws() {
        let mut rng = Rng(0x9e37_79b9);
        let font = Font::bundled();
        let m = font.cell_metrics();
        for case in 0..60 {
            let (w, h) = (40 + rng.below(260) as u32, 30 + rng.below(200) as u32);
            let (cols, rows) = (1 + rng.below(40), 1 + rng.below(20));
            let p = match rng.below(3) {
                0 => Placement::for_art(cols, rows, w, h, m, Fit::Fit),
                1 => Placement::for_art(cols, rows, w, h, m, Fit::Fill),
                _ => Placement::covering(4.0 + rng.below(40) as f32 * 0.7, w, h, m),
            };
            let (cols, rows) = (p.cols, p.rows);
            let bg = Rgb::new(9, 9, 9);
            let mut grid = Grid::new(cols, rows, Cell::blank(Rgb::WHITE, bg));
            mutate(&mut rng, &mut grid, cols * rows);

            let mut fast = Renderer::new(font.clone());
            let mut slow = Renderer::new(font.clone());
            // Two buffers in turn, as a compositor would release them.
            let mut bufs = [
                Canvas::new(w, h, PixelFormat::Bgra),
                Canvas::new(w, h, PixelFormat::Bgra),
            ];
            let mut shown: [Option<Shown>; 2] = [None, None];
            let mut last: Option<usize> = None;
            for frame in 0..12 {
                let edits = match rng.below(4) {
                    0 => 0,
                    1 => 1,
                    2 => 1 + rng.below(6),
                    _ => rng.below(cols * rows),
                };
                mutate(&mut rng, &mut grid, edits);
                let b = frame % 2;
                // Damage against the frame on screen, as the compositor needs.
                let damage =
                    fast.changes(last.and_then(|i| shown[i].as_ref()), &grid, &p, bg, (w, h));
                let before = last.map(|i| bufs[i].clone());
                fast.draw_update(&grid, &p, bg, &mut bufs[b].target(), &mut shown[b]);
                last = Some(b);

                let mut expected = Canvas::new(w, h, PixelFormat::Bgra);
                slow.draw(&grid, &p, bg, &mut expected);
                assert!(
                    bufs[b] == expected,
                    "case {case} frame {frame}: update differs from a full draw ({w}×{h}, {p:?})"
                );
                if let Some(before) = before {
                    for y in 0..h {
                        for x in 0..w {
                            if before.get(x, y) == expected.get(x, y) {
                                continue;
                            }
                            match &damage {
                                Damage::Full => {}
                                Damage::None => panic!(
                                    "case {case} frame {frame}: no damage but ({x}, {y}) changed"
                                ),
                                Damage::Rects(r) => assert!(
                                    covered(r, x, y),
                                    "case {case} frame {frame}: ({x}, {y}) changed outside the damage"
                                ),
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn div255_is_exact() {
        for v in 0..=(255u32 * 255 + 127) {
            assert_eq!(u32::from(div255(v as u16)), v / 255, "{v}");
        }
    }

    #[test]
    fn unchanged_grid_needs_nothing() {
        let font = Font::bundled();
        let p = Placement::covering(12.0, 200, 100, font.cell_metrics());
        let mut grid = Grid::new(p.cols, p.rows, Cell::blank(Rgb::WHITE, Rgb::BLACK));
        grid.put_str(1, 1, "hello", Rgb::WHITE, Rgb::BLACK);
        let mut r = Renderer::new(font);
        let mut c = Canvas::new(200, 100, PixelFormat::Bgra);
        let mut shown = None;
        assert_eq!(
            r.draw_update(&grid, &p, Rgb::BLACK, &mut c.target(), &mut shown),
            Damage::Full
        );
        assert_eq!(
            r.draw_update(&grid, &p, Rgb::BLACK, &mut c.target(), &mut shown),
            Damage::None
        );
        grid.put_str(2, 2, "x", Rgb::WHITE, Rgb::BLACK);
        assert!(matches!(
            r.draw_update(&grid, &p, Rgb::BLACK, &mut c.target(), &mut shown),
            Damage::Rects(_)
        ));
    }
}
