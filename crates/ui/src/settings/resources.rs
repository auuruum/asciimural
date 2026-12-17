//! Read-only process and screen measurements in Settings.

use std::collections::BTreeSet;

use asciimural_ipc::{ProcessUsage, Renderer};
use egui::{Align2, Frame, Margin, Stroke, Ui, pos2};

use crate::remote::Remote;
use crate::theme::{self, Weight};
use crate::widgets;

fn mib(bytes: u64) -> String {
    format!("{:.0} MiB", bytes as f64 / 1_048_576.0)
}

fn process(p: &ProcessUsage, tracked: Option<u64>) -> String {
    let vram = match (p.video_driver_bytes, tracked) {
        (Some(n), _) => format!("{} VRAM", mib(n)),
        (None, Some(n)) => format!("{} buffers", mib(n)),
        _ => "— VRAM".into(),
    };
    format!(
        "{} CPU · {} RAM · {vram}",
        p.cpu_percent
            .map_or_else(|| "—".to_owned(), |cpu| format!("{cpu:.1}%")),
        p.memory_bytes.map_or_else(|| "—".to_owned(), mib)
    )
}

fn row(ui: &mut Ui, label: &str, value: &str) {
    ui.add_space(12.0);
    let font = theme::inter(14.0, Weight::Medium);
    let mono = theme::mono(12.0);
    let g = widgets::galley(ui, value, mono.clone(), theme::TEXT_2, 0.0);
    let title = widgets::galley(ui, label, font.clone(), theme::TEXT, 0.0);
    if g.size().x + title.size().x + 16.0 > ui.available_width() {
        widgets::paragraph(ui, label, font, theme::TEXT);
        ui.add_space(4.0);
        widgets::paragraph(ui, value, mono, theme::TEXT_2);
    } else {
        let right = ui.max_rect().right();
        let r = widgets::label(ui, label, font, theme::TEXT).rect;
        widgets::paint(
            ui.painter(),
            pos2(right, r.center().y),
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
            if let Some(r) = &remote.resources {
                row(ui, "GPU", r.gpu.as_deref().unwrap_or("Not in use"));
                if let Some(soft) = &r.software {
                    row(ui, "Software adapter", soft);
                }
                divider(ui);
                row(ui, "Daemon", &process(&r.daemon, Some(r.video_bytes)));
                divider(ui);
                row(
                    ui,
                    "App",
                    &remote
                        .app_usage
                        .as_ref()
                        .map_or_else(|| "—".into(), |p| process(p, None)),
                );
                // Which screen is on which GPU, when that differs.
                let gpu_of = |id| {
                    let screen = remote.status.screens.iter().find(|s| s.id == id);
                    screen.and_then(|s| s.gpu.as_deref())
                };
                let gpus: BTreeSet<_> = r.screens.iter().filter_map(|s| gpu_of(s.id)).collect();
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
                            mib(s.video_bytes)
                        ),
                    );
                    let gpu = s
                        .frame_gpu_ms
                        .map_or_else(|| "—".into(), |t| format!("{t:.3} ms"));
                    ui.add_space(4.0);
                    widgets::paragraph(
                        ui,
                        &format!(
                            "{:.1}% CPU · {:.2} ms CPU · {gpu} GPU",
                            s.cpu_percent, s.frame_cpu_ms
                        ),
                        theme::mono(12.0),
                        theme::TEXT_3,
                    );
                    if gpus.len() > 1
                        && let Some(gpu) = gpu_of(s.id)
                    {
                        widgets::paragraph(ui, gpu, theme::mono(12.0), theme::TEXT_3);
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
