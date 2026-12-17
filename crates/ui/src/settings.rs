//! Settings: a centered column of sections. Every change goes to the
//! daemon at once; there is no Save button.

use asciimural_core::config::{MouseMode, RendererMode};
use egui::{Align, Layout, Rect, Sense, Stroke, Ui, pos2, vec2};

use crate::app::App;
use crate::edit::Edit;
use crate::remote::{Command, Link};
use crate::theme::{self, Weight};
use crate::widgets::{self, ButtonKind, SEGMENTS_SETTINGS};

mod diagnostics;
mod gpu;
mod resources;

pub(crate) use diagnostics::Diagnostics;

const MAX_W: f32 = 780.0;
const FPS_CAPS: [u32; 4] = [30, 60, 120, 144];

enum Control {
    Switch(bool),
    Segments(&'static [&'static str], Option<usize>),
    Path(String),
    /// Opens a choice list under its row.
    Choices(gpu::Choices),
}

struct Row {
    label: &'static str,
    hint: String,
    control: Control,
    enabled: bool,
}

pub fn show(app: &mut App, ui: &mut Ui) {
    app.remote.refresh_resources(ui.ctx());
    let full = ui.available_width();
    let w = (full - 48.0).min(MAX_W - 48.0);
    let x = (full - w) / 2.0;
    ui.add_space(36.0);
    ui.horizontal_top(|ui| {
        ui.add_space(x);
        ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(w);
            column(app, ui);
        });
    });
    ui.add_space(48.0);
}

