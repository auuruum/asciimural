//! Screens: the monitor arrangement, "<SCREEN> is showing <Wallpaper>",
//! and a strip of wallpapers to put on the selected screen.

use asciimural_ipc::{Request, ScreenStatus, WallpaperStatus};
use egui::text::{LayoutJob, TextFormat};
use egui::{Align, Align2, Rect, Sense, Ui, WidgetInfo, pos2, vec2};

use crate::app::{App, same_spec};
use crate::preview::{Scale, Subject};
use crate::remote::Command;
use crate::theme::{self, Weight};
use crate::widgets::{self, ButtonKind};

const PAD: f32 = 32.0;
const DIAGRAM_W: f32 = 811.0;
const DIAGRAM_H: f32 = 330.0;
/// Space between neighboring screens in the diagram.
const SCREEN_GAP: f32 = 10.0;
const LABEL_H: f32 = 26.0;
const STRIP_MIN_W: f32 = 176.0;
const STRIP_PREVIEW_H: f32 = 84.0;
const SCREEN_FONT: u8 = 7;
const STRIP_FONT: u8 = 6;

pub fn show(app: &mut App, ui: &mut Ui) {
    let width = ui.available_width();
    ui.add_space(24.0);
    diagram(app, ui, width);
    if let Some(s) = app.screen.as_deref().and_then(|n| app.screen_named(n))
        && let Some(message) = warning(s, &app.showing(s))
    {
        ui.add_space(12.0);
        ui.horizontal_top(|ui| {
            ui.add_space(PAD);
            ui.allocate_ui_with_layout(
                vec2(width - 2.0 * PAD, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(format!("{}: {message}", s.name))
                                .font(theme::inter(13.0, Weight::Regular))
                                .color(theme::ERROR),
                        )
                        .wrap(),
                    );
                    if let Some(remedy) = warning_remedy(s, &app.showing(s)) {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(remedy)
                                    .font(theme::inter(13.0, Weight::Regular))
                                    .color(theme::TEXT_2),
                            )
                            .wrap(),
                        );
                    }
                },
            );
        });
    }
    ui.add_space(28.0);
    sentence(app, ui, width);
    ui.add_space(18.0);
    strip(app, ui, width);
    ui.add_space(36.0);
}

/// Each screen's rectangle in desktop coordinates: the compositor's
/// layout when known, otherwise side by side.
fn arrangement(screens: &[ScreenStatus]) -> Vec<Rect> {
    let mut x = 0.0;
    screens
        .iter()
        .map(|s| match s.area {
            Some(a) => Rect::from_min_size(
                pos2(a.x as f32, a.y as f32),
                vec2(a.width as f32, a.height as f32),
            ),
            None => {
                let r = Rect::from_min_size(pos2(x, 0.0), vec2(s.width as f32, s.height as f32));
                x += s.width as f32;
                r
            }
        })
        .collect()
}

fn matching_status<'a>(screen: &'a ScreenStatus, spec: &str) -> Option<&'a WallpaperStatus> {
    screen
        .wallpaper
        .as_ref()
        .filter(|w| same_spec(&w.selection, spec))
}

fn warning<'a>(screen: &'a ScreenStatus, spec: &str) -> Option<&'a str> {
    if let Some(reason) = &screen.assignment_warning {
        return Some(reason);
    }
    matching_status(screen, spec)?
        .warning
        .as_deref()
        .or_else(|| screen.heavy.as_ref().map(|h| h.detail.as_str()))
}

fn warning_remedy(screen: &ScreenStatus, spec: &str) -> Option<&'static str> {
    use asciimural_ipc::HeavyReason::*;
    if screen.assignment_warning.is_some() {
        return None; // The display identification warning gives its own next step.
    }
    let status = matching_status(screen, spec)?;
    if status.error {
        return Some(
            "Choose another wallpaper for this screen, or check its source and renderer settings.",
        );
    }
    if status.warning.is_some() {
        return None; // Reload and budget diagnostics include their own remedy.
    }
    Some(match screen.heavy.as_ref()?.reason {
        SoftwareNoGpu => "Check the GPU in Settings or choose a lighter wallpaper for this screen.",
        SoftwareChosen => "Choose Auto in Customize to let this wallpaper use the GPU.",
        SlowShader => "Lower the frame rate in Customize or choose a lighter wallpaper.",
        Busy => "In Customize, lower the frame rate or increase the character size.",
    })
}

