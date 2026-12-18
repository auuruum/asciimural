//! Hand-painted widgets from `docs/design.md`. Each one is focusable,
//! shows the focus outline and has an accessible name.

use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Galley, Key, Painter, Pos2, Rect, Response,
    Role, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, pos2, vec2,
};
use std::sync::Arc;

use crate::theme::{self, Weight};

/// Lays out one line of text with extra letter spacing (in px).
pub fn galley(ui: &Ui, text: &str, font: FontId, color: Color32, spacing: f32) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(
        text.to_owned(),
        TextFormat {
            font_id: font,
            color,
            extra_letter_spacing: spacing,
            ..Default::default()
        },
    );
    job.wrap.max_width = f32::INFINITY;
    ui.fonts_mut(|f| f.layout_job(job))
}

/// Lays out text wrapped at `width`.
pub fn wrapped(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32) -> Arc<Galley> {
    ui.fonts_mut(|f| f.layout(text.to_owned(), font, color, width))
}

/// Draws a galley with `anchor` at `pos`.
pub fn paint(painter: &Painter, pos: Pos2, anchor: Align2, g: Arc<Galley>) -> Rect {
    let rect = anchor.anchor_size(pos, g.size());
    painter.galley(rect.min, g, Color32::PLACEHOLDER);
    rect
}

/// Letter spacing for a font size and an em fraction (`0.08` = +0.08em).
pub fn em(size: f32, fraction: f32) -> f32 {
    size * fraction
}

/// The 2px `text` outline, offset 2px, shown when `response` has keyboard
/// focus.
pub fn focus_ring(ui: &Ui, response: &Response, rect: Rect, radius: impl Into<CornerRadius>) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            radius,
            Stroke::new(2.0, theme::TEXT),
            StrokeKind::Outside,
        );
    }
}

/// An overline: mono, uppercase, +0.08em.
pub fn overline(ui: &mut Ui, text: &str, size: f32, color: Color32) -> Response {
    let g = galley(
        ui,
        &text.to_uppercase(),
        theme::mono(size),
        color,
        em(size, 0.08),
    );
    let (rect, response) = ui.allocate_exact_size(g.size(), Sense::hover());
    ui.painter().galley(rect.min, g, color);
    response
}

/// A plain label at a given font and color.
pub fn label(ui: &mut Ui, text: &str, font: FontId, color: Color32) -> Response {
    let g = galley(ui, text, font, color, 0.0);
    let (rect, response) = ui.allocate_exact_size(g.size(), Sense::hover());
    ui.painter().galley(rect.min, g, color);
    response
}

/// A label wrapped to the available width.
pub fn paragraph(ui: &mut Ui, text: &str, font: FontId, color: Color32) -> Response {
    let g = wrapped(ui, text, font, color, ui.available_width());
    let (rect, response) = ui.allocate_exact_size(g.size(), Sense::hover());
    ui.painter().galley(rect.min, g, color);
    response
}

fn clickable(ui: &mut Ui, size: Vec2, enabled: bool) -> (Rect, Response) {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let response = if enabled {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    };
    (rect, response)
}

/// A header tab: `text` + a 2px accent underline when active; `text-3`
/// otherwise; `text-disabled` when disabled.
pub fn tab(
    ui: &mut Ui,
    text: &str,
    active: bool,
    enabled: bool,
    accent: Color32,
    height: f32,
) -> Response {
    let font = theme::inter(14.0, Weight::Medium);
    let color = if !enabled {
        theme::TEXT_DISABLED
    } else if active {
        theme::TEXT
    } else {
        theme::TEXT_3
    };
    let g = galley(ui, text, font, color, 0.0);
    let (rect, response) = clickable(ui, vec2(g.size().x, height), enabled);
    let color = if enabled && !active && response.hovered() {
        theme::TEXT
    } else {
        color
    };
    let p = ui.painter();
    p.galley_with_override_text_color(
        pos2(rect.left(), rect.center().y - g.size().y / 2.0),
        g,
        color,
    );
    if active {
        let line = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 2.0), rect.right_bottom());
        p.rect_filled(line, 0, accent);
    }
    focus_ring(ui, &response, rect.shrink2(vec2(0.0, 12.0)), 4);
    response.widget_info(|| {
        let mut info = WidgetInfo::selected(Role::Tab, enabled, active, text);
        info.selected = Some(active);
        info
    });
    response
}

