//! Library: the hero, then "Library" with filter pills, then the tiles.

use asciimural_ipc::Request;
use egui::{Align2, Color32, Key, Mesh, Rect, Sense, Shape, Ui, WidgetInfo, pos2, vec2};

use crate::app::{self, App, Filter};
use crate::preview::{Scale, Subject};
use crate::remote::Command;
use crate::theme::{self, Weight};
use crate::widgets::{self, ButtonKind};

const PAD: f32 = 32.0;
const HERO_H: f32 = 330.0;
const TILE_MIN_W: f32 = 300.0;
const TILE_PREVIEW_H: f32 = 150.0;
const GAP_X: f32 = 16.0;
const GAP_Y: f32 = 20.0;
/// Script character size in the hero and tiles (`docs/design.md`).
const HERO_FONT: u8 = 10;
const TILE_FONT: u8 = 8;

pub fn show(app: &mut App, ui: &mut Ui) {
    let width = ui.available_width();
    ui.add_space(24.0);
    hero(app, ui, width);
    ui.add_space(28.0);
    title_row(app, ui, width);
    ui.add_space(14.0);
    grid(app, ui, width);
    ui.add_space(36.0);
}

fn hero(app: &mut App, ui: &mut Ui, width: f32) {
    let (outer, _) = ui.allocate_exact_size(vec2(width, HERO_H), Sense::hover());
    let rect = Rect::from_min_max(
        pos2(outer.left() + PAD, outer.top()),
        pos2(outer.right() - PAD, outer.bottom()),
    );
    ui.painter().rect_filled(rect, 10, theme::WELL);
    let selected = app.selected.clone().unwrap_or_default();
    let Some(entry) = app.entry(&selected).cloned() else {
        let g = widgets::galley(
            ui,
            "Loading wallpapers",
            theme::inter(14.0, Weight::Regular),
            theme::TEXT_3,
            0.0,
        );
        widgets::paint(ui.painter(), rect.center(), Align2::CENTER_CENTER, g);
        return;
    };
    let look = app.gallery_look(&selected, HERO_FONT);
    let params = entry.params_as(&app.remote.config, &selected);
    app.previews.show(
        ui,
        "hero",
        rect,
        Subject {
            entry: &entry,
            look: &look,
            scale: Scale::Own,
            params: &params,
        },
        10,
    );

    // Text and buttons sit on a black scrim at the bottom.
    let screens = app.screens_showing(&selected);
    let over = if screens.is_empty() {
        "NOT ON ANY SCREEN".to_owned()
    } else {
        format!("NOW ON {}", screens.join(" + ").to_uppercase())
    };
    let over = widgets::galley(
        ui,
        &over,
        theme::mono(12.0),
        theme::TEXT_2,
        widgets::em(12.0, 0.08),
    );
    let title = widgets::galley(
        ui,
        &entry.name,
        theme::inter(44.0, Weight::ExtraBold),
        theme::TEXT,
        widgets::em(44.0, -0.02),
    );
    let meta = widgets::galley(
        ui,
        &app::describe(&entry.wallpaper),
        theme::inter(14.0, Weight::Regular),
        theme::TEXT_2,
        0.0,
    );
    let text_h = over.size().y + 4.0 + title.size().y + 4.0 + meta.size().y;
    let scrim_top = rect.bottom() - 24.0 - text_h - 72.0;
    scrim(
        ui,
        Rect::from_min_max(pos2(rect.left(), scrim_top), rect.right_bottom()),
    );

    let p = ui.painter().with_clip_rect(rect);
    let mut y = rect.bottom() - 24.0 - text_h;
    let x = rect.left() + 28.0;
    let h = over.size().y;
    p.galley(pos2(x, y), over, theme::TEXT_2);
    y += h + 4.0;
    let h = title.size().y;
    p.galley(pos2(x, y), title, theme::TEXT);
    y += h + 4.0;
    p.galley(pos2(x, y), meta, theme::TEXT_2);

    // Buttons, right-aligned on the bottom line.
    let buttons = Rect::from_min_max(
        pos2(rect.left() + 28.0, rect.bottom() - 24.0 - 44.0),
        pos2(rect.right() - 28.0, rect.bottom() - 24.0),
    );
    let up = app.remote.is_up();
    let (set, customize) = ui
        .scope_builder(
            egui::UiBuilder::new()
                .max_rect(buttons)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
            |ui| {
                let customize = widgets::button(
                    ui,
                    "Customize",
                    ButtonKind::Ghost,
                    44.0,
                    0.0,
                    app.primary().is_none_or(|s| s.assignment_warning.is_none()),
                );
                ui.add_space(10.0);
                let set = widgets::button(
                    ui,
                    "Set on all screens",
                    ButtonKind::Primary(app.accent),
                    44.0,
                    0.0,
                    up,
                );
                (set.clicked(), customize.clicked())
            },
        )
        .inner;
    if set {
        app.remote.send(Command::Request(Request::Set {
            wallpaper: selected.clone(),
            screen: None,
            checked: None,
        }));
    }
    if customize {
        app.open_customize(&selected, None);
    }
}