fn diagram(app: &mut App, ui: &mut Ui, width: f32) {
    let screens = app.remote.status.screens.clone();
    let panel_h = 36.0 + DIAGRAM_H + 18.0 + 14.0 + 28.0;
    let (outer, _) = ui.allocate_exact_size(vec2(width, panel_h), Sense::hover());
    let panel = Rect::from_min_max(
        pos2(outer.left() + PAD, outer.top()),
        pos2(outer.right() - PAD, outer.bottom()),
    );
    ui.painter().rect_filled(panel, 10, theme::WELL);
    let caption = widgets::galley(
        ui,
        if screens.is_empty() {
            ""
        } else {
            "ARRANGED AS IN YOUR COMPOSITOR \u{b7} CLICK A SCREEN"
        },
        theme::mono(11.0),
        theme::TEXT_3,
        widgets::em(11.0, 0.08),
    );
    widgets::paint(
        ui.painter(),
        pos2(panel.center().x, panel.bottom() - 28.0),
        Align2::CENTER_BOTTOM,
        caption,
    );

    let area_w = DIAGRAM_W.min(panel.width() - 48.0);
    let area = Rect::from_center_size(
        pos2(panel.center().x, panel.top() + 36.0 + DIAGRAM_H / 2.0),
        vec2(area_w, DIAGRAM_H),
    );
    if screens.is_empty() {
        let message = if app.remote.is_up() {
            app.remote
                .status
                .desktop_error
                .as_deref()
                .unwrap_or("No screens connected")
        } else {
            "Start the daemon to see your screens"
        };
        let g = widgets::wrapped(
            ui,
            message,
            theme::inter(14.0, Weight::Regular),
            theme::TEXT_3,
            area.width(),
        );
        widgets::paint(ui.painter(), area.center(), Align2::CENTER_CENTER, g);
        return;
    }

    let rects = arrangement(&screens);
    let bounds = rects.iter().fold(Rect::NOTHING, |b, r| b.union(*r));
    let scale = (area.width() / bounds.width()).min((area.height() - LABEL_H) / bounds.height());
    let size = bounds.size() * scale;
    let origin = pos2(
        area.center().x - size.x / 2.0,
        area.top() + (area.height() - LABEL_H - size.y) / 2.0,
    );
    let mut picked = None;
    for (s, r) in screens.iter().zip(rects) {
        let r = Rect::from_min_max(
            origin + (r.min - bounds.min) * scale,
            origin + (r.max - bounds.min) * scale,
        )
        .shrink(SCREEN_GAP / 2.0);
        let selected = app.screen.as_deref() == Some(s.name.as_str());
        let spec = app.showing(s);
        // A dark wallpaper would vanish into the well; show the screen's edge.
        ui.painter().rect_stroke(
            r,
            6,
            egui::Stroke::new(1.0, theme::BORDER),
            egui::StrokeKind::Outside,
        );
        if let Some(entry) = app.entry(&spec).cloned() {
            let mut look = app.remote.look(s);
            look.character_size = SCREEN_FONT;
            let params = entry.params_as(&app.remote.config, &spec);
            app.previews.show(
                ui,
                &format!("screen:{}", s.name),
                r,
                Subject {
                    entry: &entry,
                    look: &look,
                    scale: Scale::Own,
                    params: &params,
                },
                6,
            );
            if selected {
                widgets::selection_ring(ui.painter(), r, 6.0, 4.0, entry.accent);
            }
        } else {
            ui.painter().rect_filled(r, 6, theme::SURFACE_2);
            if selected {
                widgets::selection_ring(ui.painter(), r, 6.0, 4.0, app.accent);
            }
        }
        let id = ui.scope_id().with(("screen", s.id));
        let response = ui
            .interact(r, id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| WidgetInfo::selected(egui::Role::Button, true, selected, &s.name));
        widgets::focus_ring(ui, &response, r.expand(4.0), 8);
        if response.clicked() {
            picked = Some(s.name.clone());
        }
        if warning(s, &spec).is_some() {
            let word = if s.heavy.is_some() {
                "HEAVY"
            } else {
                "WARNING"
            };
            let g = widgets::galley(ui, word, theme::mono(11.0), theme::ERROR, 0.0);
            widgets::paint(
                ui.painter(),
                pos2(r.right(), r.bottom() + 12.0),
                Align2::RIGHT_TOP,
                g,
            );
        }
        let color = if selected { theme::TEXT } else { theme::TEXT_3 };
        let label = widgets::galley(
            ui,
            &s.name,
            theme::mono(11.0),
            color,
            widgets::em(11.0, 0.04),
        );
        ui.painter()
            .galley(pos2(r.left(), r.bottom() + 12.0), label, color);
    }
    if picked.is_some() {
        app.screen = picked;
    }
}

