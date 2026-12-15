//! Live previews. Each one is the daemon's own `View` (the same scene code
//! that draws the wallpaper) rendered by the CPU renderer into a texture.
//! Previews that are off screen are not drawn, and ones unused for a while
//! are dropped along with their script instances.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use asciimural_core::asc::ParamValue;
use asciimural_core::config::ScreenConfig;
use asciimural_core::layout::CellMetrics;
use asciimural_daemon::scene::{Compiled, Offscreen, Prepared, View};
use asciimural_platform::{Button, PointerEvent, Screen};
use asciimural_render_cpu::{Canvas, Damage, Font, PixelFormat, Renderer, Shown};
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
                let grid = match self.shaders.grid(&frame, &mut p.runner) {
                    Ok(grid) => grid,
                    Err(e) => {
                        // The error scene is drawn on the next pass.
                        p.view.fail(&e);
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

        if let Some(texture) = &p.texture {
            egui::Image::new(texture)
                .corner_radius(radius)
                .paint_at(ui, rect);
        } else {
            ui.painter().rect_filled(rect, radius, egui::Color32::BLACK);
        }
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
