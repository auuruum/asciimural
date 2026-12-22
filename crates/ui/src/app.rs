//! The app: header, tabs, routing, keyboard shortcuts and file drops.

use asciimural_core::config::ScreenConfig;
use asciimural_core::{Kind, Wallpaper};
use asciimural_ipc::{Request, ScreenStatus};
use egui::{
    Align2, Color32, Frame, Key, Margin, Modifiers, ScrollArea, Sense, Ui, UiBuilder, pos2, vec2,
};

use asciimural_platform::cli_path::State as TerminalState;

use crate::preview::{Clock, Previews};
use crate::remote::{Command, Entry, Link, Remote};
use crate::theme::{self, Weight};
use crate::widgets::{self, ButtonKind};
use crate::{customize, library, screens, settings};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Library,
    Screens,
    Settings,
}

/// Library filter pills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    All,
    Static,
    Frames,
    Script,
    Shader,
}

pub(crate) const WINDOWS_KEYBOARD_HINT: &str =
    "Windows never sends keys to wallpapers. Saved permissions are kept.";

pub struct App {
    pub remote: Remote,
    pub previews: Previews,
    pub tab: Tab,
    /// Customize, when open, replaces the tab's page.
    pub customize: Option<customize::State>,
    /// The selected library wallpaper (its `wallpaper` setting).
    pub selected: Option<String>,
    pub filter: Filter,
    /// The selected screen on the Screens tab (its name).
    pub screen: Option<String>,
    /// Whether this copy is registered at login, as last read. A Windows
    /// approval block is explained separately in the row hint.
    pub autostart: bool,
    /// Whether login startup can currently be changed safely.
    pub autostart_supported: bool,
    /// Show the Windows-specific input controls (also set by fixed-state tests).
    pub windows_input: bool,
    pub autostart_hint: Option<&'static str>,
    /// A native login read/write failure, independent of daemon/config errors.
    pub autostart_error: Option<String>,
    /// Keep a failed mutation visible until the user retries successfully.
    pub autostart_change_error: Option<String>,
    #[cfg(windows)]
    login_checked: Option<std::time::Instant>,
    /// The terminal command switch: on when asciimural set it up for this
    /// profile (`docs/cli-path.md`).
    pub terminal: bool,
    /// Whether turning the terminal command switch is safe now.
    pub terminal_changeable: bool,
    /// What the switch does or why it can't, as last read.
    pub terminal_hint: String,
    /// A native read failure, independent of daemon/config errors.
    pub terminal_error: Option<String>,
    /// A failed change, kept until the user retries successfully.
    pub terminal_change_error: Option<String>,
    terminal_checked: Option<std::time::Instant>,
    /// A read in progress. Scanning PATH can be slow (network folders), so
    /// Settings never waits for it.
    terminal_reading: Option<std::sync::mpsc::Receiver<Result<TerminalState, String>>>,
    /// The settings file, as shown in Settings.
    pub config_path: String,
    pub(crate) diagnostics: settings::Diagnostics,
    /// Result of the last file drop.
    pub import_note: Option<Result<String, String>>,
    importing: Option<std::sync::mpsc::Receiver<Result<usize, String>>>,
    /// Files dropped while an import runs; they're imported next.
    dropped: Vec<std::path::PathBuf>,
    /// The names of the GPUs the app's window found when it opened, for the
    /// GPU setting. Looking again could wake a sleeping one.
    pub gpus: Vec<String>,
    /// The GPU setting shows its choices.
    pub(crate) gpu_open: bool,
    /// The accent this frame.
    pub accent: Color32,
}