/// `#000` at the bottom 30%, fading to transparent at the top. The bottom
/// corners follow the hero's radius.
fn scrim(ui: &Ui, rect: Rect) {
    const R: f32 = 10.0;
    let mut mesh = Mesh::default();
    let solid = rect.bottom() - rect.height() * 0.3;
    let clear = Color32::TRANSPARENT;
    let black = Color32::BLACK;
    let rows = [
        (rect.top(), clear),
        (solid, black),
        (rect.bottom() - R, black),
    ];
    for (i, (y, c)) in rows.into_iter().enumerate() {
        mesh.colored_vertex(pos2(rect.left(), y), c);
        mesh.colored_vertex(pos2(rect.right(), y), c);
        if i > 0 {
            let b = (i as u32) * 2;
            mesh.add_triangle(b - 2, b - 1, b);
            mesh.add_triangle(b - 1, b, b + 1);
        }
    }
    ui.painter().add(Shape::mesh(mesh));
    let bottom = Rect::from_min_max(pos2(rect.left(), rect.bottom() - R), rect.right_bottom());
    let radius = egui::CornerRadius {
        nw: 0,
        ne: 0,
        sw: R as u8,
        se: R as u8,
    };
    ui.painter().rect_filled(bottom, radius, black);
}

fn title_row(app: &mut App, ui: &mut Ui, width: f32) {
    let (row, _) = ui.allocate_exact_size(vec2(width, 34.0), Sense::hover());
    let inner = Rect::from_min_max(
        pos2(row.left() + PAD, row.top()),
        pos2(row.right() - PAD, row.bottom()),
    );
    let title = widgets::galley(
        ui,
        "Library",
        theme::inter(18.0, Weight::Bold),
        theme::TEXT,
        0.0,
    );
    let n = app.remote.library.len();
    let count = widgets::galley(
        ui,
        &format!("{n} wallpaper{}", if n == 1 { "" } else { "s" }),
        theme::mono(12.0),
        theme::TEXT_3,
        0.0,
    );
    let p = ui.painter();
    let baseline = inner.center().y + 6.0;
    let tw = title.size().x;
    let title_ascent = title.rows.first().map_or(title.size().y, |r| r.row.size.y) * 0.8;
    p.galley(
        pos2(inner.left(), baseline - title_ascent),
        title,
        theme::TEXT,
    );
    let count_ascent = count.size().y * 0.8;
    let cw = count.size().x;
    p.galley(
        pos2(inner.left() + tw + 18.0, baseline - count_ascent),
        count,
        theme::TEXT_3,
    );
    // The result of the last file drop.
    if let Some(note) = &app.import_note {
        let (text, color) = match note {
            Ok(t) => (t.as_str(), theme::TEXT_3),
            Err(e) => (e.as_str(), theme::ERROR),
        };
        let g = widgets::galley(ui, text, theme::inter(13.0, Weight::Regular), color, 0.0);
        let x = inner.left() + tw + 18.0 + cw + 18.0;
        let clip = Rect::from_min_max(
            pos2(x, inner.top()),
            pos2(inner.right() - 360.0, inner.bottom()),
        );
        p.with_clip_rect(clip)
            .galley(pos2(x, baseline - g.size().y * 0.8), g, color);
    }

    let picked = ui
        .scope_builder(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
            |ui| {
                let mut picked = None;
                for (i, (label, filter)) in [
                    ("Shader", Filter::Shader),
                    ("Script", Filter::Script),
                    ("Frames", Filter::Frames),
                    ("Static", Filter::Static),
                    ("All", Filter::All),
                ]
                .into_iter()
                .enumerate()
                {
                    if i > 0 {
                        ui.add_space(4.0);
                    }
                    if widgets::pill(ui, label, app.filter == filter).clicked() {
                        picked = Some(filter);
                    }
                }
                picked
            },
        )
        .inner;
    if let Some(f) = picked {
        app.filter = f;
    }
}

