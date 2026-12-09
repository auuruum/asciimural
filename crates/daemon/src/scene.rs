//! What each screen shows: its wallpaper, prepared with the screen's
//! settings, the mouse tracker, and when to draw next.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::time::{Duration, Instant};

use asciimural_core::asc::Input;
use asciimural_core::config::{ColorChoice, ScreenConfig};
use asciimural_core::effects;
use asciimural_core::input::Tracker;
use asciimural_core::layout::CellMetrics;
use asciimural_core::{Cell, Grid, Placement, Rgb, Wallpaper};
use asciimural_platform::{Button, KeyboardEvent, PointerEvent, Screen};
use asciimural_render_cpu::{PixelFormat, Renderer, Target};

use asciimural_script::{Event, Instance, Limits, Program, ScriptError};

#[derive(Debug)]
enum Art {
    Frames(Vec<Grid>),
    Script {
        instance: Box<Instance>,
        mouse: bool,
        keyboard: bool,
        started: Option<Instant>,
        next_frame: Option<Instant>,
    },
}

/// A wallpaper with one screen's color settings applied.
#[derive(Debug)]
pub struct Prepared {
    pub name: String,
    art: Art,
    /// Playback speed (unused for a single frame).
    pub fps: f64,
    pub background: Rgb,
    wall_bg: Rgb,
    error: bool,
    /// Color of the dust the glow draws in empty cells.
    pub dust: Rgb,
}

impl Prepared {
    pub fn new(
        wallpaper: &Wallpaper,
        settings: &ScreenConfig,
        program: Option<&Program>,
    ) -> Result<Prepared, ScriptError> {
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
        let art = if let Some(program) = program {
            let seed = RandomState::new().build_hasher().finish();
            Art::Script {
                instance: Box::new(Instance::start(program, seed, Limits::default())?),
                mouse: meta.input.contains(&Input::Mouse),
                keyboard: meta.input.contains(&Input::Keyboard),
                started: None,
                next_frame: None,
            }
        } else {
            Art::Frames(
                wallpaper
                    .frames()
                    .iter()
                    .map(|g| {
                        let mut g = g.clone();
                        recolor(&mut g, settings.color, wall_bg, background);
                        g
                    })
                    .collect(),
            )
        };
        let fps = settings
            .fps
            .or(wallpaper.fps())
            .map_or(1.0, f64::from)
            .max(0.01);
        Ok(Prepared {
            name: meta.name.clone(),
            art,
            fps,
            background,
            wall_bg,
            error: false,
            dust,
        })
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
            art: Art::Frames(vec![grid]),
            fps: 1.0,
            background: bg,
            wall_bg: bg,
            error: true,
            dust: dim,
        }
    }

    pub fn frames(&self) -> &[Grid] {
        match &self.art {
            Art::Frames(frames) => frames,
            Art::Script { .. } => &[],
        }
    }

    pub fn is_script(&self) -> bool {
        matches!(self.art, Art::Script { .. })
    }

    /// The frame shown at `t` seconds.
    fn frame_index(&self, t: f64) -> usize {
        let n = self.frames().len();
        if n <= 1 {
            return 0;
        }
        ((t * self.fps).floor() as usize) % n
    }

    /// When the frame after the one shown at `t` starts.
    fn next_frame_time(&self, t: f64) -> f64 {
        ((t * self.fps).floor() + 1.0) / self.fps
    }
}