impl App {
    pub fn new(remote: Remote, clock: Clock) -> App {
        let profile = remote.profile.as_ref();
        let installed = profile.is_some_and(|p| !p.portable());
        let config_path = profile
            .map(|p| home_relative(p.config()))
            .unwrap_or_default();
        let diagnostics = settings::Diagnostics::new(profile.cloned());
        let mut app = App {
            remote,
            previews: Previews::new(clock),
            tab: Tab::Library,
            customize: None,
            selected: None,
            filter: Filter::All,
            screen: None,
            autostart: installed && crate::autostart::enabled(),
            autostart_supported: installed && crate::autostart::supported(),
            windows_input: cfg!(windows),
            autostart_hint: if installed {
                crate::autostart::hint()
            } else {
                Some("Start at login isn't available in portable mode.")
            },
            autostart_error: None,
            autostart_change_error: None,
            #[cfg(windows)]
            login_checked: None,
            terminal: false,
            terminal_changeable: false,
            terminal_hint: String::new(),
            terminal_error: None,
            terminal_change_error: None,
            terminal_checked: None,
            terminal_reading: None,
            config_path,
            diagnostics,
            import_note: None,
            importing: None,
            dropped: Vec::new(),
            gpus: Vec::new(),
            gpu_open: false,
            accent: theme::FALLBACK_ACCENT,
        };
        // The real state is read when Settings opens, not at launch.
        app.apply_terminal_state(Ok(TerminalState::Off(
            "Turning this on lets terminals run asciimural from any folder.".into(),
        )));
        #[cfg(windows)]
        app.refresh_login();
        app
    }

    /// Give an offscreen app a scratch profile for read-only diagnostics,
    /// without connecting its otherwise fixed daemon state to a live profile.
    pub fn with_diagnostics_profile(mut self, profile: asciimural_ipc::Profile) -> Self {
        self.diagnostics = settings::Diagnostics::new(Some(profile));
        self
    }

    /// Apply a system login observation. Also used with fixed daemon state in
    /// offscreen tests; it never reads or changes a native startup entry.
    pub fn apply_login_state(&mut self, state: Result<asciimural_platform::login::State, String>) {
        use asciimural_platform::login::State;
        self.autostart_error = None;
        self.autostart = matches!(&state, Ok(State::On | State::Blocked));
        self.autostart_supported = matches!(&state, Ok(State::Off | State::On | State::Blocked));
        self.autostart_hint = match state {
            Ok(State::Off | State::On) => None,
            Ok(State::Portable) => Some("Start at login isn't available in portable mode."),
            Ok(State::Foreign) => Some(
                "Another copy or a stale entry owns Start at login. Disable it from that copy or inspect the Windows Run entry.",
            ),
            Ok(State::Blocked) => Some(
                "Registered, but Windows disabled startup. Enable asciimural in Windows Settings → Apps → Startup.",
            ),
            Err(error) => {
                self.autostart_error = Some(error);
                Some("Start at login couldn't be read. Check permissions and try again.")
            }
        };
    }

    /// Apply a terminal command observation. Also used with fixed daemon
    /// state in offscreen tests; it never reads or changes the system.
    pub fn apply_terminal_state(&mut self, state: Result<TerminalState, String>) {
        self.terminal_error = None;
        match state {
            Ok(state) => {
                self.terminal = state.owned();
                self.terminal_changeable = state.changeable();
                self.terminal_hint = state.hint();
            }
            Err(error) => {
                self.terminal = false;
                self.terminal_changeable = false;
                self.terminal_hint =
                    "The terminal command couldn't be read. Check permissions and try again."
                        .into();
                self.terminal_error = Some(error);
            }
        }
    }

