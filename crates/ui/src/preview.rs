//! Live previews. Each one is the daemon's own `View` (the same scene code
//! that draws the wallpaper) rendered by the CPU renderer into a texture.
//! Previews that are off screen are not drawn, and ones unused for a while
//! are dropped along with their script instances.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use asciimural_core::asc::ParamValue;
use asciimural_core::config::{GpuPreference, ScreenConfig};
use asciimural_core::layout::CellMetrics;
use asciimural_daemon::scene::{Compiled, Offscreen, Prepared, View};
use asciimural_platform::{Button, PointerEvent, Screen};
use asciimural_render_cpu::{Canvas, Damage, Font, PixelFormat, Renderer, Shown};
use asciimural_shader::DrawError;
use egui::{ColorImage, CornerRadius, Rect, TextureHandle, TextureOptions, Ui};

use crate::remote::Entry;

/// Previews animate at most this fast (`docs/design.md`).
pub const MAX_FPS: u32 = 30;
/// A preview not shown for this long is dropped.
const KEEP: Duration = Duration::from_secs(3);

/// Real time, or one frozen instant (snapshot tests).
#[derive(Clone, Copy, Debug)]
pub enum Clock {
    Real,
    Frozen(Instant),
}

impl Clock {
    pub fn now(self) -> Instant {
        match self {
            Clock::Real => Instant::now(),
            Clock::Frozen(at) => at,
        }
    }
}

/// How a preview maps the wallpaper onto its rectangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scale {
    /// The preview is its own small screen: scripts use the look's
    /// character size in the preview's pixels.
    Own,
    /// The preview is `screen` (pixels) shrunk to fit: exactly the real
    /// wallpaper, scaled down.
    Screen(u32, u32),
}

struct Preview {
    runner: asciimural_shader::Runner,
    /// A reload can keep the path and program but change header fields.
    source: Arc<asciimural_core::Wallpaper>,
    look: ScreenConfig,
    params: Vec<ParamValue>,
    scale: Scale,
    view: View,
    canvas: Canvas,
    shown: Option<Shown>,
    texture: Option<TextureHandle>,
    factor: f32,
    start: Instant,
    last_used: Instant,
    hovered: bool,
}

/// What a preview shows: a library wallpaper with one screen's settings.
#[derive(Clone, Copy)]
pub struct Subject<'a> {
    pub entry: &'a Entry,
    pub look: &'a ScreenConfig,
    pub scale: Scale,
    /// A shader's param values, in header order.
    pub params: &'a [ParamValue],
}

pub struct Previews {
    clock: Clock,
    renderer: Renderer,
    metrics: CellMetrics,
    map: HashMap<String, Preview>,
    /// The soonest a preview drawn this frame wants its next frame.
    next: Option<Instant>,
    /// Runs shader previews, on the GPU when there is one (ADR 0023).
    shaders: Offscreen,
}

impl Previews {
    pub fn new(clock: Clock) -> Previews {
        let font = Font::bundled();
        Previews {
            clock,
            metrics: font.cell_metrics(),
            renderer: Renderer::new(font),
            map: HashMap::new(),
            next: None,
            shaders: Offscreen::new(asciimural_shader::AdapterChoice::Any),
        }
    }

    /// Runs shader previews on the GPU the setting asks for, like the
    /// wallpaper itself. Nothing is opened before a shader is shown.
    pub fn prefer(&mut self, gpu: &GpuPreference) {
        if self.shaders.prefer(gpu) {
            for p in self.map.values_mut() {
                p.runner.reset();
                p.view.redraw();
            }
            // Those that showed why the last GPU failed start over.
            self.map.retain(|_, p| !p.view.wallpaper.is_error());
        }
    }

