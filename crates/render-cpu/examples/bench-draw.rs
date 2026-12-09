//! Measures how long the CPU renderer takes to draw one frame.
//!
//! ```sh
//! cargo run --release -p asciimural-render-cpu --example bench-draw
//! ```

use std::time::Instant;

use asciimural_core::{Cell, Fit, Grid, Placement, Rgb, Wallpaper};
use asciimural_render_cpu::{Canvas, Font, PixelFormat, Renderer};

fn time(label: &str, frames: usize, mut f: impl FnMut(usize)) {
    f(0); // warm the glyph cache
    let start = Instant::now();
    for i in 0..frames {
        f(i);
    }
    let ms = start.elapsed().as_secs_f64() * 1000.0 / frames as f64;
    println!("{label:<48} {ms:7.2} ms/frame");
}

fn main() {
    let mut r = Renderer::new(Font::bundled());
    let (w, h) = (3840, 2160);
    let mut canvas = Canvas::new(w, h, PixelFormat::Bgra);

    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/fire.asc");
    let fire = Wallpaper::parse(&std::fs::read_to_string(path).unwrap())
        .unwrap()
        .wallpaper;
    let frames = fire.frames();
    let p = Placement::for_art(72, 26, w, h, r.cell_metrics(), Fit::Fill);
    time("fire.asc, 4K, fill (large glyphs)", 60, |i| {
        r.draw(&frames[i % frames.len()], &p, Rgb::BLACK, &mut canvas)
    });

    // Worst case for scripts: every cell of a 10 px grid holds a character.
    let p = Placement::covering(10.0, w, h, r.cell_metrics());
    let ramp: Vec<char> = " .:-=+*#%@".chars().collect();
    let mut g = Grid::new(p.cols, p.rows, Cell::blank(Rgb::WHITE, Rgb::BLACK));
    for (i, c) in g.cells_mut().iter_mut().enumerate() {
        c.ch = ramp[1 + i * 7 % 9];
        c.fg = Rgb::new((i * 13) as u8, 160, 200);
    }
    let label = format!("full {}×{} grid, 4K, 10 px", p.cols, p.rows);
    time(&label, 60, |_| r.draw(&g, &p, Rgb::BLACK, &mut canvas));
}
