//! CPU renderer: turns a grid of cells into pixels with fontdue.
//!
//! Used for the wallpaper when no GPU is available, for
//! `asciimural render`, and as the reference for the golden-image tests.

use std::io::Write;
use std::sync::{Arc, OnceLock};

use asciimural_core::effects::{self, InputState, Pointer, Ripple};
use asciimural_core::{CellMetrics, Effects, Fit, Grid, Placement, Rgb, Wallpaper};

mod dots;
mod draw;

pub use draw::{Damage, Renderer, Shown};

/// JetBrains Mono NL Regular, bundled so output never depends on system
/// fonts.
pub const BUNDLED_FONT: &[u8] = include_bytes!("../../../assets/fonts/JetBrainsMonoNL-Regular.ttf");

/// A monospace font and its cell metrics.
#[derive(Clone)]
pub struct Font {
    font: Arc<fontdue::Font>,
    metrics: CellMetrics,
    /// Ascent at a font size of 1 px.
    ascent: f32,
}

impl Font {
    /// The bundled JetBrains Mono.
    pub fn bundled() -> Font {
        static FONT: OnceLock<Font> = OnceLock::new();
        FONT.get_or_init(|| Font::from_bytes(BUNDLED_FONT).expect("the bundled font loads"))
            .clone()
    }

    /// Loads a TrueType or OpenType font.
    pub fn from_bytes(bytes: &[u8]) -> Result<Font, String> {
        let font = fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default())
            .map_err(|e| format!("can't load the font: {e}"))?;
        let line = font
            .horizontal_line_metrics(1.0)
            .ok_or("the font has no horizontal line metrics")?;
        let width = font.metrics('M', 1.0).advance_width;
        Ok(Font {
            metrics: CellMetrics {
                width,
                height: line.ascent - line.descent,
            },
            ascent: line.ascent,
            font: Arc::new(font),
        })
    }

    /// Cell size at a font size of 1 px.
    pub fn cell_metrics(&self) -> CellMetrics {
        self.metrics
    }

    /// Ascent in pixels at the given font size.
    pub fn ascent(&self, px: f32) -> f32 {
        self.ascent * px
    }

    /// Coverage and placement at the given font size.
    pub fn rasterize(&self, ch: char, px: f32) -> (fontdue::Metrics, Vec<u8>) {
        match dots::mask(ch) {
            Some(mask) => dots::rasterize(mask, self.metrics, self.ascent, px),
            None => self.font.rasterize(ch, px),
        }
    }
}

/// Byte order of a canvas pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    /// R, G, B, A bytes (PNG, most GPU textures).
    Rgba,
    /// B, G, R, A bytes (Wayland `ARGB8888`/`XRGB8888`, Windows DIBs).
    Bgra,
}

/// An opaque image, 4 bytes per pixel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Canvas {
    width: u32,
    height: u32,
    format: PixelFormat,
    pixels: Vec<u8>,
}