    /// Shows `entry` with `look` filling `rect`, under the key `key`.
    /// Pointer movement and clicks over it drive the mouse effects, as on
    /// the desktop. It adds no widget, so it never takes clicks from what
    /// is drawn over it.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        key: &str,
        rect: Rect,
        subject: Subject<'_>,
        radius: impl Into<CornerRadius>,
    ) {
        let Subject {
            entry,
            look,
            scale,
            params,
        } = subject;
        let radius = radius.into();
        if !ui.is_rect_visible(rect) || rect.width() < 1.0 || rect.height() < 1.0 {
            return;
        }
        let ppp = ui.ctx().pixels_per_point();
        let px = (
            (rect.width() * ppp).round().max(1.0) as u32,
            (rect.height() * ppp).round().max(1.0) as u32,
        );
        let now = self.clock.now();
        let metrics = self.metrics;

        let stale = self.map.get(key).is_none_or(|p| {
            !Arc::ptr_eq(&p.source, &entry.wallpaper)
                || p.look != *look
                || p.scale != scale
                || p.params != params
        });
        if stale {
            let previous = self.map.remove(key);
            let mut preview = Preview::new(entry, look, params, scale, px, ppp, metrics, now);
            if matches!(self.clock, Clock::Frozen(_)) {
                preview.view.wallpaper.set_shader_seed(0);
            }
            if let Some(old) = previous {
                // Keep the clock running so animations don't restart.
                preview.start = old.start;
                preview.texture = old.texture;
            }
            self.map.insert(key.to_owned(), preview);
        }
        let p = self.map.get_mut(key).expect("just inserted");
        p.last_used = now;
        if (p.canvas.width(), p.canvas.height()) != px {
            p.resize(px);
        }

        let t = now.saturating_duration_since(p.start).as_secs_f64();
        let pointer = ui
            .ctx()
            .pointer_hover_pos()
            .filter(|_| ui.rect_contains_pointer(rect));
        let to_screen = |pos: egui::Pos2| {
            (
                (pos.x - rect.left()) * ppp / p.factor,
                (pos.y - rect.top()) * ppp / p.factor,
            )
        };
        match pointer {
            Some(pos) => {
                let (x, y) = to_screen(pos);
                p.view.pointer(PointerEvent::Moved { x, y }, t);
                if ui.input(|i| i.pointer.primary_pressed()) {
                    p.view.pointer(
                        PointerEvent::Button {
                            button: Button::Left,
                            pressed: true,
                            x,
                            y,
                        },
                        t,
                    );
                }
                p.hovered = true;
            }
            None if p.hovered => {
                p.view.pointer(PointerEvent::Left, t);
                p.hovered = false;
            }
            None => {}
        }

        if let Some(due) = p.view.next_frame(p.start, now, t, MAX_FPS, false) {
            if due <= now {
                let frame = p.view.frame(now, t);
                let grid = match self.shaders.grid(&frame, &mut p.runner, now) {
                    Ok(grid) => grid,
                    // Every shader preview keeps its picture and starts
                    // over once the device is back.
                    Err(DrawError::Lost { retry, .. }) => {
                        p.view.redraw();
                        paint(ui, p.texture.as_ref(), rect, radius);
                        self.next = Some(self.next.map_or(retry, |n| n.min(retry)));
                        self.map.values_mut().for_each(|p| p.runner.reset());
                        return;
                    }
                    Err(DrawError::Failed(e)) => {
                        // The error scene is drawn on the next pass.
                        p.view.fail(&e);
                        // The device may be lost for good.
                        p.runner.reset();
                        ui.ctx().request_repaint();
                        return;
                    }
                };
                let mut placement = frame.placement;
                if p.factor != 1.0 {
                    let f = p.factor;
                    placement.font_px *= f;
                    placement.cell_w *= f;
                    placement.cell_h *= f;
                    placement.off_x *= f;
                    placement.off_y *= f;
                }
                let damage = self.renderer.draw_update(
                    &grid,
                    &placement,
                    frame.background,
                    &mut p.canvas.target(),
                    &mut p.shown,
                );
                if damage != Damage::None || p.texture.is_none() {
                    let image = ColorImage::from_rgba_unmultiplied(
                        [px.0 as usize, px.1 as usize],
                        p.canvas.pixels(),
                    );
                    match &mut p.texture {
                        Some(t) => t.set(image, TextureOptions::LINEAR),
                        None => {
                            p.texture = Some(ui.ctx().load_texture(
                                format!("preview-{key}"),
                                image,
                                TextureOptions::LINEAR,
                            ))
                        }
                    }
                }
                let t = now.saturating_duration_since(p.start).as_secs_f64();
                if let Some(next) = p.view.next_frame(p.start, now, t, MAX_FPS, false) {
                    self.next = Some(self.next.map_or(next, |n| n.min(next)));
                }
            } else {
                self.next = Some(self.next.map_or(due, |n| n.min(due)));
            }
        }

        paint(ui, p.texture.as_ref(), rect, radius);
    }

    /// Call once per frame after all previews: schedules the next repaint
    /// and drops previews that weren't shown recently.
    pub fn finish(&mut self, ctx: &egui::Context) {
        let now = self.clock.now();
        self.map
            .retain(|_, p| now.saturating_duration_since(p.last_used) < KEEP);
        if let (Some(next), Clock::Real) = (self.next.take(), self.clock) {
            ctx.request_repaint_after(next.saturating_duration_since(Instant::now()));
        }
    }
}

