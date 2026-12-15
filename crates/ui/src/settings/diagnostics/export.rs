use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};

use egui::{Align, Color32, Id, Layout, Margin, Modal, TextEdit, Ui};

use super::{Report, action, card, line, worker};
use crate::theme::{self, Weight};
use crate::widgets::{self, ButtonKind};

type Result = std::result::Result<(), &'static str>;
const WRITE_ERROR: &str = "Could not save the report. Choose a writable folder and try again.";

#[derive(Default)]
pub(super) enum Export {
    #[default]
    Idle,
    Choosing {
        path: String,
        focus: bool,
    },
    Writing(Receiver<Result>),
    Finished(Result),
}

impl Export {
    pub(super) fn dialog_open(&self) -> bool {
        matches!(self, Self::Choosing { .. })
    }

    pub(super) fn busy(&self) -> bool {
        self.dialog_open() || matches!(self, Self::Writing(_))
    }

    pub(super) fn poll(&mut self) {
        if let Self::Writing(rx) = self {
            match rx.try_recv() {
                Ok(result) => *self = Self::Finished(result),
                Err(TryRecvError::Disconnected) => *self = Self::Finished(Err(WRITE_ERROR)),
                Err(TryRecvError::Empty) => {}
            }
        }
    }

    pub(super) fn button(&mut self, ui: &mut Ui) {
        if action(ui, "Export report", !self.busy()) {
            *self = Self::Choosing {
                path: String::new(),
                focus: true,
            };
        }
    }

    pub(super) fn status(&self, ui: &mut Ui) {
        let (text, color) = match self {
            Self::Idle | Self::Choosing { .. } => return,
            Self::Writing(_) => ("Saving report…", theme::TEXT_2),
            Self::Finished(Ok(())) => ("Report exported.", theme::TEXT_2),
            Self::Finished(Err(error)) => (*error, theme::ERROR),
        };
        line(ui, text, color);
        ui.add_space(10.0);
    }

    pub(super) fn dialog(&mut self, ui: &Ui, accent: Color32, report: &Report) {
        let Self::Choosing { path, focus } = self else {
            return;
        };
        let modal = Modal::new(Id::unique("asciimural_diagnostics_export"))
            .frame(card())
            .show(ui.ctx(), |ui| {
                ui.set_width(460.0);
                widgets::label(ui, "Export report", theme::inter(18.0, Weight::Bold), theme::TEXT);
                ui.add_space(8.0);
                line(ui, "Enter the full path to a new file in an existing folder. Only the sanitized report will be saved.", theme::TEXT_2);
                ui.add_space(14.0);
                let field = ui.add(
                    TextEdit::singleline(path)
                        .hint_text("Full path to a new .txt file")
                        .font(theme::mono(13.0))
                        .text_color(theme::TEXT)
                        .background_color(theme::WELL)
                        .margin(Margin::same(10))
                        .desired_width(f32::INFINITY),
                );
                ui.ctx().accesskit_node_builder(field.id, |node| node.set_label("Report destination"));
                widgets::focus_ring(ui, &field, field.rect, 8);
                if std::mem::take(focus) {
                    field.request_focus();
                }
                ui.add_space(16.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let save = widgets::button(ui, "Save report", ButtonKind::Primary(accent), 44.0, 0.0, !path.is_empty()).clicked();
                    ui.add_space(8.0);
                    if action(ui, "Cancel", true) {
                        ui.close();
                    }
                    save.then(|| PathBuf::from(path.as_str()))
                }).inner
            });
        if let Some(path) = modal.inner {
            let text = report.to_string();
            *self = match worker(ui, move || save(&path, &text)) {
                Ok(rx) => Self::Writing(rx),
                Err(_) => Self::Finished(Err(WRITE_ERROR)),
            };
        } else if modal.should_close() {
            *self = Self::Idle;
        }
    }
}

fn save(path: &Path, text: &str) -> Result {
    if !path.is_absolute() || path.file_name().is_none() {
        return Err("Enter the full path to a new file, including its filename.");
    }
    let write = || -> io::Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(path.parent().expect("file has a parent"))?;
        file.write_all(text.as_bytes())?;
        file.persist_noclobber(path).map_err(|error| error.error)?;
        Ok(())
    };
    write().map_err(|error| match error.kind() {
        io::ErrorKind::AlreadyExists => "That file already exists. Choose a new filename.",
        io::ErrorKind::NotFound => {
            "The destination folder was not found. Choose an existing folder."
        }
        _ => WRITE_ERROR,
    })
}