impl Canvas {
    pub fn new(width: u32, height: u32, format: PixelFormat) -> Canvas {
        Canvas {
            width,
            height,
            format,
            pixels: vec![0; width as usize * height as usize * 4],
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn format(&self) -> PixelFormat {
        self.format
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// The pixel at (`x`, `y`) as RGB.
    pub fn get(&self, x: u32, y: u32) -> Rgb {
        let i = (y as usize * self.width as usize + x as usize) * 4;
        let p = &self.pixels[i..i + 4];
        match self.format {
            PixelFormat::Rgba => Rgb::new(p[0], p[1], p[2]),
            PixelFormat::Bgra => Rgb::new(p[2], p[1], p[0]),
        }
    }

    /// The canvas as a drawing target.
    pub fn target(&mut self) -> Target<'_> {
        Target {
            width: self.width,
            height: self.height,
            format: self.format,
            pixels: &mut self.pixels,
        }
    }

    /// The image as RGBA bytes.
    pub fn to_rgba(&self) -> Vec<u8> {
        match self.format {
            PixelFormat::Rgba => self.pixels.clone(),
            PixelFormat::Bgra => {
                let mut v = self.pixels.clone();
                for p in v.as_chunks_mut::<4>().0 {
                    p.swap(0, 2);
                }
                v
            }
        }
    }

    /// Encodes the canvas as an 8-bit RGBA PNG.
    pub fn write_png(&self, out: impl Write) -> Result<(), String> {
        let mut enc = png::Encoder::new(out, self.width, self.height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().map_err(|e| e.to_string())?;
        w.write_image_data(&self.to_rgba())
            .map_err(|e| e.to_string())?;
        w.finish().map_err(|e| e.to_string())
    }
}

/// Pixels owned by someone else, such as a Wayland shared-memory buffer:
/// rows of `width` pixels, 4 bytes each, with no padding between rows.
pub struct Target<'a> {
    width: u32,
    height: u32,
    format: PixelFormat,
    pixels: &'a mut [u8],
}

impl<'a> Target<'a> {
    /// `None` unless `pixels` is exactly `width × height × 4` bytes.
    pub fn new(
        pixels: &'a mut [u8],
        width: u32,
        height: u32,
        format: PixelFormat,
    ) -> Option<Target<'a>> {
        (pixels.len() == width as usize * height as usize * 4).then_some(Target {
            width,
            height,
            format,
            pixels,
        })
    }

    fn bytes(&self, c: Rgb) -> [u8; 4] {
        match self.format {
            PixelFormat::Rgba => [c.r, c.g, c.b, 255],
            PixelFormat::Bgra => [c.b, c.g, c.r, 255],
        }
    }

    fn fill(&mut self, c: Rgb) {
        fill_pixels(self.pixels, self.bytes(c));
    }

    /// Fills the rectangle `x0..x1` × `y0..y1`, clipped to the canvas.
    fn fill_rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, c: Rgb) {
        let (w, h) = (self.width as i32, self.height as i32);
        let (x0, x1) = (x0.clamp(0, w) as usize, x1.clamp(0, w) as usize);
        let (y0, y1) = (y0.clamp(0, h) as usize, y1.clamp(0, h) as usize);
        if x0 >= x1 {
            return;
        }
        let px = self.bytes(c);
        let stride = self.width as usize * 4;
        for y in y0..y1 {
            fill_pixels(
                &mut self.pixels[y * stride + x0 * 4..y * stride + x1 * 4],
                px,
            );
        }
    }
}

/// Sets every 4-byte pixel of `bytes` to `px`, a word at a time when the
/// bytes are aligned for it.
fn fill_pixels(bytes: &mut [u8], px: [u8; 4]) {
    // SAFETY: every bit pattern is a valid u32 and a valid u8.
    let (head, words, tail) = unsafe { bytes.align_to_mut::<u32>() };
    if head.is_empty() {
        words.fill(u32::from_ne_bytes(px));
        for (b, v) in tail.iter_mut().zip(px) {
            *b = v;
        }
    } else {
        for p in bytes.as_chunks_mut::<4>().0 {
            *p = px;
        }
    }
}

/// What to render with [`render_still`].
#[derive(Clone, Debug, PartialEq)]
pub struct Still {
    pub width: u32,
    pub height: u32,
    /// Seconds since the wallpaper started.
    pub time: f64,
    pub fit: Fit,
    pub effects: Effects,
    /// Cursor position in pixels, if the mouse is over the desktop.
    pub cursor: Option<(f32, f32)>,
    /// Seconds since a click at the cursor (or the center), for ripples.
    pub ripple_age: Option<f32>,
}

impl Still {
    pub fn new(width: u32, height: u32) -> Still {
        Still {
            width,
            height,
            time: 0.0,
            fit: Fit::Fill,
            effects: Effects::NONE,
            cursor: None,
            ripple_age: None,
        }
    }
}

/// Renders one frame of a static or frames wallpaper, with effects, into a
/// new RGBA canvas.
pub fn render_still(
    renderer: &mut Renderer,
    wallpaper: &Wallpaper,
    still: &Still,
) -> Result<Canvas, String> {
    if still.width == 0 || still.height == 0 {
        return Err("the image size must be at least 1 × 1".into());
    }
    let frame = wallpaper
        .frame_at(still.time)
        .ok_or("use the script host to draw this wallpaper's grid first")?;
    let placement = Placement::for_art(
        frame.cols(),
        frame.rows(),
        still.width,
        still.height,
        renderer.cell_metrics(),
        still.fit,
    );

    Ok(render_grid_still(
        renderer,
        frame,
        placement,
        &wallpaper.meta,
        still,
    ))
}

