//! What each screen shows: its wallpaper, prepared with the screen's
//! settings, the mouse tracker, and when to draw next.

use std::sync::Arc;
use std::time::{Duration, Instant};

use asciimural_core::config::{ColorChoice, ScreenConfig};
use asciimural_core::effects;
use asciimural_core::input::Tracker;
use asciimural_core::{Cell, Grid, Placement, Rgb, Wallpaper};
use asciimural_platform::{PointerEvent, Screen};
use asciimural_render_cpu::{PixelFormat, Renderer, Target};

/// A wallpaper with one screen's color settings applied.
#[derive(Debug)]
pub struct Prepared {
    pub name: String,
    pub frames: Vec<Grid>,
    /// Playback speed of `frames` (unused for a single frame).
    pub fps: f64,
    pub background: Rgb,
    /// Color of the dust the glow draws in empty cells.
    pub dust: Rgb,
}

impl Prepared {
    pub fn new(wallpaper: &Wallpaper, settings: &ScreenConfig) -> Prepared {
        let meta = &wallpaper.meta;
        let (wall_bg, wall_fg) = (meta.bg(), meta.fg());
        let background = match settings.background {
            ColorChoice::Wallpaper => wall_bg,
            ColorChoice::Fixed(c) => c,
        };
        let dust = match settings.color {
            ColorChoice::Wallpaper => wall_fg,
            ColorChoice::Fixed(c) => c,
        };
        let frames = wallpaper
            .frames()
            .iter()
            .map(|g| {
                let mut g = g.clone();
                for cell in g.cells_mut() {
                    if let ColorChoice::Fixed(c) = settings.color {
                        cell.fg = c;
                    }
                    if cell.bg == wall_bg {
                        cell.bg = background;
                    }
                }
                g
            })
            .collect();
        let fps = settings
            .fps
            .or(wallpaper.fps())
            .map_or(1.0, f64::from)
            .max(0.01);
        Prepared {
            name: meta.name.clone(),
            frames,
            fps,
            background,
            dust,
        }
    }

    /// A static wallpaper that shows `message`, used when the configured
    /// one can't be loaded.
    pub fn error(message: &str) -> Prepared {
        let fg = Rgb::new(0xff, 0x6b, 0x6b);
        let dim = Rgb::new(0x8a, 0x8a, 0x8a);
        let bg = Rgb::new(0, 0, 0);
        let lines: Vec<String> = wrap(message, 72);
        let cols = 76;
        let rows = lines.len() + 6;
        let mut grid = Grid::new(cols, rows, Cell::blank(fg, bg));
        grid.put_str(2, 1, "asciimural: this wallpaper can't be shown", fg, bg);
        for (i, line) in lines.iter().enumerate() {
            grid.put_str(2, 3 + i, line, dim, bg);
        }
        grid.put_str(
            2,
            rows - 2,
            "Fix it in config.toml; it reloads on save.",
            dim,
            bg,
        );
        Prepared {
            name: "error".into(),
            frames: vec![grid],
            fps: 1.0,
            background: bg,
            dust: dim,
        }
    }

    fn animated(&self) -> bool {
        self.frames.len() > 1
    }

    /// The frame shown at `t` seconds.
    fn frame_index(&self, t: f64) -> usize {
        if !self.animated() {
            return 0;
        }
        ((t * self.fps).floor() as usize) % self.frames.len()
    }

    /// When the frame after the one shown at `t` starts.
    fn next_frame_time(&self, t: f64) -> f64 {
        ((t * self.fps).floor() + 1.0) / self.fps
    }
}

/// Splits `text` into lines of at most `width` characters, at spaces.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.extend(word.chars().take(width));
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// One screen's state.
pub struct View {
    pub screen: Screen,
    pub settings: ScreenConfig,
    pub wallpaper: Arc<Prepared>,
    placement: Placement,
    tracker: Tracker,
    pub covered: bool,
    /// Something changed that needs a redraw now.
    dirty: bool,
    last_draw: Option<Instant>,
    last_frame: usize,
    /// Scratch grid for effects.
    scratch: Grid,
    /// Frames drawn since the last report, for the log.
    pub drawn: u32,
}

