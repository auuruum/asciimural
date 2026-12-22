//! Customize: a large live preview that follows every control, and the
//! controls for one screen's look. "Apply to <screen>" saves them.

use asciimural_core::asc::{Input, Param, ParamValue};
use asciimural_core::config::RendererMode;

mod parameters;
use asciimural_core::config::{CHARACTER_SIZES, ColorChoice, ScreenConfig};
use asciimural_core::{Fit, Kind, Placement, Rgb};
use egui::{Align, Layout, Rect, Sense, Ui, pos2, vec2};

use crate::app::{self, App, Tab};
use crate::edit::Edit;
use crate::preview::{Scale, Subject, fit_rect};
use crate::remote::Command;
use crate::theme::{self, Weight};
use crate::widgets::{self, ButtonKind, SEGMENTS_CUSTOMIZE};

const PAD: f32 = 32.0;
const PREVIEW_H: f32 = 470.0;
const MAIN_MIN_W: f32 = 560.0;
const GAP: f32 = 28.0;
/// The screen size previews assume when no screen is connected.
const FALLBACK_SCREEN: (u32, u32) = (1920, 1080);
/// "One color" draws every character in `text`.
const ONE_COLOR: Rgb = Rgb::new(0xed, 0xed, 0xed);
const BACKGROUNDS: [(&str, Option<Rgb>); 5] = [
    ("Wallpaper's own", None),
    ("Black", Some(Rgb::new(0, 0, 0))),
    ("Ink", Some(Rgb::new(0x0b, 0x0d, 0x14))),
    ("Graphite", Some(Rgb::new(0x16, 0x16, 0x16))),
    ("Ember", Some(Rgb::new(0x14, 0x09, 0x04))),
];

/// What Customize is editing.
pub struct State {
    pub spec: String,
    /// The screen "Apply" writes to.
    pub screen: Option<String>,
    /// The tab to go back to.
    pub from: Tab,
    pub look: ScreenConfig,
    pub keyboard: bool,
    params: Vec<ParamValue>,
    schema: Vec<Param>,
    expanded: Option<usize>,
}

