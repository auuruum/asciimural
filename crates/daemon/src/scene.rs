//! What each screen shows: its wallpaper, prepared with the screen's
//! settings, the mouse tracker, and when to draw next.

use std::borrow::Cow;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};

use asciimural_core::asc::{Input, ParamValue};
use asciimural_core::config::{ColorChoice, GpuPreference, ScreenConfig};
use asciimural_core::effects;
use asciimural_core::input::Tracker;
use asciimural_core::layout::CellMetrics;
use asciimural_core::{Cell, Effects, Grid, Placement, Rgb, Wallpaper};
use asciimural_platform::{Button, Frame, KeyboardEvent, Picture, PointerEvent, Screen};
use asciimural_shader as shader;

use asciimural_script::{Event, Instance, Limits, Program, ScriptError};

/// The slowest a shader runs after the budget guard slowed it down.
pub const MIN_SHADER_FPS: f64 = 10.0;

/// What a wallpaper needs besides its file: a compiled script or shader.
#[derive(Clone, Copy)]
pub enum Compiled<'a> {
    None,
    Script(&'a Program),
    /// The shader and the user's param values, in header order.
    Shader(&'a Arc<shader::Program>, &'a [ParamValue]),
}

enum Art {
    Frames(Vec<Grid>),
    Script {
        instance: Box<Instance>,
        mouse: bool,
        keyboard: bool,
        started: Option<Instant>,
        next_frame: Option<Instant>,
    },
    Shader(Box<ShaderArt>),
}

struct ShaderArt {
    /// This run's identity: a rebuilt view is a new scene for the runner.
    scene: u64,
    program: Arc<shader::Program>,
    params: Vec<ParamValue>,
    seed: u32,
    started: Option<Instant>,
    next_frame: Option<Instant>,
    /// Presses as (x, y) in pixels, time, button; newest first.
    clicks: Vec<((f32, f32), f64, u32)>,
    size: shader::GridSize,
    finish: shader::Finish,
}

/// A new shader scene identity, unique in this process.
fn next_scene() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl std::fmt::Debug for Art {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Art::Frames(_) => "Frames",
            Art::Script { .. } => "Script",
            Art::Shader(_) => "Shader",
        })
    }
}

/// A wallpaper with one screen's color settings applied.
#[derive(Debug)]
pub struct Prepared {
    pub name: String,
    /// The wallpaper's kind; `None` for the error wallpaper.
    pub kind: Option<asciimural_core::Kind>,
    art: Art,
    /// Playback speed (unused for a single frame).
    pub fps: f64,
    pub background: Rgb,
    wall_bg: Rgb,
    error: Option<String>,
    /// Color of the dust the glow draws in empty cells.
    pub dust: Rgb,
}

impl Prepared {
    pub fn new(
        wallpaper: &Wallpaper,
        settings: &ScreenConfig,
        compiled: Compiled<'_>,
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
        let seed = RandomState::new().build_hasher().finish();
        let art = if let Compiled::Script(program) = compiled {
            Art::Script {
                instance: Box::new(Instance::start(program, seed, Limits::default())?),
                mouse: meta.input.contains(&Input::Mouse),
                keyboard: meta.input.contains(&Input::Keyboard),
                started: None,
                next_frame: None,
            }
        } else if let Compiled::Shader(program, params) = compiled {
            Art::Shader(Box::new(ShaderArt {
                scene: next_scene(),
                program: program.clone(),
                params: params.to_vec(),
                seed: seed as u32,
                started: None,
                next_frame: None,
                clicks: Vec::new(),
                size: shader::GridSize {
                    cols: 1,
                    rows: 1,
                    aspect: 1.0,
                },
                finish: shader::Finish {
                    fg: match settings.color {
                        ColorChoice::Fixed(c) => Some(c),
                        ColorChoice::Wallpaper => None,
                    },
                    bg: (background != wall_bg).then_some((wall_bg, background)),
                    dust,
                    ..shader::Finish::none()
                },
            }))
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
            kind: Some(wallpaper.kind()),
            art,
            fps,
            background,
            wall_bg,
            error: None,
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
            kind: None,
            art: Art::Frames(vec![grid]),
            fps: 1.0,
            background: bg,
            wall_bg: bg,
            error: Some(message.to_owned()),
            dust: dim,
        }
    }