/// A filled or outlined button.
#[derive(Clone, Copy)]
pub enum ButtonKind {
    /// Accent fill, `on-accent` 700 text.
    Primary(Color32),
    /// `ghost-bg` fill, `ghost-border`, `text` 500.
    Ghost,
    /// `surface-3` fill, `border`, radius 6, 13px (header).
    Small,
}

/// A button `height` tall (44 for primary actions, 34 at least) and at
/// least `min_width` wide.
pub fn button(
    ui: &mut Ui,
    text: &str,
    kind: ButtonKind,
    height: f32,
    min_width: f32,
    enabled: bool,
) -> Response {
    let (font, fg, fill, stroke, radius, pad) = match kind {
        ButtonKind::Primary(accent) => (
            theme::inter(14.0, Weight::Bold),
            theme::ON_ACCENT,
            accent,
            Stroke::NONE,
            8,
            20.0,
        ),
        ButtonKind::Ghost => (
            theme::inter(if height < 40.0 { 13.0 } else { 14.0 }, Weight::Medium),
            theme::TEXT,
            theme::GHOST_BG,
            Stroke::new(1.0, theme::GHOST_BORDER),
            8,
            18.0,
        ),
        ButtonKind::Small => (
            theme::inter(13.0, Weight::Regular),
            theme::TEXT,
            theme::SURFACE_3,
            Stroke::new(1.0, theme::BORDER),
            6,
            14.0,
        ),
    };
    let g = galley(ui, text, font, fg, 0.0);
    let width = (g.size().x + pad * 2.0).max(min_width);
    let (rect, response) = clickable(ui, vec2(width, height), enabled);
    let (fill, fg) = if !enabled {
        (fill.gamma_multiply(0.4), fg.gamma_multiply(0.5))
    } else if response.hovered() || response.is_pointer_button_down_on() {
        let lift = |c: Color32| match kind {
            ButtonKind::Primary(_) => c.lerp_to_gamma(Color32::WHITE, 0.12),
            _ => c.lerp_to_gamma(Color32::WHITE, 0.06),
        };
        (lift(fill), fg)
    } else {
        (fill, fg)
    };
    let p = ui.painter();
    p.rect(rect, radius, fill, stroke, StrokeKind::Inside);
    p.galley_with_override_text_color(rect.center() - g.size() / 2.0, g, fg);
    focus_ring(ui, &response, rect, radius);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, text));
    response
}

/// A filter pill: text only; the active one gets `#1c1c1c` and `text`.
pub fn pill(ui: &mut Ui, text: &str, active: bool) -> Response {
    let font = theme::inter(13.0, Weight::Regular);
    let g = galley(ui, text, font, theme::TEXT, 0.0);
    let (rect, response) = clickable(ui, vec2(g.size().x + 24.0, 34.0), true);
    let color = if active || response.hovered() {
        theme::TEXT
    } else {
        theme::TEXT_3
    };
    let p = ui.painter();
    if active {
        p.rect_filled(rect, 6, theme::PILL_ON);
    }
    p.galley_with_override_text_color(rect.center() - g.size() / 2.0, g, color);
    focus_ring(ui, &response, rect, 6);
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, active, text));
    response
}

/// Track colors for a segmented control.
#[derive(Clone, Copy)]
pub struct SegmentStyle {
    pub track: Color32,
    pub selected: Color32,
    pub height: f32,
}

