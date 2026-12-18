//! Settings view of the shared, read-only doctor report.

use std::io;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use asciimural_daemon::doctor::{self, Check, Report, Severity};
use asciimural_ipc::Profile;
use egui::{Color32, Frame, Margin, Stroke, Ui};

use crate::theme::{self, Weight};
use crate::widgets::{self, ButtonKind};

mod export;
use export::Export;

pub(crate) struct Diagnostics {
    profile: Option<Profile>,
    run: Run,
    export: Export,
    native_open: bool,
}

enum Run {
    Idle,
    Checking(Receiver<io::Result<Report>>),
    Ready(Report),
    Failed,
}

impl Diagnostics {
    pub(crate) fn new(profile: Option<Profile>) -> Self {
        Self {
            profile,
            run: Run::Idle,
            export: Export::default(),
            native_open: false,
        }
    }

    pub(crate) fn export_open(&self) -> bool {
        self.export.dialog_open()
    }

    pub(super) fn run_button(&mut self, ui: &mut Ui) {
        if let Run::Checking(rx) = &self.run {
            match rx.try_recv() {
                Ok(Ok(report)) => self.run = Run::Ready(report),
                Ok(Err(_)) | Err(TryRecvError::Disconnected) => self.run = Run::Failed,
                Err(TryRecvError::Empty) => {}
            }
        }
        self.export.poll();
        let can_run = !matches!(self.run, Run::Checking(_)) && !self.export.busy();
        if action(ui, "Run diagnostics", can_run) {
            self.native_open = false;
            self.export = Export::default();
            let profile = self.profile.clone();
            self.run = match worker(ui, move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                Ok(runtime.block_on(doctor::collect_profile(profile.as_ref())))
            }) {
                Ok(rx) => Run::Checking(rx),
                Err(_) => Run::Failed,
            };
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, accent: Color32) {
        if matches!(self.run, Run::Idle) {
            return;
        }
        ui.add_space(28.0);
        widgets::overline(ui, "Diagnostics", 11.0, theme::TEXT_3);
        ui.add_space(8.0);
        let mut close = false;
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if let Run::Ready(report) = &self.run {
                    if action(ui, "Copy report", true) {
                        ui.ctx().copy_text(report.to_string());
                    }
                    ui.add_space(8.0);
                    self.export.button(ui);
                    ui.add_space(8.0);
                }
                if !matches!(self.run, Run::Checking(_)) {
                    close = action(ui, "Close diagnostics", !self.export.busy());
                }
            });
            if !matches!(self.run, Run::Checking(_)) {
                ui.add_space(14.0);
            }
            match &self.run {
                Run::Idle => {}
                Run::Checking(_) => line(ui, "Checking this profile…", theme::TEXT_2),
                Run::Failed => line(
                    ui,
                    "Diagnostics could not run. Try again, or use asciimural doctor in a terminal.",
                    theme::ERROR,
                ),
                Run::Ready(report) => {
                    self.export.status(ui);
                    show_report(ui, report, &mut self.native_open);
                }
            }
        });
        if close {
            self.run = Run::Idle;
            self.export = Export::default();
        }
        if let Run::Ready(report) = &self.run {
            self.export.dialog(ui, accent, report);
        }
    }
}

fn show_report(ui: &mut Ui, report: &Report, native_open: &mut bool) {
    let (os, arch) = report.platform();
    widgets::label(
        ui,
        &format!("{os} · {arch}"),
        theme::mono(12.0),
        theme::TEXT_2,
    );
    show_checks(ui, report.profile_checks());
    ui.add_space(12.0);
    let label = if *native_open {
        "Hide native checks"
    } else {
        "Show native checks"
    };
    if action(ui, label, true) {
        *native_open = !*native_open;
    }
    if *native_open {
        show_checks(ui, report.native_checks());
    }
}

fn show_checks(ui: &mut Ui, checks: &[Check]) {
    for check in checks {
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(10.0);
        let caption = format!("{} · {} · {}", check.id, check.state, check.severity);
        let color = if check.severity == Severity::Error {
            theme::ERROR
        } else {
            theme::TEXT_3
        };
        let response = widgets::overline(ui, &caption, 11.0, color);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &caption));
        ui.add_space(3.0);
        line(ui, check.summary, theme::TEXT);
        if let Some(suggestion) = check.suggestion {
            line(ui, suggestion, theme::TEXT_2);
        }
    }
}

fn worker<T: Send + 'static>(
    ui: &Ui,
    work: impl FnOnce() -> T + Send + 'static,
) -> io::Result<Receiver<T>> {
    let (tx, rx) = mpsc::channel();
    let ctx = ui.ctx().clone();
    std::thread::Builder::new()
        .name("diagnostics".into())
        .spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        })?;
    Ok(rx)
}

fn line(ui: &mut Ui, text: &str, color: Color32) {
    let response = widgets::paragraph(ui, text, theme::inter(13.0, Weight::Regular), color);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
}

fn action(ui: &mut Ui, label: &str, enabled: bool) -> bool {
    widgets::button(ui, label, ButtonKind::Ghost, 34.0, 0.0, enabled).clicked()
}

fn card() -> Frame {
    Frame::new()
        .fill(theme::SURFACE_1)
        .stroke(Stroke::new(1.0, theme::HAIRLINE))
        .corner_radius(10)
        .inner_margin(Margin::symmetric(20, 14))
}