fn grid(app: &mut App, ui: &mut Ui, width: f32) {
    let entries: Vec<_> = app.filtered().into_iter().cloned().collect();
    if entries.is_empty() {
        let (r, _) = ui.allocate_exact_size(vec2(width, 120.0), Sense::hover());
        let message = if app.remote.library.is_empty() {
            "Loading wallpapers"
        } else {
            "No wallpapers of this kind yet. Drop .asc files here to add some."
        };
        let g = widgets::galley(
            ui,
            message,
            theme::inter(14.0, Weight::Regular),
            theme::TEXT_3,
            0.0,
        );
        widgets::paint(ui.painter(), r.center(), Align2::CENTER_CENTER, g);
        return;
    }
    let inner = width - PAD * 2.0;
    let cols = (((inner + GAP_X) / (TILE_MIN_W + GAP_X)).floor() as usize).max(1);
    let tile_w = (inner - GAP_X * (cols - 1) as f32) / cols as f32;
    let name_h = 20.0;
    let tile_h = TILE_PREVIEW_H + 10.0 + name_h;
    let rows = entries.len().div_ceil(cols);
    let height = rows as f32 * tile_h + (rows.saturating_sub(1)) as f32 * GAP_Y;
    let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());

    let mut ids = Vec::with_capacity(entries.len());
    let mut open = None;
    let mut focused = None;
    for (i, entry) in entries.iter().enumerate() {
        let (c, r) = (i % cols, i / cols);
        let min = pos2(
            area.left() + PAD + c as f32 * (tile_w + GAP_X),
            area.top() + r as f32 * (tile_h + GAP_Y),
        );
        let tile = Rect::from_min_size(min, vec2(tile_w, tile_h));
        let preview = Rect::from_min_size(min, vec2(tile_w, TILE_PREVIEW_H));
        let selected = app.selected.as_deref() == Some(entry.spec.as_str());

        let look = app.gallery_look(&entry.spec, TILE_FONT);
        let params = entry.params(&app.remote.config);
        app.previews.show(
            ui,
            &format!("tile:{}", entry.spec),
            preview,
            Subject {
                entry,
                look: &look,
                scale: Scale::Own,
                params: &params,
            },
            8,
        );
        let id = ui.scope_id().with(("tile", &entry.spec));
        let response = ui
            .interact(tile, id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        ids.push(id);
        response.widget_info(|| {
            WidgetInfo::selected(egui::Role::ListItem, true, selected, &entry.name)
        });
        if response.clicked() {
            app.selected = Some(entry.spec.clone());
        }
        if response.double_clicked()
            || (response.has_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
        {
            open = Some(entry.spec.clone());
        }
        if response.gained_focus() {
            app.selected = Some(entry.spec.clone());
        }
        if response.has_focus() {
            focused = Some(i);
        }

        let p = ui.painter();
        if selected {
            widgets::selection_ring(p, preview, 8.0, 3.0, entry.accent);
        }
        widgets::focus_ring(ui, &response, tile, 8);
        let name_color = if response.hovered() {
            theme::TEXT_HOVER
        } else {
            theme::TEXT
        };
        let name = widgets::galley(
            ui,
            &entry.name,
            theme::inter(14.0, Weight::SemiBold),
            name_color,
            0.0,
        );
        let kind = widgets::galley(
            ui,
            entry.wallpaper.kind().as_str(),
            theme::mono(11.0),
            theme::TEXT_3,
            0.0,
        );
        let y = preview.bottom() + 10.0;
        let row = Rect::from_min_max(
            pos2(tile.left() + 2.0, y),
            pos2(tile.right() - 2.0, tile.bottom()),
        );
        let kw = kind.size().x;
        p.with_clip_rect(Rect::from_min_max(
            row.min,
            pos2(row.right() - kw - 8.0, row.bottom()),
        ))
        .galley(row.left_top(), name.clone(), name_color);
        let name_base = row.top() + name.size().y * 0.8;
        p.galley(
            pos2(row.right() - kw, name_base - kind.size().y * 0.8),
            kind,
            theme::TEXT_3,
        );
    }

    // Arrow keys move through the tiles.
    if let Some(i) = focused {
        let step = ui.input(|input| {
            if input.key_pressed(Key::ArrowRight) {
                Some(i as isize + 1)
            } else if input.key_pressed(Key::ArrowLeft) {
                Some(i as isize - 1)
            } else if input.key_pressed(Key::ArrowDown) {
                Some((i + cols) as isize)
            } else if input.key_pressed(Key::ArrowUp) {
                Some(i as isize - cols as isize)
            } else {
                None
            }
        });
        if let Some(j) = step
            && let Ok(j) = usize::try_from(j)
            && let Some(&id) = ids.get(j)
        {
            ui.memory_mut(|m| m.request_focus(id));
            app.selected = Some(entries[j].spec.clone());
        }
    }
    if let Some(spec) = open
        && app.primary().is_none_or(|s| s.assignment_warning.is_none())
    {
        app.selected = Some(spec.clone());
        app.open_customize(&spec, None);
    }
}