pub const SEGMENTS_CUSTOMIZE: SegmentStyle = SegmentStyle {
    track: theme::SURFACE_2,
    selected: theme::SELECTED_2,
    height: 36.0,
};

pub const SEGMENTS_SETTINGS: SegmentStyle = SegmentStyle {
    track: theme::SURFACE_3,
    selected: theme::SELECTED_3,
    height: 34.0,
};

/// A segmented control. With `width`, segments share it equally;
/// otherwise each fits its label. Returns the picked index, if any.
pub fn segmented(
    ui: &mut Ui,
    name: &str,
    options: &[&str],
    selected: Option<usize>,
    style: SegmentStyle,
    width: Option<f32>,
    enabled: bool,
) -> Option<usize> {
    let font = theme::inter(13.0, Weight::Medium);
    let galleys: Vec<_> = options
        .iter()
        .map(|o| galley(ui, o, font.clone(), theme::TEXT, 0.0))
        .collect();
    let gap = 4.0;
    let pad = 4.0;
    let widths: Vec<f32> = match width {
        Some(w) => {
            let each = (w - pad * 2.0 - gap * (options.len() - 1) as f32) / options.len() as f32;
            vec![each; options.len()]
        }
        None => galleys.iter().map(|g| g.size().x + 28.0).collect(),
    };
    let total = widths.iter().sum::<f32>() + gap * (options.len() - 1) as f32 + pad * 2.0;
    let (track, _) = ui.allocate_exact_size(vec2(total, style.height + pad * 2.0), Sense::hover());
    ui.painter().rect_filled(track, 8, style.track);
    let mut picked = None;
    let mut x = track.left() + pad;
    for (i, (g, w)) in galleys.into_iter().zip(widths).enumerate() {
        let rect = Rect::from_min_size(pos2(x, track.top() + pad), vec2(w, style.height));
        x += w + gap;
        let id = ui.scope_id().with((name, i));
        let sense = if enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let response = ui.interact(rect, id, sense);
        let response = if enabled {
            response.on_hover_cursor(CursorIcon::PointingHand)
        } else {
            response
        };
        let active = selected == Some(i);
        let p = ui.painter();
        if active {
            p.rect_filled(rect, 6, style.selected);
        }
        let color = if !enabled {
            theme::TEXT_DISABLED
        } else if active || response.hovered() {
            theme::TEXT
        } else {
            theme::TEXT_3
        };
        let label = options[i];
        p.galley_with_override_text_color(rect.center() - g.size() / 2.0, g, color);
        focus_ring(ui, &response, rect, 6);
        response.widget_info(|| {
            WidgetInfo::selected(
                Role::RadioButton,
                enabled,
                active,
                format!("{name}: {label}"),
            )
        });
        if response.clicked() && !active {
            picked = Some(i);
        }
    }
    picked
}

/// One choice of a [`choice_list`].
pub struct Choice<'a> {
    pub label: &'a str,
    /// A short remark on the right.
    pub note: &'a str,
    pub selected: bool,
}

