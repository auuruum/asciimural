//! The GPU row of Settings: which GPU draws when a screen uses one, and why
//! a screen can't use it.

use asciimural_core::config::{GpuPreference, RendererMode};
use asciimural_shader::find_gpu;
use egui::Ui;

use super::{Control, Row};
use crate::app::App;
use crate::theme::{self, Weight};
use crate::widgets::{self, Choice};

struct Entry {
    gpu: GpuPreference,
    label: String,
    note: &'static str,
}

/// What the setting can be, and is.
pub(super) struct Choices {
    entries: Vec<Entry>,
    selected: usize,
    open: bool,
    /// Why screens can't use the chosen GPU, one line per reason.
    problem: Option<String>,
}

impl Choices {
    /// The GPUs the app found, and the chosen one even if it is gone.
    pub fn of(app: &App) -> Choices {
        let entry = |gpu, label: &str, note| Entry {
            gpu,
            label: label.to_owned(),
            note,
        };
        let mut entries = vec![
            entry(GpuPreference::Auto, "Automatic", ""),
            entry(GpuPreference::PowerSaving, "Power saving", ""),
            entry(GpuPreference::HighPerformance, "High performance", ""),
        ];
        let named = |name: &String| GpuPreference::Named(name.clone());
        entries.extend(app.gpus.iter().map(|name| entry(named(name), name, "")));
        let chosen = &app.remote.config.gpu;
        let selected = match chosen {
            GpuPreference::Named(name) => find_gpu(&app.gpus, name).map(|i| i + 3),
            power => entries.iter().position(|e| e.gpu == *power),
        };
        let selected = selected.unwrap_or_else(|| {
            let label = chosen.to_string();
            // Without any list, only the daemon can tell.
            let note = if app.gpus.is_empty() { "" } else { "not found" };
            entries.push(entry(chosen.clone(), &label, note));
            entries.len() - 1
        });
        Choices {
            entries,
            selected,
            open: app.gpu_open,
            problem: problem(app),
        }
    }

    pub fn current(&self) -> &str {
        &self.entries[self.selected].label
    }

    pub fn title(&self) -> String {
        format!("{}  {}", self.current(), if self.open { "↑" } else { "↓" })
    }

    /// The open list and the problem, inside the card under `row`. Returns
    /// the picked choice.
    pub fn under(&self, ui: &mut Ui, row: &Row) -> Option<usize> {
        let mut picked = None;
        if self.open && row.enabled {
            picked = self.list(ui, row.label);
            ui.add_space(14.0);
        }
        if let Some(problem) = &self.problem {
            let font = theme::inter(13.0, Weight::Regular);
            let r = widgets::paragraph(ui, problem, font, theme::ERROR);
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, problem));
            ui.add_space(14.0);
        }
        picked
    }

    fn list(&self, ui: &mut Ui, name: &str) -> Option<usize> {
        let choices: Vec<_> = (self.entries.iter().enumerate())
            .map(|(i, e)| Choice {
                label: &e.label,
                note: e.note,
                selected: i == self.selected,
            })
            .collect();
        widgets::choice_list(ui, name, &choices)
    }

    pub fn pick(mut self, i: usize) -> Option<GpuPreference> {
        // Another spelling of the same GPU is no change.
        (i < self.entries.len() && i != self.selected).then(|| self.entries.swap_remove(i).gpu)
    }

    fn hint(&self) -> &'static str {
        let chosen = &self.entries[self.selected];
        match chosen.gpu {
            GpuPreference::Auto => "Any GPU that works, low-power ones first",
            GpuPreference::PowerSaving => "Never a discrete GPU while there is an integrated one",
            GpuPreference::HighPerformance => {
                "Never an integrated GPU while there is a discrete one"
            }
            GpuPreference::Named(_) if !chosen.note.is_empty() => {
                "This GPU isn't here now. Others never stand in for it"
            }
            GpuPreference::Named(_) => "Only this GPU. Others never stand in for it",
        }
    }
}

pub(super) fn row(app: &App, enabled: bool) -> Row {
    let choices = Choices::of(app);
    let hint = if app.remote.config.renderer == RendererMode::Cpu {
        "Applies to screens that use a GPU; the renderer is CPU"
    } else {
        choices.hint()
    };
    Row {
        label: "GPU",
        hint: hint.into(),
        control: Control::Choices(choices),
        enabled,
    }
}

fn problem(app: &App) -> Option<String> {
    let mut reasons: Vec<(&str, Vec<&str>)> = Vec::new();
    for screen in &app.remote.status.screens {
        let Some(why) = &screen.gpu_problem else {
            continue;
        };
        match reasons.iter_mut().find(|(r, _)| r == why) {
            Some((_, screens)) => screens.push(&screen.name),
            None => reasons.push((why, vec![&screen.name])),
        }
    }
    let line = |(why, screens): (&str, Vec<&str>)| format!("{}: {why}", screens.join(", "));
    let lines: Vec<_> = reasons.into_iter().map(line).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}