    /// Read the terminal command off the UI thread, at most once a second,
    /// while Settings is visible.
    fn poll_terminal(&mut self, ctx: &egui::Context) {
        // Fixed-state/offscreen apps never look at the user's setup.
        if self.remote.profile.is_none() {
            return;
        }
        if let Some(reading) = &self.terminal_reading {
            match reading.try_recv() {
                Ok(state) => {
                    self.terminal_reading = None;
                    self.apply_terminal_state(state);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.terminal_reading = None,
            }
        }
        let second = std::time::Duration::from_secs(1);
        if self
            .terminal_checked
            .is_none_or(|last| last.elapsed() >= second)
        {
            self.terminal_checked = Some(std::time::Instant::now());
            let system = self
                .remote
                .profile
                .as_ref()
                .map_or_else(|| Err(std::io::Error::other("no profile")), terminal);
            let (tx, rx) = std::sync::mpsc::channel();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let state = system
                    .and_then(|system| system.state())
                    .map_err(|e| format!("Can't read the terminal command: {e}"));
                let _ = tx.send(state);
                ctx.request_repaint();
            });
            self.terminal_reading = Some(rx);
        }
        ctx.request_repaint_after(second);
    }

    /// Turn the terminal command on or off for this profile, at the user's
    /// request, and show the result at once.
    pub(crate) fn set_terminal(&mut self, on: bool) {
        let Some(profile) = &self.remote.profile else {
            return;
        };
        let system = terminal(profile);
        let result = system
            .as_ref()
            .map_err(|e| e.to_string())
            .and_then(|system| {
                let result = system.set(on).map_err(|e| e.to_string());
                let state = system
                    .state()
                    .map_err(|e| format!("Can't read the terminal command: {e}"));
                self.terminal_reading = None;
                self.terminal_checked = Some(std::time::Instant::now());
                self.apply_terminal_state(state);
                result
            });
        self.terminal_change_error = result
            .err()
            .map(|e| format!("Can't change the terminal command: {e}"));
    }

    #[cfg(windows)]
    pub(crate) fn refresh_login(&mut self) {
        // Fixed-state/offscreen apps must never query the user's registry.
        let Some(profile) = &self.remote.profile else {
            return;
        };
        self.apply_login_state(crate::autostart::state(profile.portable()));
        self.login_checked = Some(std::time::Instant::now());
    }

    /// The preview entry a `wallpaper` setting selects.
    pub fn entry(&self, spec: &str) -> Option<&Entry> {
        self.remote.entry(spec)
    }

    /// A primary change can arrive via screen events in any order.
    pub fn primary(&self) -> Option<&ScreenStatus> {
        let screens = &self.remote.status.screens;
        screens
            .iter()
            .find(|s| s.primary)
            .or_else(|| screens.first())
    }

    pub fn screen_named(&self, name: &str) -> Option<&ScreenStatus> {
        self.remote.status.screens.iter().find(|s| s.name == name)
    }

    /// Follow the assignment, not the last presented frame. While this app
    /// is fullscreen, the desktop behind it may never get another frame.
    pub fn showing(&self, screen: &ScreenStatus) -> String {
        self.remote.look(screen).wallpaper
    }

    /// Names of the screens assigned `spec`.
    pub fn screens_showing(&self, spec: &str) -> Vec<String> {
        self.remote
            .status
            .screens
            .iter()
            .filter(|s| same_spec(&self.showing(s), spec))
            .map(|s| s.name.clone())
            .collect()
    }

    /// The look for previews of `spec` in the gallery: the default
    /// screen's settings with this wallpaper.
    pub fn gallery_look(&self, spec: &str, character_size: u8) -> ScreenConfig {
        ScreenConfig {
            wallpaper: spec.to_owned(),
            character_size,
            ..self.remote.config.default_screen.clone()
        }
    }

    /// The library entries the filter lets through.
    pub fn filtered(&self) -> Vec<&Entry> {
        self.remote
            .library
            .iter()
            .filter(|e| match self.filter {
                Filter::All => true,
                Filter::Static => e.wallpaper.kind() == Kind::Static,
                Filter::Frames => e.wallpaper.kind() == Kind::Frames,
                Filter::Shader => e.wallpaper.kind() == Kind::Shader,
                Filter::Script => e.wallpaper.kind() == Kind::Script,
            })
            .collect()
    }

    /// Selection fallbacks: the wallpaper on the primary screen, then the
    /// first in the library.
    fn settle(&mut self) {
        if self
            .selected
            .as_ref()
            .is_none_or(|s| self.entry(s).is_none())
        {
            self.selected = self
                .primary()
                .map(|s| self.showing(s))
                .filter(|s| self.entry(s).is_some())
                .or_else(|| self.remote.library.first().map(|e| e.spec.clone()));
        }
        let screens = &self.remote.status.screens;
        if self
            .screen
            .as_ref()
            .is_none_or(|n| !screens.iter().any(|s| &s.name == n))
        {
            self.screen = self.primary().map(|s| s.name.clone());
        }
    }

    /// The accent per `docs/design.md`.
    fn accent_now(&self) -> Color32 {
        let spec = if let Some(c) = &self.customize {
            Some(c.spec.clone())
        } else {
            match self.tab {
                Tab::Library => self.selected.clone(),
                Tab::Screens => self
                    .screen
                    .as_deref()
                    .and_then(|n| self.screen_named(n))
                    .map(|s| self.showing(s)),
                Tab::Settings => self.primary().map(|s| self.showing(s)),
            }
        };
        spec.and_then(|s| self.entry(&s).map(|e| e.accent))
            .unwrap_or(theme::FALLBACK_ACCENT)
    }

    pub fn open_customize(&mut self, spec: &str, screen: Option<String>) {
        let from = self.tab;
        let target = screen.or_else(|| self.primary().map(|s| s.name.clone()));
        self.customize = Some(customize::State::new(self, spec, target, from));
    }

    pub fn toggle_pause(&mut self) {
        let request = if self.remote.status.paused {
            Request::Resume
        } else {
            Request::Pause
        };
        self.remote.send(Command::Request(request));
    }

    fn shortcuts(&mut self, ui: &Ui) {
        let nothing_focused = ui.memory(|m| m.focused().is_none());
        let (tab, escape, space) = ui.input_mut(|i| {
            let mut tab = None;
            for (key, t) in [
                (Key::Num1, Some(Tab::Library)),
                (Key::Num2, Some(Tab::Screens)),
                (Key::Num3, None),
                (Key::Num4, Some(Tab::Settings)),
            ] {
                if i.consume_key(Modifiers::COMMAND, key) {
                    tab = Some(t);
                }
            }
            let escape = i.consume_key(Modifiers::NONE, Key::Escape);
            let space = nothing_focused && i.consume_key(Modifiers::NONE, Key::Space);
            (tab, escape, space)
        });
        if let Some(Some(t)) = tab {
            self.tab = t;
            self.customize = None;
        }
        if escape {
            if let Some(c) = self.customize.take() {
                self.tab = c.from;
            } else {
                ui.memory_mut(|m| {
                    if let Some(id) = m.focused() {
                        m.surrender_focus(id);
                    }
                });
            }
        }
        if space && self.remote.is_up() {
            self.toggle_pause();
        }
    }

    fn drops(&mut self, ui: &Ui) {
        // egui hands over dropped files in one frame only: keep them even
        // while another import runs.
        let dropped: Vec<_> = ui.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .collect()
        });
        if !dropped.is_empty() {
            self.tab = Tab::Library;
            self.customize = None;
            self.dropped.extend(dropped);
        }
        if let Some(rx) = &self.importing {
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(_) => Err("Wallpaper check stopped".into()),
            };
            self.importing = None;
            self.remote.send(Command::Relist);
            self.import_note = Some(result.map(|n| match n {
                0 => "Those wallpapers are already in the library".into(),
                1 => "Added 1 wallpaper to the library".into(),
                n => format!("Added {n} wallpapers to the library"),
            }));
        }
        if self.dropped.is_empty() {
            return;
        }
        let dropped = std::mem::take(&mut self.dropped);
        let Some(profile) = self.remote.profile.clone() else {
            return;
        };
        let gpu = self.remote.config.gpu.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ui.ctx().clone();
        let worker = std::thread::Builder::new()
            .name("import".into())
            .spawn(move || {
                let result = crate::remote::import(&dropped, profile.library(), &gpu);
                let _ = tx.send(result);
                ctx.request_repaint();
            });
        self.import_note = Some(
            worker
                .map(|_| {
                    self.importing = Some(rx);
                    "Checking wallpapers…".into()
                })
                .map_err(|e| e.to_string()),
        );
    }

    /// Draws the whole app into `ui`.
    pub fn show(&mut self, ui: &mut Ui) {
        self.remote.poll();
        self.settle();
        self.previews.prefer(&self.remote.config.gpu);
        self.accent = self.accent_now();
        theme::set_accent(ui.ctx(), self.accent);
        if !self.diagnostics.export_open() {
            self.shortcuts(ui);
            self.drops(ui);
        }
        if self.tab == Tab::Settings {
            self.poll_terminal(ui.ctx());
        } else {
            self.terminal_checked = None;
        }
        #[cfg(windows)]
        if self.tab == Tab::Settings {
            if self
                .login_checked
                .is_none_or(|last| last.elapsed() >= std::time::Duration::from_secs(1))
            {
                self.refresh_login();
            }
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(1));
        } else {
            self.login_checked = None;
        }

        egui::Panel::top("header")
            .exact_size(56.0)
            .frame(
                Frame::new()
                    .fill(theme::BG)
                    .inner_margin(Margin::symmetric(32, 0)),
            )
            .show_separator_line(false)
            .show(ui, |ui| self.header(ui));
        egui::CentralPanel::default()
            .frame(Frame::new().fill(theme::BG))
            .show(ui, |ui| {
                // The header's 1px hairline.
                let r = ui.max_rect();
                ui.painter().hline(
                    r.x_range(),
                    r.top() + 0.5,
                    egui::Stroke::new(1.0, theme::HAIRLINE),
                );
                let connection_error = match &self.remote.link {
                    Link::Down(reason) if !self.remote.link.can_start() => Some(reason),
                    _ => None,
                };
                if let Some(error) = self.remote.start_failure.as_ref().or(connection_error) {
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.add_space(32.0);
                        ui.label(egui::RichText::new(error).color(theme::ERROR));
                        ui.add_space(32.0);
                    });
                }
                ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    if self.customize.is_some() {
                        customize::show(self, ui);
                    } else {
                        match self.tab {
                            Tab::Library => library::show(self, ui),
                            Tab::Screens => screens::show(self, ui),
                            Tab::Settings => settings::show(self, ui),
                        }
                    }
                });
                self.drop_overlay(ui);
            });
        let minimized = ui.input(|i| i.viewport().minimized == Some(true));
        if !minimized {
            self.previews.finish(ui.ctx());
        }
    }

    fn header(&mut self, ui: &mut Ui) {
        let rect = ui.max_rect();
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                // Wordmark: "ascii" in text, "mural" in accent.
                let font = theme::mono_semibold(14.0);
                let spacing = widgets::em(14.0, 0.02);
                let a = widgets::galley(ui, "ascii", font.clone(), theme::TEXT, spacing);
                let b = widgets::galley(ui, "mural", font, self.accent, spacing);
                let (r, resp) = ui.allocate_exact_size(
                    vec2(a.size().x + b.size().x, rect.height()),
                    Sense::hover(),
                );
                resp.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Label, true, "asciimural")
                });
                let y = r.center().y - a.size().y / 2.0;
                let aw = a.size().x;
                ui.painter().galley(pos2(r.left(), y), a, theme::TEXT);
                ui.painter().galley(pos2(r.left() + aw, y), b, self.accent);
                ui.add_space(28.0);

                let active = if self.customize.is_some() {
                    self.customize.as_ref().map(|c| c.from)
                } else {
                    Some(self.tab)
                };
                let tabs = [
                    ("Library", Some(Tab::Library)),
                    ("Screens", Some(Tab::Screens)),
                    ("Playlists", None),
                    ("Settings", Some(Tab::Settings)),
                ];
                for (i, (name, tab)) in tabs.into_iter().enumerate() {
                    if i > 0 {
                        ui.add_space(22.0);
                    }
                    let on = tab.is_some() && tab == active;
                    if widgets::tab(ui, name, on, tab.is_some(), self.accent, rect.height())
                        .clicked()
                        && let Some(t) = tab
                    {
                        self.tab = t;
                        self.customize = None;
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    self.header_status(ui);
                });
            },
        );
    }

    fn header_status(&mut self, ui: &mut Ui) {
        let up = self.remote.is_up();
        let (label, enabled) = match &self.remote.link {
            Link::Up if self.remote.status.paused => ("Resume", true),
            Link::Up => ("Pause", true),
            Link::Down(_) => ("Start", self.remote.link.can_start()),
            Link::Connecting => ("Start", false),
        };
        if widgets::button(ui, label, ButtonKind::Small, 34.0, 0.0, enabled).clicked() {
            if up {
                self.toggle_pause();
            } else {
                self.remote.send(Command::Start);
            }
        }
        ui.add_space(14.0);
        let n = self.remote.status.screens.len();
        let status = match &self.remote.link {
            Link::Up if self.remote.status.paused => "paused".to_owned(),
            Link::Up if n == 1 => "running on 1 screen".to_owned(),
            Link::Up => format!("running on {n} screens"),
            Link::Connecting => "connecting".to_owned(),
            Link::Down(_) => self.remote.link.label().to_owned(),
        };
        let font = theme::inter(13.0, Weight::Regular);
        let text = widgets::galley(ui, &status, font.clone(), theme::TEXT_2, 0.0);
        let dot = widgets::galley(ui, "\u{25cf} ", font.clone(), self.accent, 0.0);
        let size = vec2(text.size().x + dot.size().x, text.size().y);
        let (r, resp) = ui.allocate_exact_size(size, Sense::hover());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, &status));
        let dw = dot.size().x;
        ui.painter().galley(r.left_top(), dot, self.accent);
        ui.painter()
            .galley(r.left_top() + vec2(dw, 0.0), text, theme::TEXT_2);

        if let Some(notice) = self.remote.notice.clone() {
            ui.add_space(18.0);
            let max = (ui.available_width() - 20.0).max(80.0);
            let g = widgets::galley(ui, &notice, font, theme::ERROR, 0.0);
            let w = g.size().x.min(max);
            let (r, resp) = ui.allocate_exact_size(vec2(w, g.size().y), Sense::hover());
            ui.painter()
                .with_clip_rect(r)
                .galley(r.left_top(), g, theme::ERROR);
            resp.on_hover_text(notice);
        }
    }

    fn drop_overlay(&self, ui: &Ui) {
        let hovering = ui.input(|i| !i.raw.hovered_files.is_empty());
        if !hovering {
            return;
        }
        let r = ui.max_rect();
        let p = ui.painter();
        p.rect_filled(r, 0, Color32::from_black_alpha(220));
        p.rect_stroke(
            r.shrink(24.0),
            10,
            egui::Stroke::new(2.0, self.accent),
            egui::StrokeKind::Inside,
        );
        let g = widgets::galley(
            ui,
            "Drop .asc files to add them to the library",
            theme::inter(18.0, Weight::Bold),
            theme::TEXT,
            0.0,
        );
        widgets::paint(p, r.center(), Align2::CENTER_CENTER, g);
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
        if let Some(token) = self.remote.activation_token.take() {
            #[cfg(all(unix, not(target_os = "macos")))]
            {
                use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
                if let (Ok(display), Ok(window)) = (_frame.display_handle(), _frame.window_handle())
                    && let Err(e) =
                        asciimural_platform::manager::activate_wayland(display, window, &token)
                {
                    log::warn!("can't activate the manager: {e}");
                }
            }
            #[cfg(not(all(unix, not(target_os = "macos"))))]
            let _ = token; // Viewport restore/focus is native on Windows/macOS.
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::BG.to_normalized_gamma_f32()
    }
}