impl View {
    pub fn new(
        screen: Screen,
        settings: ScreenConfig,
        wallpaper: Arc<Prepared>,
        renderer: &Renderer,
    ) -> View {
        let mut v = View {
            placement: Placement::covering(1.0, 1, 1, renderer.cell_metrics()),
            screen,
            settings,
            wallpaper,
            tracker: Tracker::default(),
            covered: false,
            dirty: true,
            last_draw: None,
            last_frame: 0,
            scratch: Grid::new(0, 0, Cell::blank(Rgb::new(0, 0, 0), Rgb::new(0, 0, 0))),
            drawn: 0,
        };
        v.relayout(renderer);
        v
    }

    /// Recomputes where the grid goes after a size or wallpaper change.
    pub fn relayout(&mut self, renderer: &Renderer) {
        let frame = &self.wallpaper.frames[0];
        self.placement = Placement::for_art(
            frame.cols(),
            frame.rows(),
            self.screen.width.max(1),
            self.screen.height.max(1),
            renderer.cell_metrics(),
            self.settings.fit,
        );
        self.dirty = true;
    }

    pub fn set_screen(&mut self, screen: Screen, renderer: &Renderer) {
        self.screen = screen;
        self.relayout(renderer);
    }

    pub fn set_wallpaper(
        &mut self,
        settings: ScreenConfig,
        wallpaper: Arc<Prepared>,
        renderer: &Renderer,
    ) {
        self.settings = settings;
        self.wallpaper = wallpaper;
        self.relayout(renderer);
    }

    pub fn pointer(&mut self, event: PointerEvent, t: f64) {
        match event {
            PointerEvent::Moved { x, y } => self.tracker.moved(x, y, t),
            PointerEvent::Left => self.tracker.left(t),
            PointerEvent::Pressed => self.tracker.clicked(t),
        }
    }

    pub fn set_covered(&mut self, covered: bool) {
        self.covered = covered;
        if !covered {
            self.dirty = true;
        }
    }

    /// When to draw next. `t` is seconds since `start`; `limit` the frame
    /// rate cap; `paused` whether drawing is paused here.
    pub fn next_frame(
        &self,
        start: Instant,
        now: Instant,
        t: f64,
        limit: u32,
        paused: bool,
    ) -> Option<Instant> {
        if paused {
            return None;
        }
        let at = |secs: f64| start + Duration::from_secs_f64(secs.max(0.0));
        let mut due: Option<Instant> = None;
        let mut want = |i: Instant| due = Some(due.map_or(i, |d: Instant| d.min(i)));

        if self.dirty || self.last_draw.is_none() {
            return Some(now);
        }
        let w = &self.wallpaper;
        if w.animated() {
            if w.frame_index(t) != self.last_frame {
                want(now);
            } else {
                want(at(w.next_frame_time(t)));
            }
        }
        if self.settings.effects != asciimural_core::Effects::NONE
            && let Some(change) = self.tracker.next_change(t)
        {
            want(at(change));
        }
        let due = due?;
        let earliest = self.last_draw? + Duration::from_secs_f64(1.0 / f64::from(limit.max(1)));
        Some(due.max(earliest))
    }