/// An open choice list (`docs/design.md`): options under each other, for
/// choices too many or too long for segments. Returns the picked index.
pub fn choice_list(ui: &mut Ui, name: &str, choices: &[Choice<'_>]) -> Option<usize> {
    const HEIGHT: f32 = 34.0;
    const PAD: f32 = 4.0;
    let width = ui.available_width();
    let n = choices.len() as f32;
    let height = HEIGHT * n + PAD * (n + 1.0);
    let (track, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    ui.painter().rect_filled(track, 8, theme::SURFACE_3);
    let mut picked = None;
    for (i, choice) in choices.iter().enumerate() {
        let top = track.top() + PAD + (HEIGHT + PAD) * i as f32;
        let rect = Rect::from_min_size(
            pos2(track.left() + PAD, top),
            vec2(width - PAD * 2.0, HEIGHT),
        );
        let id = ui.scope_id().with((name, i));
        let response = ui
            .interact(rect, id, Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        if choice.selected {
            ui.painter().rect_filled(rect, 6, theme::SELECTED_3);
        }
        let color = if choice.selected || response.hovered() {
            theme::TEXT
        } else {
            theme::TEXT_3
        };
        let font = theme::inter(13.0, Weight::Medium);
        let label = galley(ui, choice.label, font, color, 0.0);
        let note = galley(ui, choice.note, theme::mono(12.0), theme::TEXT_3, 0.0);
        paint(
            ui.painter(),
            pos2(rect.left() + 14.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
        );
        paint(
            ui.painter(),
            pos2(rect.right() - 14.0, rect.center().y),
            Align2::RIGHT_CENTER,
            note,
        );
        focus_ring(ui, &response, rect, 6);
        response.widget_info(|| {
            let label = format!("{name}: {}", choice.label);
            WidgetInfo::selected(Role::RadioButton, true, choice.selected, label)
        });
        if response.clicked() {
            picked = Some(i);
        }
    }
    picked
}

fn paint_switch(ui: &Ui, rect: Rect, on: bool, accent: Color32, enabled: bool) {
    let track = if on { accent } else { theme::SWITCH_OFF };
    let track = if enabled {
        track
    } else {
        track.gamma_multiply(0.4)
    };
    let p = ui.painter();
    p.rect_filled(rect, rect.height() / 2.0, track);
    let r = 9.0;
    let x = if on {
        rect.right() - 4.0 - r
    } else {
        rect.left() + 4.0 + r
    };
    p.circle_filled(pos2(x, rect.center().y), r, theme::ON_ACCENT);
}

/// Spacing for a switch row.
#[derive(Clone, Copy)]
pub struct RowSize {
    /// Above and below the text.
    pub padding: f32,
    pub hint: f32,
}

/// Customize's effect switches.
pub const ROW_CUSTOMIZE: RowSize = RowSize {
    padding: 9.0,
    hint: 12.0,
};

/// Settings rows (the card adds the rest of the 14px padding).
pub const ROW_SETTINGS: RowSize = RowSize {
    padding: 9.0,
    hint: 13.0,
};

/// A row that is entirely the label for a switch: label (+ hint) on the
/// left, the switch on the right. Clicking anywhere flips it.
pub fn switch_row(
    ui: &mut Ui,
    label_text: &str,
    hint: &str,
    on: bool,
    accent: Color32,
    enabled: bool,
    size: RowSize,
) -> Response {
    let RowSize {
        padding,
        hint: hint_size,
    } = size;
    let width = ui.available_width();
    let text_width = width - 44.0 - 16.0;
    let label_font = theme::inter(14.0, Weight::Medium);
    let title = wrapped(ui, label_text, label_font, theme::TEXT, text_width);
    let description = hint;
    let hint = (!hint.is_empty()).then(|| {
        wrapped(
            ui,
            hint,
            theme::inter(hint_size, Weight::Regular),
            theme::TEXT_3,
            text_width,
        )
    });
    let text_h = title.size().y + hint.as_ref().map_or(0.0, |h| h.size().y + 3.0);
    let height = text_h.max(26.0) + padding * 2.0;
    let (rect, response) = clickable(ui, vec2(width, height), enabled);
    let p = ui.painter();
    let mut y = rect.center().y - text_h / 2.0;
    let dim = |c: Color32| {
        if enabled { c } else { theme::TEXT_DISABLED }
    };
    let title_h = title.size().y;
    p.galley_with_override_text_color(pos2(rect.left(), y), title, dim(theme::TEXT));
    y += title_h + 3.0;
    if let Some(h) = hint {
        p.galley_with_override_text_color(pos2(rect.left(), y), h, dim(theme::TEXT_3));
    }
    let knob = Rect::from_center_size(pos2(rect.right() - 22.0, rect.center().y), vec2(44.0, 26.0));
    paint_switch(ui, knob, on, accent, enabled);
    focus_ring(ui, &response, knob, 13);
    response.widget_info(|| WidgetInfo::selected(Role::Switch, enabled, on, label_text));
    if !description.is_empty() {
        ui.ctx()
            .accesskit_node_builder(response.id, |node| node.set_description(description));
    }
    response
}

/// A slider: label and mono value on one row, then a thin track whose
/// filled part is accent. Arrow keys step it when focused. Returns the
/// new value when it changed.
pub fn slider(
    ui: &mut Ui,
    label_text: &str,
    value: f32,
    range: std::ops::RangeInclusive<f32>,
    unit: &str,
    accent: Color32,
    enabled: bool,
) -> Option<f32> {
    stepped_slider(
        ui,
        label_text,
        value,
        range,
        (unit, Some(1.0)),
        accent,
        enabled,
    )
}

/// Fractional steps are anchored at the lower end of the declared range.
/// With no step, pointer input is continuous and arrows move by 1%.
pub fn stepped_slider(
    ui: &mut Ui,
    label_text: &str,
    value: f32,
    range: std::ops::RangeInclusive<f32>,
    (unit, step): (&str, Option<f32>),
    accent: Color32,
    enabled: bool,
) -> Option<f32> {
    let width = ui.available_width();
    let value_text = if unit.is_empty() {
        let s = format!("{value:.6}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        format!("{} {unit}", value.round())
    };
    let title_color = if enabled {
        theme::TEXT
    } else {
        theme::TEXT_DISABLED
    };
    let title = galley(
        ui,
        label_text,
        theme::inter(14.0, Weight::Regular),
        title_color,
        0.0,
    );
    let shown = galley(
        ui,
        &value_text,
        theme::mono(13.0),
        if enabled {
            theme::TEXT_2
        } else {
            theme::TEXT_DISABLED
        },
        0.0,
    );
    let row_h = title.size().y.max(shown.size().y);
    let (row, _) = ui.allocate_exact_size(vec2(width, row_h), Sense::hover());
    ui.painter().galley(row.left_top(), title, title_color);
    ui.painter().galley(
        row.right_top() - vec2(shown.size().x, 0.0),
        shown,
        title_color,
    );
    ui.add_space(6.0);

    let sense = if enabled {
        Sense::click_and_drag()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(width, 20.0), sense);
    let (lo, hi) = (*range.start(), *range.end());
    let mut new = value;
    if enabled {
        if let Some(pos) = response.interact_pointer_pos()
            && (response.dragged() || response.clicked())
        {
            let t = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
            new = slider_value(t, lo, hi, step);
        }
        if response.has_focus() {
            ui.input(|i| {
                if i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::ArrowDown) {
                    new = slider_nudge(new, lo, hi, step, -1.0);
                }
                if i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::ArrowUp) {
                    new = slider_nudge(new, lo, hi, step, 1.0);
                }
            });
            // Keep arrow keys on the slider rather than moving focus.
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    response.id,
                    egui::EventFilter {
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        ..Default::default()
                    },
                );
            });
        }
    }
    let t = slider_fraction(new, lo, hi);
    let track = Rect::from_center_size(rect.center(), vec2(rect.width(), 4.0));
    let p = ui.painter();
    p.rect_filled(track, 2, theme::SWITCH_OFF);
    let fill_color = if enabled {
        accent
    } else {
        theme::TEXT_DISABLED
    };
    let filled = Rect::from_min_max(
        track.left_top(),
        pos2(track.left() + track.width() * t, track.bottom()),
    );
    p.rect_filled(filled, 2, fill_color);
    let knob = pos2(track.left() + track.width() * t, track.center().y);
    let knob_color = if enabled {
        theme::TEXT
    } else {
        theme::TEXT_DISABLED
    };
    p.circle_filled(knob, 7.0, knob_color);
    if response.has_focus() {
        p.circle_stroke(knob, 10.0, Stroke::new(2.0, theme::TEXT));
    }
    response.widget_info(|| WidgetInfo::slider(enabled, f64::from(new), label_text));
    (new != value).then_some(new)
}