/// Whether two `wallpaper` settings pick the same wallpaper (`~/` paths
/// match their absolute form).
pub fn same_spec(a: &str, b: &str) -> bool {
    a == b || expand(a) == expand(b)
}

fn expand(spec: &str) -> String {
    match (spec.strip_prefix("~/"), directories::BaseDirs::new()) {
        (Some(rest), Some(dirs)) => dirs.home_dir().join(rest).to_string_lossy().into_owned(),
        _ => spec.to_owned(),
    }
}

/// "Live script · reacts to your mouse · 30 fps".
pub fn describe(w: &Wallpaper) -> String {
    use asciimural_core::asc::Input;
    let mut parts = vec![match w.kind() {
        Kind::Static => "Static picture".to_owned(),
        Kind::Frames => format!("Animation · {} frames", w.frames().len()),
        Kind::Script => "Live script".to_owned(),
        Kind::Shader => "Live shader".to_owned(),
    }];
    let mouse = w.meta.input.contains(&Input::Mouse);
    let keys = w.meta.input.contains(&Input::Keyboard);
    match (mouse, keys) {
        (true, true) => parts.push("reacts to your mouse and keys".into()),
        (true, false) => parts.push("reacts to your mouse".into()),
        (false, true) => parts.push("reads keys".into()),
        (false, false) => {}
    }
    if w.kind() != Kind::Static
        && let Some(fps) = w.fps()
    {
        parts.push(format!("{} fps", fps.round()));
    }
    parts.join(" · ")
}

/// This copy's terminal command setup (`docs/cli-path.md`).
fn terminal(
    profile: &asciimural_ipc::Profile,
) -> std::io::Result<asciimural_platform::cli_path::System> {
    Ok(asciimural_platform::cli_path::System::new(
        &std::env::current_exe()?,
        profile.portable(),
        profile.cli_path_record().map(std::path::Path::to_path_buf),
    ))
}

/// `~/.config/asciimural/config.toml` rather than the full path.
fn home_relative(path: &std::path::Path) -> String {
    if let Some(dirs) = directories::BaseDirs::new()
        && let Ok(rest) = path.strip_prefix(dirs.home_dir())
    {
        return format!("~/{}", rest.display());
    }
    path.display().to_string()
}