    /// Draws the screen at `t` into BGRX `pixels`.
    pub fn draw(&mut self, renderer: &mut Renderer, now: Instant, t: f64, pixels: &mut [u8]) {
        let (w, h) = (self.screen.width, self.screen.height);
        let Some(mut target) = Target::new(pixels, w, h, PixelFormat::Bgra) else {
            log::error!("{}: buffer has the wrong size", self.screen.name);
            return;
        };
        self.tracker.update(t);
        let index = self.wallpaper.frame_index(t);
        let grid = &self.wallpaper.frames[index];
        let p = self.placement;
        let input = self.tracker.state(t, |x, y| p.cell_at(x, y));
        let fx = self.settings.effects;
        if fx.visible(&input) {
            effects::apply(
                fx,
                grid,
                &mut self.scratch,
                &input,
                p.cell_aspect(),
                t,
                self.wallpaper.dust,
            );
            renderer.draw_into(&self.scratch, &p, self.wallpaper.background, &mut target);
        } else {
            renderer.draw_into(grid, &p, self.wallpaper.background, &mut target);
        }
        self.last_draw = Some(now);
        self.last_frame = index;
        self.dirty = false;
        self.drawn += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use asciimural_core::builtin;
    use asciimural_render_cpu::Font;

    fn screen() -> Screen {
        Screen {
            id: 1,
            name: "DP-1".into(),
            description: String::new(),
            width: 320,
            height: 200,
        }
    }

    fn view(name: &str, settings: ScreenConfig) -> (View, Renderer) {
        let r = Renderer::new(Font::bundled());
        let w = builtin::get(name).unwrap();
        let p = Arc::new(Prepared::new(&w, &settings));
        (View::new(screen(), settings, p, &r), r)
    }

    #[test]
    fn static_wallpaper_draws_once() {
        let settings = ScreenConfig {
            effects: asciimural_core::Effects::NONE,
            ..ScreenConfig::default()
        };
        let (mut v, mut r) = view("moon", settings);
        let start = Instant::now();
        assert_eq!(v.next_frame(start, start, 0.0, 60, false), Some(start));
        let mut px = vec![0; 320 * 200 * 4];
        v.draw(&mut r, start, 0.0, &mut px);
        assert_eq!(v.next_frame(start, start, 0.0, 60, false), None);
        assert!(px.chunks(4).any(|p| p != [0, 0, 0, 255]));
    }

    #[test]
    fn frames_follow_the_wallpaper_fps_under_the_cap() {
        let (mut v, mut r) = view("fire", ScreenConfig::default());
        assert_eq!(v.wallpaper.fps, 12.0);
        let start = Instant::now();
        let mut px = vec![0; 320 * 200 * 4];
        v.draw(&mut r, start, 0.0, &mut px);
        let next = v.next_frame(start, start, 0.0, 60, false).unwrap();
        assert_eq!(next - start, Duration::from_secs_f64(1.0 / 12.0));
        // A cap below the wallpaper's fps spaces frames further apart.
        let capped = v.next_frame(start, start, 0.0, 5, false).unwrap();
        assert_eq!(capped - start, Duration::from_secs_f64(1.0 / 5.0));
        // Paused: nothing.
        assert_eq!(v.next_frame(start, start, 0.0, 60, true), None);
    }

    #[test]
    fn mouse_wakes_a_static_wallpaper() {
        let (mut v, mut r) = view("moon", ScreenConfig::default());
        let start = Instant::now();
        let mut px = vec![0; 320 * 200 * 4];
        v.draw(&mut r, start, 0.0, &mut px);
        assert_eq!(v.next_frame(start, start, 0.0, 60, false), None);
        v.pointer(PointerEvent::Moved { x: 100.0, y: 80.0 }, 0.5);
        let now = start + Duration::from_millis(500);
        let next = v.next_frame(start, now, 0.5, 60, false).unwrap();
        assert!(next <= now + Duration::from_millis(17), "{:?}", next - now);
    }

    #[test]
    fn one_color_and_background_apply() {
        let settings = ScreenConfig {
            color: ColorChoice::Fixed(Rgb::new(1, 2, 3)),
            background: ColorChoice::Fixed(Rgb::new(4, 5, 6)),
            ..ScreenConfig::default()
        };
        let w = builtin::get("moon").unwrap();
        let p = Prepared::new(&w, &settings);
        assert_eq!(p.background, Rgb::new(4, 5, 6));
        assert!(
            p.frames[0]
                .cells()
                .iter()
                .all(|c| c.fg == Rgb::new(1, 2, 3))
        );
    }

    #[test]
    fn error_wallpaper_wraps_long_messages() {
        let p = Prepared::error(&"word ".repeat(60));
        assert_eq!(p.frames.len(), 1);
        assert!(p.frames[0].rows() > 7);
    }
}