// Slider arithmetic runs in f64: with bounds near f32's limits `hi - lo`
// overflows f32, and a tiny step overflows `offset / step`.

/// The value at `t` (0 to 1) along the track, on a step if there is one.
fn slider_value(t: f32, lo: f32, hi: f32, step: Option<f32>) -> f32 {
    if t >= 1.0 {
        return hi;
    }
    let (lo64, hi64) = (f64::from(lo), f64::from(hi));
    let offset = f64::from(t) * (hi64 - lo64);
    let offset = step.map_or(offset, |s| {
        let s = f64::from(s);
        (offset / s).round() * s
    });
    to_f32_in(lo64 + offset, lo, hi)
}

/// `value` moved one step (or a hundredth of the range) in `direction`.
fn slider_nudge(value: f32, lo: f32, hi: f32, step: Option<f32>, direction: f64) -> f32 {
    let delta = step.map_or((f64::from(hi) - f64::from(lo)) / 100.0, f64::from);
    to_f32_in(f64::from(value) + direction * delta, lo, hi)
}

/// Where `value` sits along the track, 0 to 1.
fn slider_fraction(value: f32, lo: f32, hi: f32) -> f32 {
    let span = f64::from(hi) - f64::from(lo);
    if span <= 0.0 {
        return 0.0;
    }
    ((f64::from(value) - f64::from(lo)) / span).clamp(0.0, 1.0) as f32
}

