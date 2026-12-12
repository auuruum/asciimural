//! Header-driven controls. Edits live only in Customize until Apply.

use asciimural_core::asc::{Param, ParamKind, ParamValue};
use egui::{Color32, Ui};

use crate::theme::{self, Weight};
use crate::widgets::{self, ButtonKind, SEGMENTS_CUSTOMIZE};

pub(super) fn show(
    ui: &mut Ui,
    params: &[Param],
    values: &mut [ParamValue],
    expanded: &mut Option<usize>,
    accent: Color32,
) {
    widgets::overline(ui, "Parameters", 11.0, theme::TEXT_3);
    for (i, (p, value)) in params.iter().zip(values.iter_mut()).enumerate() {
        ui.add_space(12.0);
        let open = *expanded == Some(i);
        let mut toggle = || *expanded = (!open).then_some(i);
        let label = &p.label;
        let font = theme::inter(14.0, Weight::Regular);
        ui.push_id(&p.name, |ui| match (&p.kind, value) {
            (ParamKind::Number { min, max, step, .. }, ParamValue::Number(v)) => {
                if let Some(n) =
                    widgets::stepped_slider(ui, label, *v, *min..=*max, ("", *step), accent, true)
                {
                    *v = n;
                }
            }
            (_, ParamValue::Toggle(on)) => {
                if widgets::switch_row(ui, label, "", *on, accent, true, widgets::ROW_CUSTOMIZE)
                    .clicked()
                {
                    *on = !*on;
                }
            }
            (_, ParamValue::Color(c)) => {
                ui.horizontal(|ui| {
                    widgets::label(ui, label, font, theme::TEXT);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_space(6.0);
                        if widgets::swatch(ui, theme::color(*c), open, label, accent, true)
                            .clicked()
                        {
                            toggle();
                        }
                        ui.add_space(12.0);
                        widgets::label(ui, &c.to_string(), theme::mono(13.0), theme::TEXT_2);
                    });
                });
                if open {
                    for (channel, v) in [("Red", &mut c.r), ("Green", &mut c.g), ("Blue", &mut c.b)]
                    {
                        ui.add_space(10.0);
                        if let Some(n) = widgets::slider(
                            ui,
                            channel,
                            f32::from(*v),
                            0.0..=255.0,
                            "",
                            accent,
                            true,
                        ) {
                            *v = n as u8;
                        }
                    }
                }
            }
            (ParamKind::Choice { options, .. }, ParamValue::Choice(v)) => {
                widgets::paragraph(ui, label, font, theme::TEXT);
                ui.add_space(6.0);
                let width = ui.available_width();
                let fits = options.len() <= 4
                    && options.iter().all(|o| {
                        let g = widgets::galley(
                            ui,
                            o,
                            theme::inter(13.0, Weight::Medium),
                            theme::TEXT,
                            0.0,
                        );
                        g.size().x + 16.0 < width / options.len() as f32
                    });
                if fits {
                    let names: Vec<_> = options.iter().map(String::as_str).collect();
                    if let Some(n) = widgets::segmented(
                        ui,
                        label,
                        &names,
                        Some(*v),
                        SEGMENTS_CUSTOMIZE,
                        Some(width),
                        true,
                    ) {
                        *v = n;
                    }
                } else if let Some(selected) = options.get(*v) {
                    let title = format!("{selected}  {}", if open { "↑" } else { "↓" });
                    if widgets::button(ui, &title, ButtonKind::Ghost, 34.0, width, true).clicked() {
                        toggle();
                    }
                    if open {
                        for (index, option) in options.iter().enumerate() {
                            ui.add_space(2.0);
                            if widgets::button(ui, option, ButtonKind::Small, 34.0, width, true)
                                .clicked()
                            {
                                *v = index;
                                toggle();
                            }
                        }
                    }
                }
            }
            _ => {}
        });
    }
    ui.add_space(14.0);
    if widgets::button(ui, "Reset to defaults", ButtonKind::Ghost, 34.0, 0.0, true).clicked() {
        for (p, v) in params.iter().zip(values) {
            *v = p.default_value();
        }
        *expanded = None;
    }
    ui.add_space(22.0);
}