fn recolor(grid: &mut Grid, foreground: ColorChoice, wall_bg: Rgb, background: Rgb) {
    for cell in grid.cells_mut() {
        if let ColorChoice::Fixed(c) = foreground {
            cell.fg = c;
        }
        if cell.bg == wall_bg {
            cell.bg = background;
        }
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
    pub wallpaper: Prepared,
    placement: Placement,
    metrics: CellMetrics,
    recolored: Grid,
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
        wallpaper: Prepared,
        renderer: &Renderer,
    ) -> View {
        let mut v = View {
            placement: Placement::covering(1.0, 1, 1, renderer.cell_metrics()),
            metrics: renderer.cell_metrics(),
            recolored: Grid::new(0, 0, Cell::blank(Rgb::BLACK, Rgb::BLACK)),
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
        v.relayout();
        v
    }

    fn relayout(&mut self) {
        let (w, h) = (self.screen.width.max(1), self.screen.height.max(1));
        self.placement = match &mut self.wallpaper.art {
            Art::Frames(frames) => {
                let frame = &frames[0];
                let fit = if self.wallpaper.error {
                    asciimural_core::Fit::Fit
                } else {
                    self.settings.fit
                };
                Placement::for_art(frame.cols(), frame.rows(), w, h, self.metrics, fit)
            }
            Art::Script {
                instance,
                next_frame,
                ..
            } => {
                *next_frame = None;
                let p = Placement::covering(
                    f32::from(self.settings.character_size),
                    w,
                    h,
                    self.metrics,
                );
                if let Err(e) = instance.resize(p.cols, p.rows, p.cell_aspect()) {
                    self.fail_script(e);
                    return;
                }
                p
            }
        };
        self.dirty = true;
    }

    fn fail_script(&mut self, error: ScriptError) {
        let message = format!("{}: {error}", self.settings.wallpaper);
        log::error!("{}: {message}", self.screen.name);
        self.wallpaper = Prepared::error(&message);
        self.relayout();
    }

    pub fn set_screen(&mut self, screen: Screen) {
        self.screen = screen;
        self.relayout();
    }

    pub fn set_wallpaper(&mut self, settings: ScreenConfig, wallpaper: Prepared) {
        self.settings = settings;
        self.wallpaper = wallpaper;
        self.relayout();
    }

    pub fn declares_keyboard(&self) -> bool {
        matches!(self.wallpaper.art, Art::Script { keyboard: true, .. })
    }

    pub fn keyboard(&mut self, event: KeyboardEvent) {
        self.script_event(match event {
            KeyboardEvent::Down(key) => Event::KeyDown(key),
            KeyboardEvent::Up(key) => Event::KeyUp(key),
            KeyboardEvent::Text(ch) => Event::Text(ch),
            KeyboardEvent::Left => Event::KeyboardLeave,
        });
    }

    fn script_event(&mut self, event: Event) {
        if let Art::Script { instance, .. } = &mut self.wallpaper.art
            && let Err(e) = instance.event(event)
        {
            self.fail_script(e);
        }
    }

    pub fn pointer(&mut self, event: PointerEvent, t: f64) {
        let e = match event {
            PointerEvent::Moved { x, y } => {
                self.tracker.moved(x, y, t);
                let (col, row) = self.placement.cell_at(x, y);
                Event::MouseMove { col, row }
            }
            PointerEvent::Left => {
                self.tracker.left(t);
                Event::MouseLeave
            }
            PointerEvent::Button {
                button,
                pressed,
                x,
                y,
            } => {
                if pressed && button == Button::Left {
                    self.tracker.moved(x, y, t);
                    self.tracker.clicked(t);
                }
                let (col, row) = self.placement.cell_at(x, y);
                if pressed {
                    Event::MouseDown { button, col, row }
                } else {
                    Event::MouseUp { button, col, row }
                }
            }
            PointerEvent::Scroll { dx, dy } => Event::Scroll { dx, dy },
        };
        if matches!(self.wallpaper.art, Art::Script { mouse: true, .. }) {
            self.script_event(e);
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
        if let Art::Script { next_frame, .. } = &w.art {
            want(next_frame.unwrap_or(now));
        } else if w.frames().len() > 1 {
            if w.frame_index(t) != self.last_frame {
                want(now);
            } else {
                want(at(w.next_frame_time(t)));
            }
        }
        if !w.error
            && self.settings.effects != asciimural_core::Effects::NONE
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
        if let Art::Script {
            instance,
            started,
            next_frame,
            ..
        } = &mut self.wallpaper.art
            && next_frame.is_none_or(|due| now >= due)
        {
            // Effects may redraw between script ticks. Reuse the last
            // script grid rather than advancing its animation early.
            let since = now.saturating_duration_since(*started.get_or_insert(now));
            match instance.frame(since.as_secs_f64()) {
                Ok(_) => {
                    *next_frame = Some(now + Duration::from_secs_f64(1.0 / self.wallpaper.fps))
                }
                Err(e) => self.fail_script(e),
            }
        }

        let index = self.wallpaper.frame_index(t);
        let grid = match &self.wallpaper.art {
            Art::Frames(frames) => &frames[index],
            Art::Script { instance, .. } => {
                let grid = instance.grid();
                if self.settings.color == ColorChoice::Wallpaper
                    && self.wallpaper.background == self.wallpaper.wall_bg
                {
                    grid
                } else {
                    self.recolored.resize(
                        grid.cols(),
                        grid.rows(),
                        Cell::blank(Rgb::BLACK, Rgb::BLACK),
                    );
                    self.recolored.cells_mut().copy_from_slice(grid.cells());
                    recolor(
                        &mut self.recolored,
                        self.settings.color,
                        self.wallpaper.wall_bg,
                        self.wallpaper.background,
                    );
                    &self.recolored
                }
            }
        };
        let p = self.placement;
        let input = self.tracker.state(t, |x, y| p.cell_at(x, y));
        let fx = if self.wallpaper.error {
            asciimural_core::Effects::NONE
        } else {
            self.settings.effects
        };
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
        let p = Prepared::new(&w, &settings, None).unwrap();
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
        let p = Prepared::new(&w, &settings, None).unwrap();
        assert_eq!(p.background, Rgb::new(4, 5, 6));
        assert!(
            p.frames()[0]
                .cells()
                .iter()
                .all(|c| c.fg == Rgb::new(1, 2, 3))
        );
    }

    #[test]
    fn error_wallpaper_wraps_long_messages() {
        let p = Prepared::error(&"word ".repeat(60));
        assert_eq!(p.frames().len(), 1);
        assert!(p.frames()[0].rows() > 7);
    }
}