fn paint(ui: &Ui, texture: Option<&TextureHandle>, rect: Rect, radius: CornerRadius) {
    if let Some(texture) = texture {
        egui::Image::new(texture)
            .corner_radius(radius)
            .paint_at(ui, rect);
    } else {
        ui.painter().rect_filled(rect, radius, egui::Color32::BLACK);
    }
}

impl Preview {
    #[allow(clippy::too_many_arguments)]
    fn new(
        entry: &Entry,
        look: &ScreenConfig,
        params: &[ParamValue],
        scale: Scale,
        px: (u32, u32),
        ppp: f32,
        metrics: CellMetrics,
        now: Instant,
    ) -> Preview {
        let (screen, factor) = screen_for(scale, px);
        let mut scaled = look.clone();
        if scale == Scale::Own {
            scaled.character_size = (f32::from(look.character_size) * ppp)
                .round()
                .clamp(1.0, 255.0) as u8;
        }
        let compiled = match (&entry.program, &entry.shader) {
            (Some(p), _) => Compiled::Script(p),
            (None, Some(s)) => Compiled::Shader(s, params),
            (None, None) => Compiled::None,
        };
        let prepared = Prepared::new(&entry.wallpaper, &scaled, compiled)
            .unwrap_or_else(|e| Prepared::error(&format!("{}: {e}", entry.spec)));
        Preview {
            runner: asciimural_shader::Runner::new(),
            source: entry.wallpaper.clone(),
            look: look.clone(),
            params: params.to_vec(),
            scale,
            view: View::new(screen, scaled, prepared, metrics),
            canvas: Canvas::new(px.0, px.1, PixelFormat::Rgba),
            shown: None,
            texture: None,
            factor,
            start: now,
            last_used: now,
            hovered: false,
        }
    }

    fn resize(&mut self, px: (u32, u32)) {
        let (screen, factor) = screen_for(self.scale, px);
        self.factor = factor;
        self.view.set_screen(screen);
        self.canvas = Canvas::new(px.0, px.1, PixelFormat::Rgba);
        self.shown = None;
    }
}

/// The virtual screen a preview lays out on, and the factor from its
/// pixels to the preview's.
fn screen_for(scale: Scale, px: (u32, u32)) -> (Screen, f32) {
    let (w, h, factor) = match scale {
        Scale::Own => (px.0, px.1, 1.0),
        Scale::Screen(sw, sh) => {
            let factor = (px.0 as f32 / sw.max(1) as f32).min(px.1 as f32 / sh.max(1) as f32);
            (
                (px.0 as f32 / factor).round() as u32,
                (px.1 as f32 / factor).round() as u32,
                factor,
            )
        }
    };
    (
        Screen {
            primary: false,
            assignment_warning: None,
            id: 0,
            name: "preview".into(),
            description: String::new(),
            width: w.max(1),
            height: h.max(1),
            area: None,
            refresh_mhz: None,
        },
        factor,
    )
}