/// `v` as an f32 within `lo..=hi`; `lo` if it isn't a number.
fn to_f32_in(v: f64, lo: f32, hi: f32) -> f32 {
    if v.is_nan() {
        return lo;
    }
    (v.clamp(f64::from(lo), f64::from(hi)) as f32).clamp(lo, hi)
}

/// A round color swatch with an accent ring when selected.
pub fn swatch(
    ui: &mut Ui,
    fill: Color32,
    selected: bool,
    name: &str,
    accent: Color32,
    enabled: bool,
) -> Response {
    let (rect, response) = clickable(ui, vec2(30.0, 30.0), enabled);
    let p = ui.painter();
    p.circle(
        rect.center(),
        15.0,
        fill,
        Stroke::new(1.0, Color32::from_rgb(0x33, 0x33, 0x33)),
    );
    if selected {
        p.circle_stroke(rect.center(), 19.0, Stroke::new(2.0, accent));
    }
    if response.has_focus() {
        p.circle_stroke(rect.center(), 22.0, Stroke::new(2.0, theme::TEXT));
    }
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, enabled, selected, name));
    response
}

/// The selection outline: 2px accent, offset `offset` from `rect`.
pub fn selection_ring(painter: &Painter, rect: Rect, radius: f32, offset: f32, accent: Color32) {
    painter.rect_stroke(
        rect.expand(offset),
        radius + offset,
        Stroke::new(2.0, accent),
        StrokeKind::Outside,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sliders_handle_huge_ranges_and_tiny_steps() {
        assert_eq!(slider_value(0.0, -3e38, 3e38, None), -3e38);
        assert_eq!(slider_value(0.5, -3e38, 3e38, None), 0.0);
        assert_eq!(slider_value(1.0, -3e38, 3e38, None), 3e38);
        assert_eq!(slider_fraction(0.0, -3e38, 3e38), 0.5);
        assert!((slider_value(0.5, 0.0, 1.0, Some(1e-45)) - 0.5).abs() < 1e-6);
        assert_eq!(slider_value(0.26, 0.0, 1.0, Some(0.5)), 0.5);
        assert_eq!(slider_nudge(3e38, -3e38, 3e38, None, 1.0), 3e38);
        assert_eq!(slider_nudge(0.0, 0.0, 1.0, Some(0.25), -1.0), 0.0);
    }
}