impl State {
    pub fn new(app: &App, spec: &str, screen: Option<String>, from: Tab) -> State {
        let config = &app.remote.config;
        let base = match &screen {
            Some(name) => config.screen(name),
            None => config.default_screen.clone(),
        };
        State {
            spec: spec.to_owned(),
            params: app
                .entry(spec)
                .map_or_else(Vec::new, |e| e.params_as(config, spec)),
            schema: app
                .entry(spec)
                .and_then(|e| e.shader.as_ref())
                .map_or_else(Vec::new, |s| s.params.clone()),
            expanded: None,
            look: ScreenConfig {
                wallpaper: spec.to_owned(),
                ..base
            },
            keyboard: config.keyboard.allow.iter().any(|s| s == spec),
            screen,
            from,
        }
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let Some(mut state) = app.customize.take() else {
        return;
    };
    let Some(entry) = app.entry(&state.spec).cloned() else {
        // The wallpaper left the library.
        app.tab = state.from;
        return;
    };
    let schema = entry
        .shader
        .as_ref()
        .map_or(&[][..], |s| s.params.as_slice());
    if state.schema != schema {
        state.params = entry.params_as(&app.remote.config, &state.spec);
        state.schema = schema.to_vec();
        state.expanded = None;
    }
    let width = ui.available_width();
    ui.add_space(22.0);
    let back = breadcrumb(ui, &state, &entry.name, width);
    ui.add_space(16.0);

    let inner = width - PAD * 2.0;
    let side = if inner - GAP - 380.0 >= MAIN_MIN_W {
        Some(380.0)
    } else if inner - GAP - 320.0 >= MAIN_MIN_W {
        Some(320.0)
    } else {
        None
    };
    let screen = state
        .screen
        .as_deref()
        .and_then(|n| app.screen_named(n))
        .cloned();
    let screen_px = screen
        .as_ref()
        .map_or(FALLBACK_SCREEN, |s| (s.width.max(1), s.height.max(1)));

    let mut apply = false;
    let mut reset = false;
    ui.horizontal_top(|ui| {
        ui.add_space(PAD);
        match side {
            Some(side_w) => {
                let main_w = inner - GAP - side_w;
                ui.allocate_ui_with_layout(vec2(main_w, 0.0), Layout::top_down(Align::Min), |ui| {
                    preview(app, ui, &state, &entry, screen.as_ref(), screen_px, main_w);
                });
                ui.add_space(GAP);
                ui.allocate_ui_with_layout(vec2(side_w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(side_w);
                    (apply, reset) = controls(app, ui, &mut state, &entry);
                });
            }
            None => {
                ui.allocate_ui_with_layout(vec2(inner, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(inner);
                    preview(app, ui, &state, &entry, screen.as_ref(), screen_px, inner);
                    ui.add_space(GAP);
                    (apply, reset) = controls(app, ui, &mut state, &entry);
                });
            }
        }
    });
    ui.add_space(36.0);

    if reset {
        state.look = ScreenConfig {
            wallpaper: state.spec.clone(),
            ..app.remote.config.default_screen.clone()
        };
        if !app.windows_input {
            state.keyboard = false;
        }
        state.params = entry
            .shader
            .iter()
            .flat_map(|s| s.params.iter().map(Param::default_value))
            .collect();
    }
    if apply && let Some(name) = state.screen.clone() {
        app.remote.send(Command::Edit(Edit::Customize {
            screen: name,
            look: state.look.clone(),
            keyboard: (!app.windows_input).then_some(state.keyboard),
            params: entry
                .shader
                .iter()
                .flat_map(|s| s.params.iter().cloned())
                .zip(state.params.iter().cloned())
                .collect(),
        }));
    }
    if back {
        app.tab = state.from;
    } else {
        app.customize = Some(state);
    }
}

/// `← LIBRARY / FIRE / CUSTOMIZE`. Returns whether "back" was clicked.
fn breadcrumb(ui: &mut Ui, state: &State, name: &str, width: f32) -> bool {
    let font = theme::mono(12.0);
    let sp = widgets::em(12.0, 0.06);
    let from = match state.from {
        Tab::Library => "\u{2190} LIBRARY",
        Tab::Screens => "\u{2190} SCREENS",
        Tab::Settings => "\u{2190} SETTINGS",
    };
    let (row, _) = ui.allocate_exact_size(vec2(width, 18.0), Sense::hover());
    let mut x = row.left() + PAD;
    let back = widgets::galley(ui, from, font.clone(), theme::TEXT_2, sp);
    let back_rect = Rect::from_min_size(pos2(x, row.top()), back.size());
    let response = ui
        .interact(
            back_rect,
            ui.scope_id().with("breadcrumb-back"),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, "Back"));
    let back_color = if response.hovered() {
        theme::TEXT
    } else {
        theme::TEXT_2
    };
    ui.painter()
        .galley_with_override_text_color(back_rect.min, back, back_color);
    widgets::focus_ring(ui, &response, back_rect, 4);
    x = back_rect.right() + 10.0;
    for (text, color) in [
        ("/", theme::TEXT_3),
        (&name.to_uppercase(), theme::TEXT),
        ("/", theme::TEXT_3),
        ("CUSTOMIZE", theme::TEXT_3),
    ] {
        let g = widgets::galley(ui, text, font.clone(), color, sp);
        let w = g.size().x;
        ui.painter().galley(pos2(x, row.top()), g, color);
        x += w + 10.0;
    }
    response.clicked()
}

fn preview(
    app: &mut App,
    ui: &mut Ui,
    state: &State,
    entry: &crate::remote::Entry,
    screen: Option<&asciimural_ipc::ScreenStatus>,
    (sw, sh): (u32, u32),
    width: f32,
) {
    let (well, _) = ui.allocate_exact_size(vec2(width, PREVIEW_H), Sense::hover());
    ui.painter().rect_filled(well, 10, theme::WELL);
    let inner = fit_rect(well, sw as f32, sh as f32);
    let radius = if (inner.width() - well.width()).abs() < 1.0
        && (inner.height() - well.height()).abs() < 1.0
    {
        10
    } else {
        2
    };
    app.previews.show(
        ui,
        "customize",
        inner,
        Subject {
            entry,
            look: &state.look,
            scale: Scale::Screen(sw, sh),
            params: &state.params,
        },
        radius,
    );
    ui.add_space(12.0);

    let name = screen
        .map_or("NO SCREEN", |s| s.name.as_str())
        .to_uppercase();
    let left = format!("LIVE PREVIEW \u{b7} {name} \u{b7} {sw}\u{d7}{sh}, SCALED");
    let (cols, rows) = cells(entry, &state.look, sw, sh);
    let rate = match entry.wallpaper.kind() {
        Kind::Static => "STILL".to_owned(),
        _ => format!("{} FPS", fps(state, entry).round()),
    };
    let right = format!("{cols} \u{d7} {rows} CELLS \u{b7} {rate}");
    let font = theme::mono(11.0);
    let sp = widgets::em(11.0, 0.06);
    let l = widgets::galley(ui, &left, font.clone(), theme::TEXT_3, sp);
    let r = widgets::galley(ui, &right, font, theme::TEXT_3, sp);
    let (row, _) = ui.allocate_exact_size(vec2(width, l.size().y), Sense::hover());
    ui.painter().galley(row.left_top(), l, theme::TEXT_3);
    let rw = r.size().x;
    ui.painter()
        .galley(pos2(row.right() - rw, row.top()), r, theme::TEXT_3);
}

