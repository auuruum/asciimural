//! Read-only process and screen measurements in Settings.

use asciimural_ipc::{ProcessUsage, Renderer};
use egui::{Align2, Frame, Margin, Response, Stroke, Ui, WidgetInfo, pos2};

use crate::remote::Remote;
use crate::theme::{self, Weight};
use crate::widgets;

fn mib(bytes: u64) -> String {
    format!("{:.0} MiB", bytes as f64 / 1_048_576.0)
}

/// asciimural's own estimate, marked as one. Nothing is exactly nothing.
fn estimate(bytes: u64) -> String {
    let mark = if bytes > 0 { "~" } else { "" };
    format!("{mark}{}", mib(bytes))
}

/// `estimated`: what asciimural knows itself, for a driver that says nothing.
fn process(ui: &mut Ui, label: &str, p: &ProcessUsage, estimated: Option<u64>) {
    let vram = p
        .video_driver_bytes
        .map(mib)
        .or(estimated.map(estimate))
        .unwrap_or_else(|| "—".into());
    let value = format!(
        "{} CPU · {} RAM · {vram} VRAM",
        p.cpu_percent
            .map_or_else(|| "—".to_owned(), |cpu| format!("{cpu:.1}%")),
        p.memory_bytes.map_or_else(|| "—".to_owned(), mib)
    );
    row(ui, label, &value);
    let Some(video) = &p.video else {
        return;
    };
    for adapter in &video.adapters {
        caption(ui, &adapter.to_string());
    }
    if let Some(why) = &video.detail {
        caption(ui, &format!("No VRAM measurement: {why}"));
    }
}

fn caption(ui: &mut Ui, text: &str) {
    ui.add_space(4.0);
    let r = widgets::paragraph(ui, text, theme::mono(12.0), theme::TEXT_3);
    name(&r, text);
}

/// Painted text has no name of its own for screen readers.
fn name(response: &Response, text: &str) {
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, text));
}

fn row(ui: &mut Ui, label: &str, value: &str) {
    ui.add_space(12.0);
    let font = theme::inter(14.0, Weight::Medium);
    let mono = theme::mono(12.0);
    let g = widgets::galley(ui, value, mono.clone(), theme::TEXT_2, 0.0);
    let title = widgets::galley(ui, label, font.clone(), theme::TEXT, 0.0);
    if g.size().x + title.size().x + 16.0 > ui.available_width() {
        name(&widgets::paragraph(ui, label, font, theme::TEXT), label);
        ui.add_space(4.0);
        name(&widgets::paragraph(ui, value, mono, theme::TEXT_2), value);
    } else {
        let right = ui.max_rect().right();
        let r = widgets::label(ui, label, font, theme::TEXT);
        name(&r, &format!("{label}: {value}"));
        widgets::paint(
            ui.painter(),
            pos2(right, r.rect.center().y),
            Align2::RIGHT_CENTER,
            g,
        );
    }
}

fn divider(ui: &mut Ui) {
    ui.add_space(12.0);
    ui.painter().hline(
        ui.max_rect().x_range(),
        ui.cursor().top(),
        Stroke::new(1.0, theme::HAIRLINE),
    );
}

pub(super) fn show(ui: &mut Ui, remote: &Remote) {
    ui.add_space(28.0);
    widgets::overline(ui, "Resources", 11.0, theme::TEXT_3);
    ui.add_space(8.0);
    Frame::new()
        .fill(theme::SURFACE_1)
        .stroke(Stroke::new(1.0, theme::HAIRLINE))
        .corner_radius(10)
        .inner_margin(Margin::symmetric(20, 2))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if let Some(r) = remote.resources.as_ref().filter(|_| remote.is_up()) {
                row(ui, "GPU", r.gpu.as_deref().unwrap_or("Not in use"));
                if let Some(soft) = &r.software {
                    row(ui, "Software adapter", soft);
                }
                divider(ui);
                process(ui, "Daemon", &r.daemon, Some(r.video_bytes));
                divider(ui);
                match &remote.app_usage {
                    Some(app) => process(ui, "App", app, None),
                    None => row(ui, "App", "—"),
                }
                for s in &r.screens {
                    divider(ui);
                    let renderer = match s.renderer {
                        _ if s.software => "Software",
                        Some(Renderer::Gpu) => "GPU",
                        Some(Renderer::Cpu) => "CPU",
                        None => "—",
                    };
                    let name = s.wallpaper.as_ref().map_or("—", |w| w.name.as_str());
                    row(
                        ui,
                        &format!("{} · {name} · {renderer}", s.name),
                        &format!(
                            "{:.0}/{:.0} fps · {}",
                            s.fps,
                            s.fps_target,
                            s.video_estimate().map_or_else(|| "—".into(), estimate)
                        ),
                    );
                    let gpu = s
                        .frame_gpu_ms
                        .map_or_else(|| "—".into(), |t| format!("{t:.3} ms"));
                    caption(
                        ui,
                        &format!(
                            "{:.1}% CPU · {:.2} ms CPU · {gpu} GPU",
                            s.cpu_percent, s.frame_cpu_ms
                        ),
                    );
                    if let Some(adapter) = &s.adapter {
                        caption(ui, &adapter.to_string());
                    }
                    if let Some(warning) = s
                        .wallpaper
                        .as_ref()
                        .and_then(|w| w.warning.as_deref())
                        .or_else(|| s.heavy.as_ref().map(|h| h.detail.as_str()))
                    {
                        widgets::paragraph(
                            ui,
                            warning,
                            theme::inter(13.0, Weight::Regular),
                            theme::ERROR,
                        );
                    }
                }
            } else {
                row(
                    ui,
                    "Daemon",
                    if remote.is_up() {
                        "Measuring…"
                    } else {
                        "Not running"
                    },
                );
            }
            ui.add_space(12.0);
        });
}