fn column(app: &mut App, ui: &mut Ui) {
    ui.horizontal(|ui| {
        widgets::label(
            ui,
            "Settings",
            theme::inter(32.0, Weight::ExtraBold),
            theme::TEXT,
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            app.diagnostics.run_button(ui);
        });
    });
    ui.add_space(6.0);
    widgets::paragraph(
        ui,
        "Changes apply instantly. The daemon never restarts.",
        theme::inter(14.0, Weight::Regular),
        theme::TEXT_2,
    );
    let up = app.remote.is_up();
    let problem = if let Some(e) = &app.remote.disk_error {
        Some(format!(
            "config.toml has a mistake, so the last good settings are in use. Fix it to change settings here: {e}"
        ))
    } else if let Link::Down(_) = app.remote.link {
        Some("The daemon isn't running. Start it to change settings.".to_owned())
    } else {
        None
    };
    if let Some(p) = &problem {
        ui.add_space(10.0);
        let color = if app.remote.disk_error.is_some() {
            theme::ERROR
        } else {
            theme::TEXT_3
        };
        widgets::paragraph(ui, p, theme::inter(13.0, Weight::Regular), color);
    }
    app.diagnostics.show(ui, app.accent);
    let editable = up && app.remote.disk_error.is_none();
    let c = app.remote.config.clone();

    let renderer = match c.renderer {
        RendererMode::Auto => 0,
        RendererMode::Gpu => 1,
        RendererMode::Cpu => 2,
    };
    let renderer_hint = [
        "GPU first for shaders; moves other busy screens to the GPU",
        "Vulkan, Metal or DirectX. Errors if unavailable",
        "Shaders need a software adapter (unavailable on macOS)",
    ][renderer];
    let mouse = match c.mouse {
        MouseMode::Desktop => 0,
        MouseMode::Everywhere => 1,
        MouseMode::Off => 2,
    };
    let mouse_hint = if app.windows_input {
        [
            "Motion, clicks and scroll on bare desktop only",
            "Also follows motion over apps; never sends their clicks or scroll",
            "Stops wallpaper mouse input; the desktop remains interactive",
        ][mouse]
    } else {
        [
            "Effects react while the cursor is over bare desktop",
            "Also reacts over windows, where the platform allows",
            "Clicks pass through to desktop widgets below",
        ][mouse]
    };
    let login_hint = app
        .autostart_hint
        .unwrap_or("Runs the wallpaper daemon when you sign in");
    let config_path = app.config_path.clone();

    let sections: [(&str, Vec<Row>); 4] = [
        (
            "Playback",
            vec![
                Row {
                    label: "Pause behind fullscreen apps",
                    hint: "Stops drawing when a game or video covers the screen".into(),
                    control: Control::Switch(c.playback.pause_behind_fullscreen),
                    enabled: editable,
                },
                Row {
                    label: "Save battery",
                    hint: "Drops to 10 fps when unplugged".into(),
                    control: Control::Switch(c.playback.save_battery),
                    enabled: editable,
                },
                Row {
                    label: "Frame rate cap",
                    hint: "Upper limit for every screen".into(),
                    control: Control::Segments(
                        &["30", "60", "120", "144"],
                        FPS_CAPS.iter().position(|&f| f == c.playback.fps_cap),
                    ),
                    enabled: editable,
                },
            ],
        ),
        (
            "Rendering",
            vec![
                Row {
                    label: "Renderer",
                    hint: renderer_hint.into(),
                    control: Control::Segments(&["Auto", "GPU", "CPU"], Some(renderer)),
                    enabled: editable,
                },
                gpu::row(app, editable),
            ],
        ),
        (
            "Mouse \u{b7} Keyboard",
            vec![
                Row {
                    label: "Mouse reacts",
                    hint: mouse_hint.into(),
                    control: Control::Segments(&["Desktop", "Everywhere", "Off"], Some(mouse)),
                    enabled: editable,
                },
                Row {
                    label: "Allow keyboard input",
                    hint: if app.windows_input {
                        crate::app::WINDOWS_KEYBOARD_HINT
                    } else {
                        "Wallpapers that ask can read keys only while the desktop itself is focused. Off by default."
                    }.into(),
                    control: Control::Switch(!app.windows_input && c.keyboard.enabled),
                    enabled: editable && !app.windows_input,
                },
            ],
        ),
        (
            "System",
            vec![
                Row {
                    label: "Start at login",
                    hint: login_hint.into(),
                    control: Control::Switch(app.autostart),
                    enabled: app.autostart_supported,
                },
                Row {
                    label: "Terminal command",
                    hint: app.terminal_hint.clone(),
                    control: Control::Switch(app.terminal),
                    enabled: app.terminal_changeable,
                },
                Row {
                    label: "Tray icon",
                    hint: "Pause, next and settings from the tray".into(),
                    control: Control::Switch(c.system.tray),
                    enabled: editable,
                },
                Row {
                    label: "Config file",
                    hint: "Plain TOML, safe to edit by hand".into(),
                    control: Control::Path(config_path),
                    enabled: true,
                },
            ],
        ),
    ];

    for (title, rows) in sections {
        ui.add_space(28.0);
        widgets::overline(ui, title, 11.0, theme::TEXT_3);
        ui.add_space(8.0);
        if title == "System" {
            let errors = [
                app.autostart_error
                    .as_ref()
                    .or(app.autostart_change_error.as_ref()),
                app.terminal_error
                    .as_ref()
                    .or(app.terminal_change_error.as_ref()),
            ];
            for error in errors.into_iter().flatten() {
                let response = widgets::paragraph(
                    ui,
                    error,
                    theme::inter(13.0, Weight::Regular),
                    theme::ERROR,
                );
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, error));
                ui.add_space(8.0);
            }
        }
        let picked = card(ui, &rows, app.accent);
        if title == "Rendering" {
            resources::show(ui, &app.remote);
        }
        if let Some((label, value)) = picked {
            change(app, label, value);
        }
    }
}