    pub fn frames(&self) -> &[Grid] {
        match &self.art {
            Art::Frames(frames) => frames,
            Art::Script { .. } | Art::Shader(_) => &[],
        }
    }

    /// Pin the procedural pattern for an offscreen snapshot, like `render`.
    pub fn set_shader_seed(&mut self, seed: u32) {
        if let Art::Shader(shader) = &mut self.art {
            shader.seed = seed;
        }
    }

    /// The shader program, for a shader wallpaper.
    pub fn shader(&self) -> Option<&Arc<shader::Program>> {
        match &self.art {
            Art::Shader(s) => Some(&s.program),
            _ => None,
        }
    }

    pub fn is_error(&self) -> bool {
        self.error.is_some()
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
    wallpaper_changed: bool,
    /// Something changed that needs a redraw now.
    dirty: bool,
    last_draw: Option<Instant>,
    last_frame: usize,
    /// Scratch grid for effects.
    scratch: Grid,
    /// A shader runs this many times slower than its fps (budget guard).
    slowdown: f64,
    /// Shown with the status: a failed reload, a slowed-down shader.
    warning: Option<String>,
}

impl View {
    pub fn new(
        screen: Screen,
        settings: ScreenConfig,
        wallpaper: Prepared,
        metrics: CellMetrics,
    ) -> View {
        let mut v = View {
            placement: Placement::covering(1.0, 1, 1, metrics),
            metrics,
            recolored: Grid::new(0, 0, Cell::blank(Rgb::BLACK, Rgb::BLACK)),
            screen,
            settings,
            wallpaper,
            tracker: Tracker::default(),
            wallpaper_changed: true,
            dirty: true,
            last_draw: None,
            last_frame: 0,
            scratch: Grid::new(0, 0, Cell::blank(Rgb::new(0, 0, 0), Rgb::new(0, 0, 0))),
            slowdown: 1.0,
            warning: None,
        };
        v.relayout();
        v
    }

