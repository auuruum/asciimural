//! Each app screen at 1280×800 with a fixed daemon state and frozen
//! previews (`docs/design.md`, "egui implementation notes").
//!
//! Update the images after an intentional change with
//! `UPDATE_SNAPSHOTS=1 cargo test -p asciimural-ui --test screens`.

use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use asciimural_core::{Config, builtin};
use asciimural_ipc::{Request, ScreenArea, ScreenStatus, Status, WallpaperStatus};
use asciimural_ui::{App, Clock, Command, Entry, Remote, Tab};
use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;
use egui_kittest::{Harness, SnapshotOptions};

fn screen(
    id: u32,
    name: &str,
    (w, h): (u32, u32),
    (x, y): (i32, i32),
    wallpaper: &str,
) -> ScreenStatus {
    ScreenStatus {
        id,
        name: name.into(),
        description: String::new(),
        width: w,
        height: h,
        area: Some(ScreenArea {
            x,
            y,
            width: w,
            height: h,
        }),
        refresh_mhz: Some(if id == 2 { 144_000 } else { 60_000 }),
        wallpaper: Some(WallpaperStatus {
            selection: wallpaper.into(),
            name: wallpaper.into(),
            error: false,
            kind: None,
            warning: None,
        }),
        renderer: None,
        covered: false,
        fps: 12.0,
        heavy: None,
    }
}

fn app() -> App {
    let status = Status {
        paused: false,
        screens: vec![
            screen(1, "HDMI-A-1", (1080, 1920), (0, 0), "moon"),
            screen(2, "DP-1", (1920, 1080), (1080, 420), "fire"),
            screen(3, "DP-2", (1920, 1080), (3000, 420), "fire"),
        ],
    };
    let library = builtin::names()
        .map(|n| Entry::new(n.into(), true, builtin::get(n).unwrap()))
        .collect();
    let remote = Remote::fixed(status, Config::STARTER, library);
    let mut app = App::new(remote, Clock::Frozen(Instant::now()));
    // The same on every machine.
    app.autostart = false;
    app.autostart_supported = true;
    app.autostart_hint = None;
    app.config_path = "~/.config/asciimural/config.toml".into();
    app
}

/// One GPU test at a time: lavapipe on CI crashes when several devices
/// render at once.
static GPU: Mutex<()> = Mutex::new(());

fn gpu() -> MutexGuard<'static, ()> {
    GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn harness(app: App) -> Harness<'static, App> {
    harness_sized(app, 800.0)
}

/// Taller windows reach controls below the fold.
fn harness_sized(app: App, height: f32) -> Harness<'static, App> {
    Harness::builder()
        .with_size([1280.0, height])
        .with_context_setup(asciimural_ui::setup)
        .wgpu()
        .build_eframe(|_| app)
}

fn snapshot(h: &mut Harness<'_, App>, name: &str) {
    h.run();
    // Font rasterization differs slightly between GPU drivers.
    h.snapshot_options(
        name,
        &SnapshotOptions::new().threshold(1.5).max_failed_pixels(200),
    );
}

#[test]
fn library() {
    let _gpu = gpu();
    let mut h = harness(app());
    snapshot(&mut h, "library");
}

#[test]
fn screens() {
    let _gpu = gpu();
    let mut a = app();
    a.tab = Tab::Screens;
    a.screen = Some("DP-1".into());
    let mut h = harness(a);
    snapshot(&mut h, "screens");
}

#[test]
fn customize() {
    let _gpu = gpu();
    let mut h = harness(app());
    h.run();
    h.get_by_role_and_label(Role::Button, "Customize").click();
    snapshot(&mut h, "customize");
}

#[test]
fn settings() {
    let _gpu = gpu();
    let mut a = app();
    a.tab = Tab::Settings;
    let mut h = harness(a);
    snapshot(&mut h, "settings");
}

#[test]
fn a_setting_is_sent_to_the_daemon_and_shown_at_once() {
    let _gpu = gpu();
    let mut a = app();
    a.tab = Tab::Settings;
    let mut h = harness(a);
    h.run();
    h.get_by_role_and_label(Role::RadioButton, "Frame rate cap: 144")
        .click();
    h.get_by_label("Save battery").click();
    h.run();
    let app = h.state();
    assert_eq!(app.remote.config.playback.fps_cap, 144);
    assert!(!app.remote.config.playback.save_battery);
    assert_eq!(app.remote.sent.len(), 2);
}

#[test]
fn tiles_select_and_set_wallpapers() {
    let _gpu = gpu();
    let mut h = harness(app());
    h.run();
    h.get_by_role_and_label(Role::ListItem, "Donut").click();
    h.run();
    assert_eq!(h.state().selected.as_deref(), Some("donut"));
    h.get_by_role_and_label(Role::Button, "Set on all screens")
        .click();
    h.run();
    let sent = &h.state().remote.sent;
    assert!(matches!(
        sent.last(),
        Some(Command::Request(Request::Set { wallpaper, screen: None })) if wallpaper == "donut"
    ));
}

#[test]
fn keyboard_shortcuts_switch_tabs_and_pause() {
    let _gpu = gpu();
    let mut h = harness(app());
    h.run();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Num4);
    h.run();
    assert_eq!(h.state().tab, Tab::Settings);
    h.key_press(egui::Key::Space);
    h.run();
    assert!(h.state().remote.status.paused);
    assert!(matches!(
        h.state().remote.sent.last(),
        Some(Command::Request(Request::Pause))
    ));
}

#[test]
fn customize_applies_to_its_screen() {
    let _gpu = gpu();
    let mut a = app();
    a.tab = Tab::Screens;
    a.screen = Some("DP-2".into());
    let mut h = harness_sized(a, 1100.0);
    h.run();
    h.get_by_role_and_label(Role::Button, "Customize").click();
    h.run();
    h.get_by_label("Lens").click();
    h.run();
    h.get_by_role_and_label(Role::Button, "Apply to DP-2")
        .click();
    h.run();
    let Some(Command::Edit(edit)) = h.state().remote.sent.last().cloned() else {
        panic!("no edit sent");
    };
    let text = format!("{edit:?}");
    assert!(
        text.contains("DP-2") && text.contains("lens: true"),
        "{text}"
    );
    let config = &h.state().remote.config;
    assert!(config.screen("DP-2").effects.lens);
    assert!(!config.screen("DP-1").effects.lens);
}