/// What a row reported: a flipped switch (`None`) or a picked segment.
type Picked = (&'static str, Option<usize>);

fn card(ui: &mut Ui, rows: &[Row], accent: egui::Color32) -> Option<Picked> {
    let width = ui.available_width();
    let pad_x = 20.0;
    let top = ui.cursor().top();
    // Paint the card behind its rows once their height is known.
    let background = ui.painter().add(egui::Shape::Noop);
    let mut picked = None;
    let mut lines = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        if i > 0 {
            lines.push(ui.cursor().top());
        }
        ui.horizontal_top(|ui| {
            ui.add_space(pad_x);
            ui.allocate_ui_with_layout(
                vec2(width - pad_x * 2.0, 0.0),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(width - pad_x * 2.0);
                    if let Some(p) = row_ui(ui, row, accent) {
                        picked = Some(p);
                    }
                    if let Control::Choices(choices) = &row.control
                        && let Some(i) = choices.under(ui, row)
                    {
                        picked = Some((row.label, Some(i)));
                    }
                },
            );
        });
    }
    let bottom = ui.cursor().top();
    let rect = Rect::from_min_max(
        pos2(ui.max_rect().left(), top),
        pos2(ui.max_rect().left() + width, bottom),
    );
    ui.painter().set(
        background,
        egui::Shape::rect_filled(rect, 10, theme::SURFACE_1),
    );
    ui.painter().rect_stroke(
        rect,
        10,
        Stroke::new(1.0, theme::HAIRLINE),
        egui::StrokeKind::Inside,
    );
    for y in lines {
        ui.painter().hline(
            (rect.left() + pad_x)..=(rect.right() - pad_x),
            y,
            Stroke::new(1.0, theme::HAIRLINE),
        );
    }
    picked
}

fn row_ui(ui: &mut Ui, row: &Row, accent: egui::Color32) -> Option<Picked> {
    const PAD_Y: f32 = 14.0;
    if let Control::Switch(on) = row.control {
        ui.add_space(PAD_Y - 9.0);
        let r = widgets::switch_row(
            ui,
            row.label,
            &row.hint,
            on,
            accent,
            row.enabled,
            widgets::ROW_SETTINGS,
        );
        ui.add_space(PAD_Y - 9.0);
        return r.clicked().then_some((row.label, None));
    }
    let width = ui.available_width();
    let control_w = match &row.control {
        Control::Segments(opts, _) => {
            let font = theme::inter(13.0, Weight::Medium);
            opts.iter()
                .map(|o| {
                    widgets::galley(ui, o, font.clone(), theme::TEXT, 0.0)
                        .size()
                        .x
                        + 28.0
                })
                .sum::<f32>()
                + 4.0 * (opts.len() as f32 - 1.0)
                + 8.0
        }
        Control::Path(p) => {
            widgets::galley(ui, p, theme::mono(12.0), theme::TEXT, 0.0)
                .size()
                .x
                + 12.0
                + 120.0
        }
        Control::Choices(c) => {
            let font = theme::inter(13.0, Weight::Medium);
            let g = widgets::galley(ui, &c.title(), font, theme::TEXT, 0.0);
            g.size().x + 36.0
        }
        Control::Switch(_) => 44.0,
    };
    // The control wraps under the text when the row is narrow.
    let text_w = width - control_w - 20.0;
    let beside = text_w >= 260.0;
    let text_w = if beside { text_w } else { width };
    let title = widgets::wrapped(
        ui,
        row.label,
        theme::inter(14.0, Weight::Medium),
        theme::TEXT,
        text_w,
    );
    let hint = widgets::wrapped(
        ui,
        &row.hint,
        theme::inter(13.0, Weight::Regular),
        theme::TEXT_3,
        text_w,
    );
    let text_h = title.size().y + 3.0 + hint.size().y;
    let control_h = 42.0;
    let height = if beside {
        text_h.max(control_h)
    } else {
        text_h + 12.0 + control_h
    };
    ui.add_space(PAD_Y);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let text_top = if beside {
        rect.center().y - text_h / 2.0
    } else {
        rect.top()
    };
    let th = title.size().y;
    let color = |c| if row.enabled { c } else { theme::TEXT_DISABLED };
    ui.painter().galley_with_override_text_color(
        pos2(rect.left(), text_top),
        title,
        color(theme::TEXT),
    );
    ui.painter().galley_with_override_text_color(
        pos2(rect.left(), text_top + th + 3.0),
        hint,
        color(theme::TEXT_3),
    );
    let control_rect = if beside {
        Rect::from_min_max(
            pos2(rect.right() - control_w, rect.center().y - control_h / 2.0),
            pos2(rect.right(), rect.center().y + control_h / 2.0),
        )
    } else {
        Rect::from_min_max(
            pos2(rect.left(), rect.bottom() - control_h),
            rect.right_bottom(),
        )
    };
    let layout = if beside {
        Layout::right_to_left(Align::Center)
    } else {
        Layout::left_to_right(Align::Center)
    };
    let picked = ui
        .scope_builder(
            egui::UiBuilder::new().max_rect(control_rect).layout(layout),
            |ui| match &row.control {
                Control::Segments(opts, selected) => widgets::segmented(
                    ui,
                    row.label,
                    opts,
                    *selected,
                    SEGMENTS_SETTINGS,
                    None,
                    row.enabled,
                )
                .map(|i| (row.label, Some(i))),
                Control::Path(path) => {
                    let mut out = None;
                    if beside {
                        if widgets::button(ui, "Open folder", ButtonKind::Ghost, 34.0, 0.0, true)
                            .clicked()
                        {
                            out = Some((row.label, None));
                        }
                        ui.add_space(12.0);
                        widgets::label(ui, path, theme::mono(12.0), theme::TEXT_2);
                    } else {
                        widgets::label(ui, path, theme::mono(12.0), theme::TEXT_2);
                        ui.add_space(12.0);
                        if widgets::button(ui, "Open folder", ButtonKind::Ghost, 34.0, 0.0, true)
                            .clicked()
                        {
                            out = Some((row.label, None));
                        }
                    }
                    out
                }
                Control::Choices(c) => {
                    let title = c.title();
                    let r = widgets::button(ui, &title, ButtonKind::Ghost, 34.0, 0.0, row.enabled);
                    r.widget_info(|| {
                        let label = format!("{}: {}", row.label, c.current());
                        egui::WidgetInfo::labeled(egui::Role::Button, row.enabled, label)
                    });
                    r.clicked().then_some((row.label, None))
                }
                Control::Switch(_) => None,
            },
        )
        .inner;
    ui.add_space(PAD_Y);
    picked
}