/// The grid the wallpaper gets on a `w`×`h` screen.
fn cells(entry: &crate::remote::Entry, look: &ScreenConfig, w: u32, h: u32) -> (usize, usize) {
    match entry.wallpaper.art_size() {
        Some(size) if entry.wallpaper.kind() != Kind::Script => size,
        _ => {
            let metrics = asciimural_render_cpu::Font::bundled().cell_metrics();
            let p = Placement::covering(f32::from(look.character_size), w, h, metrics);
            (p.cols, p.rows)
        }
    }
}

fn fps(state: &State, entry: &crate::remote::Entry) -> f32 {
    state
        .look
        .fps
        .or(entry.wallpaper.fps())
        .unwrap_or(asciimural_core::asc::DEFAULT_FRAMES_FPS)
}

/// The right column. Returns (apply, reset).
fn controls(
    app: &mut App,
    ui: &mut Ui,
    state: &mut State,
    entry: &crate::remote::Entry,
) -> (bool, bool) {
    let accent = app.accent;
    let kind = entry.wallpaper.kind();
    let script = matches!(kind, Kind::Script | Kind::Shader);

    widgets::label(
        ui,
        &entry.name,
        theme::inter(30.0, Weight::ExtraBold),
        theme::TEXT,
    );
    ui.add_space(2.0);
    let description = entry
        .wallpaper
        .meta
        .description
        .clone()
        .unwrap_or_else(|| app::describe(&entry.wallpaper));
    widgets::paragraph(
        ui,
        &description,
        theme::inter(14.0, Weight::Regular),
        theme::TEXT_2,
    );
    ui.add_space(22.0);

    if let Some(shader) = &entry.shader
        && !shader.params.is_empty()
    {
        parameters::show(
            ui,
            &shader.params,
            &mut state.params,
            &mut state.expanded,
            accent,
        );
    }
    widgets::overline(ui, "Text", 11.0, theme::TEXT_3);
    ui.add_space(14.0);
    let (lo, hi) = (*CHARACTER_SIZES.start(), *CHARACTER_SIZES.end());
    if let Some(v) = widgets::slider(
        ui,
        "Character size",
        f32::from(state.look.character_size),
        f32::from(lo)..=f32::from(hi),
        "px",
        accent,
        script,
    ) {
        state.look.character_size = v as u8;
    }
    ui.add_space(14.0);
    let current = fps(state, entry).clamp(1.0, 60.0);
    if let Some(v) = widgets::slider(
        ui,
        "Frame rate",
        current,
        1.0..=60.0,
        "fps",
        accent,
        kind != Kind::Static,
    ) {
        state.look.fps = Some(v);
    }
    let note = match kind {
        Kind::Script | Kind::Shader => None,
        Kind::Frames => {
            Some("Character size applies to scripts and shaders; art is scaled to the screen.")
        }
        Kind::Static => Some("A still picture: art is scaled to the screen."),
    };
    if let Some(note) = note {
        ui.add_space(8.0);
        widgets::paragraph(ui, note, theme::inter(12.0, Weight::Regular), theme::TEXT_3);
    }
    ui.add_space(22.0);

    widgets::overline(ui, "Renderer", 11.0, theme::TEXT_3);
    ui.add_space(10.0);
    let inherited = app.remote.config.default_screen.renderer;
    let modes = [
        inherited,
        Some(RendererMode::Auto),
        Some(RendererMode::Gpu),
        Some(RendererMode::Cpu),
    ];
    if let Some(i) = widgets::segmented(
        ui,
        "Renderer",
        &["Inherit", "Auto", "GPU", "CPU"],
        modes.iter().position(|&mode| mode == state.look.renderer),
        SEGMENTS_CUSTOMIZE,
        Some(ui.available_width()),
        true,
    ) {
        state.look.renderer = modes[i];
    }
    ui.add_space(22.0);

    widgets::overline(ui, "Layout \u{b7} Color", 11.0, theme::TEXT_3);
    ui.add_space(10.0);
    let w = ui.available_width();
    let fit = match state.look.fit {
        Fit::Fill => 0,
        Fit::Fit => 1,
    };
    if let Some(i) = widgets::segmented(
        ui,
        "Layout",
        &["Fill", "Fit"],
        Some(fit),
        SEGMENTS_CUSTOMIZE,
        Some(w),
        !script,
    ) {
        state.look.fit = if i == 0 { Fit::Fill } else { Fit::Fit };
    }
    ui.add_space(10.0);
    let one = matches!(state.look.color, ColorChoice::Fixed(_));
    if let Some(i) = widgets::segmented(
        ui,
        "Character color",
        &["Wallpaper colors", "One color"],
        Some(usize::from(one)),
        SEGMENTS_CUSTOMIZE,
        Some(w),
        true,
    ) {
        state.look.color = if i == 0 {
            ColorChoice::Wallpaper
        } else {
            ColorChoice::Fixed(ONE_COLOR)
        };
    }
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        let label = widgets::galley(
            ui,
            "Background",
            theme::inter(13.0, Weight::Regular),
            theme::TEXT_2,
            0.0,
        );
        let (r, _) = ui.allocate_exact_size(vec2(92.0, 30.0), Sense::hover());
        let lh = label.size().y;
        ui.painter().galley(
            pos2(r.left(), r.center().y - lh / 2.0),
            label,
            theme::TEXT_2,
        );
        for (i, (name, color)) in BACKGROUNDS.into_iter().enumerate() {
            if i > 0 {
                ui.add_space(10.0);
            }
            let choice = color.map_or(ColorChoice::Wallpaper, ColorChoice::Fixed);
            let fill = theme::color(color.unwrap_or_else(|| entry.wallpaper.meta.bg()));
            let selected = state.look.background == choice;
            if widgets::swatch(ui, fill, selected, name, accent, true).clicked() {
                state.look.background = choice;
            }
        }
    });
    ui.add_space(22.0);

    widgets::overline(ui, "Effects \u{b7} Permissions", 11.0, theme::TEXT_3);
    ui.add_space(6.0);
    let fx = &mut state.look.effects;
    for (label, hint, on) in [
        (
            "Glow",
            "Brightens characters under the cursor",
            &mut fx.glow,
        ),
        ("Ripple", "Clicks send a shockwave", &mut fx.ripple),
        ("Lens", "Magnifies around the cursor", &mut fx.lens),
    ] {
        if widgets::switch_row(ui, label, hint, *on, accent, true, widgets::ROW_CUSTOMIZE).clicked()
        {
            *on = !*on;
        }
    }
    let reads_keys = entry.wallpaper.meta.input.contains(&Input::Keyboard);
    let hint = if app.windows_input {
        crate::app::WINDOWS_KEYBOARD_HINT
    } else if !reads_keys {
        "This wallpaper doesn't read keys"
    } else if app.remote.config.keyboard.enabled {
        "Only while the desktop itself is focused"
    } else {
        "Also turn on keyboard input in Settings. Only while the desktop itself is focused"
    };
    let keys_available = !app.windows_input && reads_keys;
    let on = state.keyboard && keys_available;
    if widgets::switch_row(
        ui,
        "Keyboard input",
        hint,
        on,
        accent,
        keys_available,
        widgets::ROW_CUSTOMIZE,
    )
    .clicked()
    {
        state.keyboard = !state.keyboard;
    }
    ui.add_space(22.0);

    let target = state.screen.clone();
    let label = match &target {
        Some(name) => format!("Apply to {name}"),
        None => "Apply".to_owned(),
    };
    let can_apply = target.is_some() && app.remote.is_up();
    let mut apply = false;
    let mut reset = false;
    ui.horizontal(|ui| {
        let reset_w = 90.0;
        let apply_w = ui.available_width() - reset_w - 10.0;
        apply = widgets::button(
            ui,
            &label,
            ButtonKind::Primary(accent),
            44.0,
            apply_w,
            can_apply,
        )
        .clicked();
        ui.add_space(10.0);
        reset = widgets::button(ui, "Reset", ButtonKind::Ghost, 44.0, reset_w, true).clicked();
    });
    (apply, reset)
}