/// Rects for laying a `w`×`h` screen inside `outer`, centered.
pub fn fit_rect(outer: Rect, w: f32, h: f32) -> Rect {
    let s = (outer.width() / w).min(outer.height() / h);
    Rect::from_center_size(outer.center(), egui::vec2(w * s, h * s))
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell as Shared, RefCell};
    use std::rc::Rc;

    use asciimural_core::{Cell, Grid, Rgb, Wallpaper, builtin};
    use asciimural_shader::{AdapterChoice, Compute, Runner, ShaderFrame, SharedDevice};
    use egui_kittest::Harness;

    use super::*;

    /// Draws one color per opened device until `broken`.
    struct Fake {
        color: Rgb,
        broken: Rc<Shared<bool>>,
        draws: Rc<Shared<usize>>,
    }

    impl Compute for Fake {
        fn draw(&mut self, _: &mut Runner, frame: &ShaderFrame<'_>) -> Result<Grid, String> {
            self.check()?;
            self.draws.set(self.draws.get() + 1);
            let (cols, rows) = (frame.size.cols as usize, frame.size.rows as usize);
            Ok(Grid::new(cols, rows, Cell::blank(self.color, self.color)))
        }
        fn check(&self) -> Result<(), String> {
            if self.broken.get() {
                return Err("device lost".into());
            }
            Ok(())
        }
        fn is_software(&self) -> bool {
            self.color == SOFT
        }
        fn adapter(&self) -> asciimural_shader::AdapterId {
            asciimural_shader::AdapterId {
                name: "Fake".into(),
                backend: asciimural_shader::GpuBackend::Noop,
                class: asciimural_shader::GpuClass::Other,
            }
        }
    }

    const HARD: Rgb = Rgb::new(200, 30, 10);
    const SOFT: Rgb = Rgb::new(10, 30, 200);

    struct Bench {
        previews: Previews,
        entries: Vec<Entry>,
        start: Instant,
        broken: Rc<Shared<bool>>,
        draws: Rc<Shared<usize>>,
        opened: Rc<RefCell<Vec<AdapterChoice>>>,
        gpus: Rc<RefCell<Vec<GpuPreference>>>,
    }

    impl Bench {
        /// Two shader previews and a grid.
        fn new() -> Bench {
            let shader = |seed: u32| {
                let source = format!(
                    "asciimural 1\nkind = \"shader\"\nname = \"t{seed}\"\nabi = 1\n---\n@wgsl\n\
                     fn cell(c: Cell) -> Out {{ return draw(35u, vec3f(1.0), vec3f(0.0)); }}\n"
                );
                let wallpaper = Wallpaper::parse(&source).unwrap().wallpaper;
                Entry::new(format!("t{seed}"), false, wallpaper)
            };
            let moon = Entry::new("moon".into(), true, builtin::get("moon").unwrap());
            let start = Instant::now();
            let broken = Rc::new(Shared::new(false));
            let draws = Rc::new(Shared::new(0));
            let opened = Rc::new(RefCell::new(Vec::new()));
            let gpus = Rc::new(RefCell::new(Vec::new()));
            let mut previews = Previews::new(Clock::Frozen(start));
            let (switch, count, log) = (broken.clone(), draws.clone(), opened.clone());
            let asked = gpus.clone();
            previews.shaders = Offscreen::with(SharedDevice::with(
                AdapterChoice::Any,
                move |choice, gpu| {
                    log.borrow_mut().push(choice);
                    asked.borrow_mut().push(gpu.clone());
                    switch.set(false);
                    Ok(Box::new(Fake {
                        color: if choice == AdapterChoice::Software {
                            SOFT
                        } else {
                            HARD
                        },
                        broken: switch.clone(),
                        draws: count.clone(),
                    }))
                },
            ));
            Bench {
                previews,
                entries: vec![shader(1), shader(2), moon],
                start,
                broken,
                draws,
                opened,
                gpus,
            }
        }

        fn show(&mut self, ui: &mut Ui) {
            self.previews.next = None;
            for (i, entry) in self.entries.iter().enumerate() {
                let rect = Rect::from_min_size(
                    egui::pos2(10.0, 10.0 + 90.0 * i as f32),
                    egui::vec2(120.0, 80.0),
                );
                let subject = Subject {
                    entry,
                    look: &ScreenConfig::default(),
                    scale: Scale::Own,
                    params: &[],
                };
                self.previews.show(ui, &entry.spec, rect, subject, 0.0);
            }
        }

        /// The color in the middle of preview `key`.
        fn color(&self, key: &str) -> Rgb {
            let canvas = &self.previews.map[key].canvas;
            let at = (canvas.height() / 2 * canvas.width() + canvas.width() / 2) as usize * 4;
            let p = &canvas.pixels()[at..at + 3];
            Rgb::new(p[0], p[1], p[2])
        }

        fn failed(&self) -> Vec<&str> {
            let mut failed: Vec<_> = self.previews.map.iter().collect();
            failed.retain(|(_, p)| p.view.wallpaper.is_error());
            failed.into_iter().map(|(key, _)| key.as_str()).collect()
        }
    }

    /// Shows all previews `ms` after the start.
    fn at(harness: &mut Harness<'_, Bench>, ms: u64) {
        let bench = harness.state_mut();
        bench.previews.clock = Clock::Frozen(bench.start + Duration::from_millis(ms));
        harness.step();
    }

    fn harness() -> Harness<'static, Bench> {
        Harness::builder()
            .with_size(egui::vec2(200.0, 300.0))
            .build_ui_state(|ui, bench: &mut Bench| bench.show(ui), Bench::new())
    }

    #[test]
    fn previews_keep_their_picture_while_a_lost_device_recovers() {
        let mut h = harness();
        at(&mut h, 100);
        assert_eq!((h.state().color("t1"), h.state().color("t2")), (HARD, HARD));
        h.state().broken.set(true);
        let draws = h.state().draws.get();
        for ms in [200, 300, 500] {
            at(&mut h, ms);
            let b = h.state();
            assert_eq!((b.color("t1"), b.color("t2")), (HARD, HARD));
            let retry = b.start + Duration::from_millis(700);
            assert!(b.previews.next.unwrap() <= retry, "asks to be repainted");
            assert!(b.previews.map["t1"].texture.is_some());
        }
        assert_eq!(h.state().opened.borrow().len(), 1, "not before its delay");
        at(&mut h, 700);
        assert_eq!(h.state().opened.borrow().len(), 2);
        assert_eq!(h.state().draws.get(), draws + 2, "both play on");
        assert!(h.state().failed().is_empty(), "{:?}", h.state().failed());
    }

    #[test]
    fn previews_follow_the_gpu_setting_without_opening_one_early() {
        let mut h = harness();
        at(&mut h, 100);
        let named = GpuPreference::Named("Radeon".into());
        let draws = h.state().draws.get();
        for _ in 0..2 {
            h.state_mut().previews.prefer(&named);
        }
        assert_eq!(*h.state().gpus.borrow(), [GpuPreference::Auto]);
        at(&mut h, 200);
        let b = h.state();
        assert_eq!(*b.gpus.borrow(), [GpuPreference::Auto, named]);
        assert_eq!(b.draws.get(), draws + 2, "both are drawn again");
        assert!(b.failed().is_empty());
    }

    /// Values belong to the exact setting, which can spell a library path
    /// with `~/`. The previews must use the ones the screen uses.
    #[test]
    fn previews_use_the_parameters_of_the_screens_setting() {
        let home = directories::BaseDirs::new().unwrap();
        let path = home.home_dir().join("asciimural-test-only.asc");
        let source = "asciimural 1\nkind = \"shader\"\nname = \"mine\"\nabi = 1\n[params]\n\
                      speed = { type = \"number\", default = 1.0, min = 0.0, max = 4.0, \
                      label = \"Speed\" }\n---\n@wgsl\nfn cell(c: Cell) -> Out { \
                      return draw(35u, vec3f(params.speed), vec3f(0.0)); }\n";
        let wallpaper = Wallpaper::parse(source).unwrap().wallpaper;
        let entry = Entry::new(path.to_str().unwrap().into(), false, wallpaper);
        let bench = Bench::new();
        let status = asciimural_ipc::Status {
            desktop_error: None,
            paused: true,
            screens: vec![asciimural_ipc::ScreenStatus {
                primary: true,
                assignment_warning: None,
                id: 1,
                name: "DP-1".into(),
                description: String::new(),
                width: 1920,
                height: 1080,
                area: None,
                refresh_mhz: None,
                wallpaper: None,
                renderer: None,
                gpu: None,
                gpu_problem: None,
                covered: false,
                fps: 0.0,
                heavy: None,
            }],
        };
        let settings = "[screens.default]\nwallpaper = '~/asciimural-test-only.asc'\n\
                        [params.'~/asciimural-test-only.asc']\nspeed = 2.5\n";
        let remote = crate::Remote::fixed(status, settings, vec![entry]);
        let mut app = crate::App::new(remote, Clock::Frozen(bench.start));
        app.previews = bench.previews;
        let ctx = egui::Context::default();
        crate::setup(&ctx);
        for (tab, key) in [
            (crate::Tab::Library, "hero"),
            (crate::Tab::Screens, "screen:DP-1"),
        ] {
            app.tab = tab;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 800.0),
                )),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| app.show(ui))
                .drop_without_applying_deltas();
            assert_eq!(
                app.previews.map[key].params,
                [ParamValue::Number(2.5)],
                "{key}"
            );
        }
    }

    #[test]
    fn previews_move_to_software_when_the_gpu_keeps_failing() {
        let mut h = harness();
        for ms in [100, 1_000, 5_000] {
            at(&mut h, ms);
            at(&mut h, ms + 500);
            assert_eq!(h.state().color("t1"), HARD);
            h.state().broken.set(true);
            at(&mut h, ms + 600);
        }
        at(&mut h, 5_700);
        at(&mut h, 5_800);
        let b = h.state();
        assert_eq!((b.color("t1"), b.color("t2")), (SOFT, SOFT));
        assert_eq!(b.opened.borrow().len(), 4);
        assert!(b.failed().is_empty());
    }
}