fn change(app: &mut App, label: &str, value: Option<usize>) {
    let c = &app.remote.config;
    let edit = match (label, value) {
        ("Pause behind fullscreen apps", _) => {
            Edit::PauseBehindFullscreen(!c.playback.pause_behind_fullscreen)
        }
        ("Save battery", _) => Edit::SaveBattery(!c.playback.save_battery),
        ("Frame rate cap", Some(i)) => Edit::FpsCap(FPS_CAPS[i]),
        ("Renderer", Some(i)) => {
            Edit::Renderer([RendererMode::Auto, RendererMode::Gpu, RendererMode::Cpu][i])
        }
        ("GPU", None) => {
            app.gpu_open = !app.gpu_open;
            return;
        }
        ("GPU", Some(i)) => {
            app.gpu_open = false;
            let Some(gpu) = gpu::Choices::of(app).pick(i) else {
                return;
            };
            Edit::Gpu(gpu)
        }
        ("Mouse reacts", Some(i)) => {
            Edit::Mouse([MouseMode::Desktop, MouseMode::Everywhere, MouseMode::Off][i])
        }
        ("Allow keyboard input", _) => Edit::KeyboardEnabled(!c.keyboard.enabled),
        ("Tray icon", _) => Edit::Tray(!c.system.tray),
        ("Start at login", _) if app.autostart_supported => {
            // Fixed/offscreen apps have no native profile to mutate.
            if app.remote.profile.is_none() {
                return;
            }
            let on = !app.autostart;
            let result = crate::autostart::set(on);
            #[cfg(windows)]
            app.refresh_login();
            match result {
                Ok(()) => {
                    app.autostart = crate::autostart::enabled();
                    app.autostart_change_error = None;
                }
                Err(e) => app.autostart_change_error = Some(e),
            }
            return;
        }
        ("Terminal command", _) if app.terminal_changeable => {
            app.set_terminal(!app.terminal);
            return;
        }
        ("Config file", _) => {
            if let Some(profile) = &app.remote.profile
                && let Err(e) = open_config_folder(profile.config())
            {
                app.remote.notice = Some(e);
            }
            return;
        }
        _ => return,
    };
    app.remote.send(Command::Edit(edit));
}

fn open_config_folder(path: &std::path::Path) -> Result<(), String> {
    let dir = path.parent().ok_or("no config folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let opener = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut child = asciimural_platform::process::without_console(
        std::process::Command::new(opener)
            .arg(dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null()),
    )
    .spawn()
    .map_err(|e| format!("{opener}: {e}"))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}