/// "1920×1080 · 60 HZ · PORTRAIT"
fn spec_line(s: &ScreenStatus) -> String {
    let mut parts = vec![format!("{}\u{d7}{}", s.width, s.height)];
    if let Some(mhz) = s.refresh_mhz {
        parts.push(format!("{} HZ", (f64::from(mhz) / 1000.0).round()));
    }
    if s.height > s.width {
        parts.push("PORTRAIT".into());
    }
    parts.join(" \u{b7} ")
}

fn presentation(status: Option<&WallpaperStatus>) -> &'static str {
    match status {
        Some(w) if w.error => "can't show",
        Some(_) => "is showing",
        None => "will show",
    }
}

fn sentence(app: &mut App, ui: &mut Ui, width: f32) {
    let Some(screen) = app
        .screen
        .as_deref()
        .and_then(|n| app.screen_named(n))
        .cloned()
    else {
        return;
    };
    let spec = app.showing(&screen);
    let entry = app.entry(&spec).cloned();
    let status = matching_status(&screen, &spec);
    let wallpaper_name = entry
        .as_ref()
        .map(|e| e.name.clone())
        .or_else(|| status.filter(|w| !w.error).map(|w| w.name.clone()))
        .unwrap_or_else(|| spec.clone());

    let buttons_w = 200.0 + 10.0 + 130.0;
    let text_w = (width - PAD * 2.0 - buttons_w - 20.0).max(320.0);
    let over = widgets::galley(
        ui,
        &spec_line(&screen),
        theme::mono(12.0),
        theme::TEXT_2,
        widgets::em(12.0, 0.08),
    );
    let mut job = LayoutJob::default();
    let big = theme::inter(32.0, Weight::ExtraBold);
    let spacing = widgets::em(32.0, -0.02);
    let fmt = |font, color, spacing| TextFormat {
        font_id: font,
        color,
        extra_letter_spacing: spacing,
        valign: Align::BOTTOM,
        ..Default::default()
    };
    job.append(&screen.name, 0.0, fmt(big.clone(), theme::TEXT, spacing));
    job.append(
        presentation(status),
        10.0,
        fmt(theme::inter(20.0, Weight::Medium), theme::TEXT_3, 0.0),
    );
    job.append(&wallpaper_name, 10.0, fmt(big, app.accent, spacing));
    job.wrap.max_width = text_w;
    let title = ui.fonts_mut(|f| f.layout_job(job));

    let block_h = over.size().y + 4.0 + title.size().y;
    let (row, _) = ui.allocate_exact_size(vec2(width, block_h.max(44.0)), Sense::hover());
    let left = pos2(row.left() + PAD, row.bottom() - block_h);
    let oh = over.size().y;
    ui.painter().galley(left, over, theme::TEXT_2);
    ui.painter()
        .galley(left + vec2(0.0, oh + 4.0), title, theme::TEXT);

    let buttons = Rect::from_min_max(
        pos2(row.left() + PAD, row.bottom() - 44.0),
        pos2(row.right() - PAD, row.bottom()),
    );
    let up = app.remote.is_up();
    let (all, customize) = ui
        .scope_builder(
            egui::UiBuilder::new()
                .max_rect(buttons)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
            |ui| {
                let customize = widgets::button(
                    ui,
                    "Customize",
                    ButtonKind::Primary(app.accent),
                    44.0,
                    0.0,
                    entry.is_some() && screen.assignment_warning.is_none(),
                );
                ui.add_space(10.0);
                let all =
                    widgets::button(ui, "Use on all screens", ButtonKind::Ghost, 44.0, 0.0, up);
                (all.clicked(), customize.clicked())
            },
        )
        .inner;
    if all {
        app.remote.send(Command::Request(Request::Set {
            wallpaper: spec.clone(),
            screen: None,
            checked: None,
        }));
    }
    if customize {
        app.open_customize(&spec, Some(screen.name.clone()));
    }
}