    fn relayout(&mut self) {
        let (w, h) = (self.screen.width.max(1), self.screen.height.max(1));
        self.placement = match &mut self.wallpaper.art {
            Art::Frames(frames) => {
                let frame = &frames[0];
                let fit = if self.wallpaper.error.is_some() {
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
            Art::Shader(s) => {
                s.next_frame = None;
                let p = Placement::covering(
                    f32::from(self.settings.character_size),
                    w,
                    h,
                    self.metrics,
                );
                s.size = shader::GridSize {
                    cols: p.cols as u32,
                    rows: p.rows as u32,
                    aspect: p.cell_aspect(),
                };
                p
            }
        };
        self.dirty = true;
    }

    fn fail_script(&mut self, error: ScriptError) {
        self.fail(&error.to_string());
    }

    /// Replaces the wallpaper with an error wallpaper that says why.
    pub fn fail(&mut self, error: &str) {
        self.warning = None;
        let message = format!("{}: {error}", self.settings.wallpaper);
        log::error!("{}: {message}", self.screen.name);
        self.wallpaper = Prepared::error(&message);
        self.wallpaper_changed = true;
        self.relayout();
    }

    pub fn set_screen(&mut self, screen: Screen) {
        self.screen = screen;
        self.relayout();
    }

    pub fn redraw(&mut self) {
        self.dirty = true;
    }

    pub fn inherit_input(&mut self, previous: &View) {
        self.tracker = previous.tracker.clone();
    }

    /// Sets the warning shown with the wallpaper's status.
    pub fn set_warning(&mut self, warning: Option<String>) {
        if self.warning != warning {
            self.warning = warning;
            self.wallpaper_changed = true;
        }
    }

    /// What `status` reports about this screen's wallpaper.
    pub fn status(&self) -> asciimural_ipc::WallpaperStatus {
        asciimural_ipc::WallpaperStatus {
            selection: self.settings.wallpaper.clone(),
            name: self.wallpaper.name.clone(),
            error: self.wallpaper.is_error(),
            kind: self.wallpaper.kind.map(|k| k.as_str().to_owned()),
            warning: self
                .warning
                .clone()
                .or_else(|| self.wallpaper.error.clone()),
        }
    }

    pub fn take_wallpaper_changed(&mut self) -> bool {
        std::mem::take(&mut self.wallpaper_changed)
    }

    /// The number of cells a shader computes per frame, for a shader.
    pub fn shader_cells(&self) -> Option<u64> {
        match &self.wallpaper.art {
            Art::Shader(s) => Some(s.size.cells()),
            _ => None,
        }
    }

    /// The fps a shader is drawn at now, after any slowdown.
    pub fn shader_fps(&self) -> f64 {
        self.wallpaper.fps / self.slowdown
    }

    /// The wallpaper's own fps (the user's `fps` setting, else its header).
    pub fn fps(&self) -> f64 {
        self.wallpaper.fps
    }

    /// The fps a shader really runs at under the frame rate cap `limit`.
    pub fn effective_shader_fps(&self, limit: u32) -> f64 {
        self.shader_fps().min(f64::from(limit.max(1)))
    }

    /// Halves the rate a shader really runs at under the cap `limit`, down
    /// to [`MIN_SHADER_FPS`]. `false` when it already runs that slowly (a
    /// cap below the minimum is never raised).
    pub fn slow_down(&mut self, limit: u32) -> bool {
        let fps = self.effective_shader_fps(limit);
        if fps <= MIN_SHADER_FPS {
            return false;
        }
        let next = (fps / 2.0).max(MIN_SHADER_FPS);
        self.slowdown = self.wallpaper.fps / next;
        true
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

    /// Expire hover and click effects without replaying them after unlock.
    pub fn clear_input(&mut self) {
        self.tracker = Tracker::default();
        if let Art::Shader(shader) = &mut self.wallpaper.art {
            shader.clicks.clear();
        }
        if matches!(self.wallpaper.art, Art::Script { mouse: true, .. }) {
            self.script_event(Event::MouseLeave);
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
                if pressed && let Art::Shader(s) = &mut self.wallpaper.art {
                    let code = match button {
                        Button::Left => 0,
                        Button::Right => 1,
                        Button::Middle => 2,
                    };
                    s.clicks.insert(0, ((x, y), t, code));
                    s.clicks.truncate(4);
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
        let Some(last_draw) = self.last_draw else {
            return Some(now);
        };
        let at = |secs: f64| start + Duration::from_secs_f64(secs.max(0.0));
        let mut due: Option<Instant> = None;
        let mut want = |i: Instant| due = Some(due.map_or(i, |d: Instant| d.min(i)));
        let w = &self.wallpaper;
        if self.dirty {
            want(now);
        } else if let Art::Script { next_frame, .. } = &w.art {
            want(next_frame.unwrap_or(now));
        } else if let Art::Shader(s) = &w.art {
            want(s.next_frame.unwrap_or(now));
        } else if w.frames().len() > 1 {
            if w.frame_index(t) != self.last_frame {
                want(now);
            } else {
                want(at(w.next_frame_time(t)));
            }
        }
        if !w.is_error()
            && self.settings.effects != asciimural_core::Effects::NONE
            && let Some(change) = self.tracker.next_change(t)
        {
            want(at(change));
        }
        let due = due?;
        // Invalidations (including uncover) and mouse effects must also
        // respect the cap and any slowdown imposed by the guard.
        let mut cap = f64::from(limit.max(1));
        if self.slowdown > 1.0 {
            cap = cap.min(self.shader_fps());
        }
        let earliest = last_draw + Duration::from_secs_f64(1.0 / cap);
        Some(due.max(earliest))
    }

    /// Prepares the grid at `t`, advancing any script and applying effects.
    pub fn frame(&mut self, now: Instant, t: f64) -> Frame<'_> {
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

        if let Art::Shader(_) = &self.wallpaper.art {
            return self.shader_frame(now, t);
        }
        let index = self.wallpaper.frame_index(t);
        let grid = match &self.wallpaper.art {
            Art::Frames(frames) => &frames[index],
            Art::Shader(_) => unreachable!("handled above"),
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
        let fx = if self.wallpaper.is_error() {
            asciimural_core::Effects::NONE
        } else {
            self.settings.effects
        };
        let grid = if fx.visible(&input) {
            effects::apply(
                fx,
                grid,
                &mut self.scratch,
                &input,
                p.cell_aspect(),
                t,
                self.wallpaper.dust,
            );
            &self.scratch
        } else {
            grid
        };
        self.last_draw = Some(now);
        self.last_frame = index;
        self.dirty = false;
        Frame {
            picture: Picture::Grid(grid),
            placement: p,
            background: self.wallpaper.background,
        }
    }

    /// A shader frame: the shader runs every time a frame is drawn, at
    /// its fps, or faster while the mouse effects animate.
    fn shader_frame(&mut self, now: Instant, t: f64) -> Frame<'_> {
        let p = self.placement;
        let input = self.tracker.state(t, |x, y| p.cell_at(x, y));
        let fps = self.shader_fps();
        let fx = if self.wallpaper.is_error() {
            Effects::NONE
        } else {
            self.settings.effects
        };
        let Art::Shader(s) = &mut self.wallpaper.art else {
            unreachable!("called for shaders")
        };
        let started = *s.started.get_or_insert(now);
        if s.next_frame.is_none_or(|due| now >= due) {
            s.next_frame = Some(now + Duration::from_secs_f64(1.0 / fps));
        }
        let mut mouse = shader::Mouse::default();
        if s.program.mouse {
            if let Some(ptr) = input.pointer {
                mouse.col = ptr.col;
                mouse.row = ptr.row;
                mouse.presence = ptr.presence;
            }
            for (slot, &((x, y), t0, button)) in mouse.clicks.iter_mut().zip(&s.clicks) {
                let (col, row) = p.cell_at(x, y);
                *slot = shader::Click {
                    col,
                    row,
                    age: (t - t0).max(0.0) as f32,
                    button,
                };
            }
        }
        s.finish.effects = fx;
        s.finish.input = input;
        s.finish.time = t;
        self.last_draw = Some(now);
        self.dirty = false;
        Frame {
            picture: Picture::Shader(shader::ShaderFrame {
                program: &s.program,
                size: s.size,
                input: shader::Input {
                    scene: s.scene,
                    time: now.saturating_duration_since(started).as_secs_f64(),
                    seed: s.seed,
                    mouse,
                    params: &s.params,
                },
                finish: &s.finish,
            }),
            placement: p,
            background: self.wallpaper.background,
        }
    }
}

/// Runs shader frames on a device of its own and reads them back, for
/// whoever draws with the CPU renderer outside the backend: app previews,
/// tests and benchmarks.
pub struct Offscreen(shader::SharedDevice);

impl Offscreen {
    pub fn new(choice: shader::AdapterChoice) -> Offscreen {
        Offscreen::with(shader::SharedDevice::new(choice))
    }

    pub fn with(device: shader::SharedDevice) -> Offscreen {
        Offscreen(device)
    }

    /// Uses the GPU `gpu` asks for from now on. Returns whether every
    /// runner has to start over ([`shader::SharedDevice::prefer`]).
    pub fn prefer(&mut self, gpu: &GpuPreference) -> bool {
        self.0.prefer(gpu)
    }

    /// The cells `frame` shows, after any shader ran.
    pub fn grid<'a>(
        &mut self,
        frame: &'a Frame<'_>,
        runner: &mut shader::Runner,
        now: Instant,
    ) -> Result<Cow<'a, Grid>, shader::DrawError> {
        match &frame.picture {
            Picture::Grid(g) => Ok(Cow::Borrowed(*g)),
            Picture::Shader(s) => self.0.draw(runner, s, now).map(Cow::Owned),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use asciimural_core::builtin;
    use asciimural_render_cpu::{Canvas, Font, PixelFormat, Renderer};

    fn screen() -> Screen {
        Screen {
            primary: false,
            assignment_warning: None,
            id: 1,
            name: "DP-1".into(),
            description: String::new(),
            width: 320,
            height: 200,
            area: None,
            refresh_mhz: None,
        }
    }

    fn view(name: &str, settings: ScreenConfig) -> View {
        let w = builtin::get(name).unwrap();
        let p = Prepared::new(&w, &settings, Compiled::None).unwrap();
        View::new(screen(), settings, p, Font::bundled().cell_metrics())
    }

    #[test]
    fn static_wallpaper_draws_once() {
        let settings = ScreenConfig {
            effects: asciimural_core::Effects::NONE,
            ..ScreenConfig::default()
        };
        let mut v = view("moon", settings);
        let start = Instant::now();
        assert_eq!(v.next_frame(start, start, 0.0, 60, false), Some(start));
        let frame = v.frame(start, 0.0);
        let mut canvas = Canvas::new(320, 200, PixelFormat::Bgra);
        let Picture::Grid(grid) = frame.picture else {
            panic!("a grid")
        };
        Renderer::new(Font::bundled()).draw(grid, &frame.placement, frame.background, &mut canvas);
        assert!(
            canvas
                .pixels()
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| *p != [0, 0, 0, 255])
        );
        assert_eq!(v.next_frame(start, start, 0.0, 60, false), None);
    }

    #[test]
    fn frames_follow_the_wallpaper_fps_under_the_cap() {
        let mut v = view("fire", ScreenConfig::default());
        assert_eq!(v.wallpaper.fps, 12.0);
        let start = Instant::now();
        v.frame(start, 0.0);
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
        let mut v = view("moon", ScreenConfig::default());
        let start = Instant::now();
        v.frame(start, 0.0);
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
        let p = Prepared::new(&w, &settings, Compiled::None).unwrap();
        assert_eq!(p.background, Rgb::new(4, 5, 6));
        assert!(
            p.frames()[0]
                .cells()
                .iter()
                .all(|c| c.fg == Rgb::new(1, 2, 3))
        );
    }

    #[test]
    fn slowdowns_halve_the_rate_the_cap_allows() {
        let settings = ScreenConfig {
            fps: Some(120.0),
            ..ScreenConfig::default()
        };
        let w = builtin::get("fire-shader").unwrap();
        let program = Arc::new(shader::Program::compile(&w).unwrap());
        let params = asciimural_core::asc::resolve_values(&program.params, None).0;
        let p = Prepared::new(&w, &settings, Compiled::Shader(&program, &params)).unwrap();
        let mut v = View::new(screen(), settings, p, Font::bundled().cell_metrics());
        // Capped at 30, the shader runs at 30: halving starts there.
        assert!(v.slow_down(30));
        assert_eq!(v.effective_shader_fps(30), 15.0);
        assert!(v.slow_down(30));
        assert_eq!(v.effective_shader_fps(30), MIN_SHADER_FPS);
        assert!(!v.slow_down(30));
        // A cap under the minimum is never raised to reach it.
        let mut capped = view_with(&w, &program, &params, 8.0);
        assert!(!capped.slow_down(8));
        assert_eq!(capped.effective_shader_fps(8), 8.0);
    }

    fn view_with(
        w: &Wallpaper,
        program: &Arc<shader::Program>,
        params: &[ParamValue],
        fps: f32,
    ) -> View {
        let settings = ScreenConfig {
            fps: Some(fps),
            ..ScreenConfig::default()
        };
        let p = Prepared::new(w, &settings, Compiled::Shader(program, params)).unwrap();
        View::new(screen(), settings, p, Font::bundled().cell_metrics())
    }

    #[test]
    fn error_wallpaper_wraps_long_messages() {
        let p = Prepared::error(&"word ".repeat(60));
        assert_eq!(p.frames().len(), 1);
        assert!(p.frames()[0].rows() > 7);
    }
}