/// Renders an already-drawn grid (including script output) with still effects.
pub fn render_grid_still(
    renderer: &mut Renderer,
    frame: &Grid,
    placement: Placement,
    meta: &asciimural_core::asc::Meta,
    still: &Still,
) -> Canvas {
    let to_cell = |(x, y): (f32, f32)| placement.cell_at(x, y);
    let input = InputState {
        pointer: still.cursor.map(to_cell).map(|(col, row)| Pointer {
            col,
            row,
            presence: 1.0,
        }),
        ripples: still
            .ripple_age
            .map(|age| {
                let at = still
                    .cursor
                    .unwrap_or((still.width as f32 / 2.0, still.height as f32 / 2.0));
                let (col, row) = to_cell(at);
                Ripple { col, row, age }
            })
            .into_iter()
            .collect(),
    };

    let mut canvas = Canvas::new(still.width, still.height, PixelFormat::Rgba);
    let bg = meta.bg();
    if still.effects.visible(&input) {
        let mut out = frame.clone();
        effects::apply(
            still.effects,
            frame,
            &mut out,
            &input,
            placement.cell_aspect(),
            still.time,
            meta.fg(),
        );
        renderer.draw(&out, &placement, bg, &mut canvas);
    } else {
        renderer.draw(frame, &placement, bg, &mut canvas);
    }
    canvas
}

#[cfg(test)]
mod tests {
    use super::*;
    use asciimural_core::Cell;

    #[test]
    fn bundled_font_is_monospace_shaped() {
        let m = Font::bundled().cell_metrics();
        // JetBrains Mono: 600 units wide, about 1.32 em tall.
        assert!((m.width - 0.6).abs() < 0.01, "{m:?}");
        assert!(m.height > 1.1 && m.height < 1.5, "{m:?}");
    }

    #[test]
    fn draws_background_and_glyph_inside_its_cell() {
        let mut r = Renderer::new(Font::bundled());
        let white = Rgb::WHITE;
        let red = Rgb::new(200, 0, 0);
        let mut g = Grid::new(2, 1, Cell::blank(white, Rgb::BLACK));
        g.set(
            0,
            0,
            Cell {
                ch: '#',
                fg: white,
                bg: Rgb::BLACK,
            },
        );
        g.set(
            1,
            0,
            Cell {
                ch: ' ',
                fg: white,
                bg: red,
            },
        );
        let p = Placement::covering(20.0, 24, 27, r.cell_metrics());
        let mut c = Canvas::new(24, 27, PixelFormat::Bgra);
        r.draw(&g, &p, Rgb::BLACK, &mut c);

        // The second cell is solid red; the first one has white ink.
        assert_eq!(c.get(18, 13), red);
        let ink = (0..12).flat_map(|x| (0..27).map(move |y| (x, y)));
        assert!(ink.clone().any(|(x, y)| c.get(x, y) == white));
        assert!(ink.clone().all(|(x, y)| c.get(x, y) != red));
        // BGRA byte order.
        let i = (13 * 24 + 18) * 4;
        assert_eq!(&c.pixels()[i..i + 4], &[0, 0, 200, 255]);
    }

    #[test]
    fn target_needs_the_exact_size() {
        let mut px = vec![0; 4 * 3 * 2];
        assert!(Target::new(&mut px, 3, 2, PixelFormat::Bgra).is_some());
        assert!(Target::new(&mut px, 3, 3, PixelFormat::Bgra).is_none());
    }

    #[test]
    fn draw_into_matches_draw() {
        let mut grid = Grid::new(4, 2, Cell::blank(Rgb::new(200, 0, 0), Rgb::new(0, 0, 0)));
        grid.put_str(0, 0, "a#", Rgb::new(255, 255, 255), Rgb::new(0, 0, 40));
        let mut r = Renderer::new(Font::bundled());
        let p = Placement::for_art(4, 2, 40, 30, r.cell_metrics(), Fit::Fit);
        let mut canvas = Canvas::new(40, 30, PixelFormat::Bgra);
        r.draw(&grid, &p, Rgb::new(9, 9, 9), &mut canvas);
        let mut px = vec![0; 40 * 30 * 4];
        let mut t = Target::new(&mut px, 40, 30, PixelFormat::Bgra).unwrap();
        r.draw_into(&grid, &p, Rgb::new(9, 9, 9), &mut t);
        assert_eq!(canvas.pixels(), &px[..]);
    }

    #[test]
    fn png_round_trip() {
        let mut c = Canvas::new(3, 2, PixelFormat::Bgra);
        c.target().fill(Rgb::new(1, 2, 3));
        let mut bytes = Vec::new();
        c.write_png(&mut bytes).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut buf).unwrap();
        assert_eq!(&buf[..4], &[1, 2, 3, 255]);
    }
}