fn strip(app: &mut App, ui: &mut Ui, width: f32) {
    let Some(screen) = app
        .screen
        .as_deref()
        .and_then(|n| app.screen_named(n))
        .cloned()
    else {
        return;
    };
    let showing = app.showing(&screen);
    let entries = app.remote.library.clone();
    let inner = width - PAD * 2.0;
    let (gap_x, gap_y) = (12.0, 16.0);
    let cols = (((inner + gap_x) / (STRIP_MIN_W + gap_x)).floor() as usize).max(1);
    let tile_w = (inner - gap_x * (cols - 1) as f32) / cols as f32;
    let tile_h = STRIP_PREVIEW_H + 8.0 + 18.0;
    let rows = entries.len().div_ceil(cols);
    let height = rows as f32 * tile_h + rows.saturating_sub(1) as f32 * gap_y;
    let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let up = app.remote.is_up() && screen.assignment_warning.is_none();
    for (i, entry) in entries.iter().enumerate() {
        let (c, r) = (i % cols, i / cols);
        let min = pos2(
            area.left() + PAD + c as f32 * (tile_w + gap_x),
            area.top() + r as f32 * (tile_h + gap_y),
        );
        let tile = Rect::from_min_size(min, vec2(tile_w, tile_h));
        let preview = Rect::from_min_size(min, vec2(tile_w, STRIP_PREVIEW_H));
        let look = app.gallery_look(&entry.spec, STRIP_FONT);
        let params = entry.params(&app.remote.config);
        app.previews.show(
            ui,
            &format!("strip:{}", entry.spec),
            preview,
            Subject {
                entry,
                look: &look,
                scale: Scale::Own,
                params: &params,
            },
            6,
        );
        let on_this = same_spec(&entry.spec, &showing);
        let id = ui.scope_id().with(("strip", &entry.spec));
        let sense = if up { Sense::click() } else { Sense::hover() };
        let response = ui.interact(tile, id, sense);
        let response = if up {
            response.on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            response
        };
        let label = format!("Show {} on {}", entry.name, screen.name);
        response.widget_info(|| WidgetInfo::selected(egui::Role::Button, up, on_this, &label));
        if on_this {
            widgets::selection_ring(ui.painter(), preview, 6.0, 3.0, entry.accent);
        }
        widgets::focus_ring(ui, &response, tile, 6);
        if response.clicked() && !on_this {
            app.remote.send(Command::Request(Request::Set {
                wallpaper: entry.spec.clone(),
                screen: Some(screen.name.clone()),
                checked: None,
            }));
        }
        let name_color = if response.hovered() {
            theme::TEXT_HOVER
        } else {
            theme::TEXT
        };
        let name = widgets::galley(
            ui,
            &entry.name,
            theme::inter(13.0, Weight::SemiBold),
            name_color,
            0.0,
        );
        let users = app.screens_showing(&entry.spec);
        let names = users.join(" ");
        let mut where_ = widgets::galley(ui, &names, theme::mono(10.0), theme::TEXT_3, 0.0);
        if !users.is_empty() && name.size().x + where_.size().x + 14.0 > tile.width() {
            response.on_hover_text(names);
            let count = if users.len() == 1 {
                "1 screen".into()
            } else {
                format!("{} screens", users.len())
            };
            where_ = widgets::galley(ui, &count, theme::mono(10.0), theme::TEXT_3, 0.0);
        }
        let y = preview.bottom() + 8.0;
        let ww = where_.size().x;
        let p = ui.painter();
        p.with_clip_rect(Rect::from_min_max(
            pos2(tile.left() + 2.0, y),
            pos2(tile.right() - ww - 10.0, tile.bottom()),
        ))
        .galley(pos2(tile.left() + 2.0, y), name.clone(), name_color);
        let base = y + name.size().y * 0.8;
        p.galley(
            pos2(tile.right() - 2.0 - ww, base - where_.size().y * 0.8),
            where_,
            theme::TEXT_3,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_shader_is_not_a_presented_frame() {
        let mut status = WallpaperStatus {
            selection: "plasma.asc".into(),
            name: "Error".into(),
            kind: None,
            error: true,
            warning: Some("shader failed".into()),
        };
        assert_eq!(presentation(None), "will show");
        assert_eq!(presentation(Some(&status)), "can't show");
        // A warning alone can mean the last good revision is running.
        status.error = false;
        assert_eq!(presentation(Some(&status)), "is showing");
    }
}
