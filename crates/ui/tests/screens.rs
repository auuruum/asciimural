//! Each app screen at 1280×800 with a fixed daemon state and frozen
//! previews (`docs/design.md`, "egui implementation notes").
//!
//! Update the images after an intentional change with
//! `UPDATE_SNAPSHOTS=1 cargo test -p asciimural-ui --test screens`.

use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use asciimural_core::config::DEFAULT_WALLPAPER;
use asciimural_core::{Config, builtin};
use asciimural_ipc::{
    AdapterMemory, MemorySegment, ProcessUsage, Renderer, Request, ScreenAdapter, ScreenArea,
    ScreenStatus, Status, VideoMemory, VideoState, WallpaperStatus,
};
use asciimural_ui::{App, Clock, Command, Entry, Remote, Tab};
use egui::accesskit::Role;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::{Harness, SnapshotOptions};

fn screen(
    id: u32,
    name: &str,
    (w, h): (u32, u32),
    (x, y): (i32, i32),
    wallpaper: &str,
) -> ScreenStatus {
    ScreenStatus {
        primary: false,
        assignment_warning: None,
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
        gpu: None,
        gpu_problem: None,
        covered: false,
        fps: 12.0,
        heavy: None,
    }
}

fn segment(used_mib: u64, budget_mib: Option<u64>) -> Option<MemorySegment> {
    Some(MemorySegment {
        used_bytes: used_mib << 20,
        budget_bytes: budget_mib.map(|n| n << 20),
    })
}

fn usage(pid: u32, cpu: f64, ram_mib: u64, video: VideoMemory) -> ProcessUsage {
    ProcessUsage {
        pid,
        cpu_percent: Some(cpu),
        memory_bytes: Some(ram_mib << 20),
        video_driver_bytes: video.local(),
        video: Some(video),
    }
}

fn measured(adapters: Vec<AdapterMemory>) -> VideoMemory {
    VideoMemory {
        state: VideoState::Measured,
        detail: None,
        adapters,
    }
}

fn unmeasured(state: VideoState, why: &str) -> VideoMemory {
    VideoMemory {
        state,
        detail: Some(why.into()),
        adapters: vec![],
    }
}

const GEFORCE: &str = "NVIDIA GeForce RTX 4060";

fn on(name: &str, local: Option<MemorySegment>, non_local: Option<MemorySegment>) -> AdapterMemory {
    AdapterMemory {
        id: name.into(),
        name: name.into(),
        source: "dxgi".into(),
        local,
        non_local,
    }
}

fn adapter(name: &str, backend: &str, kind: &str) -> Option<ScreenAdapter> {
    Some(ScreenAdapter {
        name: name.into(),
        backend: backend.into(),
        kind: kind.into(),
    })
}

fn app() -> App {
    let status = Status {
        desktop_error: None,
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
    // The same wallpapers as in `status`, whatever the default is.
    let mut config = Config::parse(Config::STARTER).unwrap().config;
    config.default_screen.wallpaper = "fire".into();
    let starter = Config::STARTER.replace(DEFAULT_WALLPAPER, "fire");
    assert_eq!(Config::parse(&starter).unwrap().config, config);
    let settings = format!("{starter}\n[screens.HDMI-A-1]\nwallpaper = 'moon'\n");
    let mut remote = Remote::fixed(status, &settings, library);
    let daemon = usage(
        42,
        1.2,
        168,
        measured(vec![on(GEFORCE, segment(76, None), None)]),
    );
    let own = measured(vec![on(GEFORCE, segment(32, None), None)]);
    remote.app_usage = Some(usage(43, 2.0, 128, own));
    remote.resources = Some(asciimural_ipc::Resources {
        daemon,
        gpu: Some("NVIDIA GeForce RTX 4060 (Vulkan)".into()),
        software: None,
        video_bytes: 75 << 20,
        screens: remote
            .status
            .screens
            .iter()
            .map(|s| asciimural_ipc::ScreenUsage {
                id: s.id,
                name: s.name.clone(),
                wallpaper: s.wallpaper.clone(),
                renderer: Some(asciimural_ipc::Renderer::Gpu),
                adapter: adapter(GEFORCE, "vulkan", "discrete"),
                software: false,
                fps_target: 12.0,
                fps: 12.0,
                cpu_percent: 0.4,
                frame_cpu_ms: 0.12,
                frame_gpu_ms: Some(0.01),
                video_bytes: 25 << 20,
                heavy: None,
            })
            .collect(),
    });
    let mut app = App::new(remote, Clock::Frozen(Instant::now()));
    // The same on every machine; platform variants opt in explicitly.
    app.windows_input = false;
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
fn offline_library_previews_imported_wallpapers_without_selecting_them_for_playback() {
    let _gpu = gpu();
    let mut a = app();
    a.remote.link = asciimural_ui::Link::Down("not running".into());
    a.remote.status.screens.clear();
    let text = include_str!("../../../examples/moon.asc").replace("Moon", "Imported Moon");
    // Stable across OSes; this is a fixed library entry, not a path we open.
    let spec = "portable library/月 moon.asc";
    a.remote.library.insert(
        0,
        Entry::new(
            spec.into(),
            false,
            asciimural_core::Wallpaper::parse(&text).unwrap().wallpaper,
        ),
    );
    let settings = a.remote.settings.clone();
    let mut h = harness(a);
    h.run();
    h.get_by_role_and_label(Role::ListItem, "Imported Moon")
        .click();
    h.run();
    assert_eq!(h.state().selected.as_deref(), Some(spec));
    assert!(h.state().remote.sent.is_empty());
    assert_eq!(h.state().remote.settings, settings);
    h.get_by_role_and_label(Role::Button, "Start");
    snapshot(&mut h, "offline_imported_library");
}

#[test]
fn connecting_and_occupied_endpoints_disable_start_without_hiding_the_library() {
    use asciimural_ui::Link;
    let _gpu = gpu();
    let mut results = egui_kittest::SnapshotResults::new();
    for (name, link, status, explanation) in [
        ("manager_connecting", Link::Connecting, "connecting", None),
        (
            "daemon_busy",
            Link::Down("daemon busy: try again shortly".into()),
            "daemon busy",
            Some("daemon busy: try again shortly"),
        ),
        (
            "incompatible_daemon",
            Link::Down("IPC version mismatch: client speaks 3, daemon speaks 2".into()),
            "incompatible daemon",
            Some("IPC version mismatch: client speaks 3, daemon speaks 2"),
        ),
    ] {
        let mut a = app();
        a.remote.link = link;
        a.remote.status.screens.clear();
        let mut h = harness(a);
        h.run();
        h.get_by_role_and_label(Role::Status, status);
        assert!(
            h.get_by_role_and_label(Role::Button, "Start")
                .accesskit_node()
                .is_disabled()
        );
        h.get_by_role_and_label(Role::ListItem, "Donut");
        if let Some(explanation) = explanation {
            h.get_by_label(explanation);
        }
        assert!(h.state().remote.sent.is_empty());
        snapshot(&mut h, name);
        results.extend_harness(&mut h);
    }
    results.unwrap();
}

#[test]
fn desktop_ownership_conflict_keeps_the_library_available() {
    let _gpu = gpu();
    let mut a = app();
    let explanation = "Another asciimural profile owns this desktop. Quit that profile before starting this one. Offline work is still available.";
    a.remote.link = asciimural_ui::Link::Down("not running".into());
    a.remote.status.screens.clear();
    a.remote.start_failure = Some(explanation.into());
    let mut h = harness(a);
    h.run();
    h.get_by_label(explanation);
    h.get_by_role_and_label(Role::Button, "Start");
    h.get_by_role_and_label(Role::ListItem, "Donut");
    snapshot(&mut h, "desktop_ownership_conflict");
}

#[test]
fn desktop_error() {
    let _gpu = gpu();
    let mut a = app();
    a.tab = Tab::Screens;
    a.remote.status.screens.clear();
    a.remote.status.desktop_error = Some(
        "No safe Explorer desktop. Use the standard Windows shell and restart the daemon.".into(),
    );
    snapshot(&mut harness(a), "desktop_error");
}

#[test]
fn screens() {
    let _gpu = gpu();
    let mut a = app();
    a.tab = Tab::Screens;
    a.screen = Some("DP-1".into());
    a.remote.status.screens[1].heavy = Some(asciimural_ipc::Heavy {
        reason: asciimural_ipc::HeavyReason::Busy,
        detail: "Drawing takes 7.5% of one core".into(),
    });
    let mut h = harness(a);
    snapshot(&mut h, "screens");
}

#[test]
fn wallpaper_failure_has_a_remedy_only_on_its_screen_without_a_notification() {
    let _gpu = gpu();
    let mut a = app();
    a.tab = Tab::Screens;
    a.screen = Some("DP-1".into());
    let broken = a.remote.status.screens[1].wallpaper.as_mut().unwrap();
    broken.error = true;
    broken.warning = Some("The wallpaper script exceeded its time limit.".into());
    let mut h = harness(a);
    h.run();
    let warning = "DP-1: The wallpaper script exceeded its time limit.";
    let remedy =
        "Choose another wallpaper for this screen, or check its source and renderer settings.";
    h.get_by_label(warning);
    h.get_by_label(remedy);
    snapshot(&mut h, "wallpaper_warning_without_notification");

    // DP-2 shows the same wallpaper but is healthy.
    h.get_by_label("DP-2").click();
    h.run();
    assert!(h.query_by_label(warning).is_none());
    assert!(h.query_by_label(remedy).is_none());
}

#[test]
fn windows_picker_follows_output_names_across_primary_changes() {
    let _gpu = gpu();
    let mut a = app();
    a.tab = Tab::Screens;
    let left = "W-559aead08264d579";
    let right = "W-df7e70e5021544f4";
    a.remote.status.screens = vec![
        screen(1, left, (1080, 1920), (-1080, 0), "fire"),
        screen(2, right, (1920, 1080), (0, 0), "fire"),
    ];
    a.remote.status.screens[1].primary = true;
    let mut h = harness(a);
    h.run();
    assert_eq!(h.state().screen.as_deref(), Some(right));
    h.get_by_label(left).click();
    h.run();
    h.get_by_label(&format!("Show Moon on {left}")).click();
    h.run();
    assert!(matches!(h.state().remote.sent.last(),
        Some(Command::Request(Request::Set {screen:Some(name),wallpaper,..})) if name==left && wallpaper=="moon"));
    let screens = &mut h.state_mut().remote.status.screens;
    screens[0].primary = true;
    screens[1].primary = false;
    screens.swap(0, 1);
    h.run();
    assert_eq!(h.state().screens_showing("moon"), [left]);
    assert_eq!(h.state().primary().unwrap().name, left);
    h.get_by_label(right).click();
    h.run();
    assert_eq!(h.state().screen.as_deref(), Some(right));
    h.state_mut().remote.status.screens.remove(0);
    h.run();
    assert_eq!(h.state().screen.as_deref(), Some(left));
}

#[test]
fn ambiguous_monitor_uses_defaults_and_only_allows_global_assignment() {
    let _gpu = gpu();
    let mut a = app();
    a.tab = Tab::Screens;
    let mut unknown = screen(1, "Unknown-1", (1920, 1080), (0, 0), "fire");
    unknown.primary = true;
    unknown.assignment_warning = Some(
        "Windows couldn't identify this display uniquely. Using defaults; reconnect the display to assign a wallpaper.".into(),
    );
    a.remote.status.screens = vec![
        unknown,
        screen(2, "W-df7e70e5021544f4", (1080, 1920), (-1080, 0), "fire"),
    ];
    a.remote = Remote::fixed(
        a.remote.status,
        "[screens.default]\nwallpaper='fire'\n[screens.Unknown-1]\nwallpaper='moon'",
        a.remote.library,
    );
    let mut h = harness(a);
    h.run();
    assert!(h.state().screens_showing("moon").is_empty());
    snapshot(&mut h, "ambiguous_monitor");
    h.get_by_label("Show Moon on Unknown-1").click();
    h.run();
    h.get_by_label("Customize").click();
    h.run();
    assert!(h.state().customize.is_none());
    assert!(h.state().remote.sent.is_empty());
    h.get_by_label("Use on all screens").click();
    h.run();
    assert!(matches!(
        h.state().remote.sent.last(),
        Some(Command::Request(Request::Set { wallpaper, screen: None, .. })) if wallpaper == "fire"
    ));
}

#[test]
fn library_cannot_customize_an_ambiguous_primary() {
    let _gpu = gpu();
    let mut a = app();
    let primary = &mut a.remote.status.screens[1];
    primary.primary = true;
    primary.name = "Unknown-1".into();
    primary.assignment_warning = Some("Using defaults".into());
    let mut h = harness(a);
    h.run();
    h.get_by_role_and_label(Role::Button, "Customize").click();
    h.run();
    assert!(h.state().customize.is_none());
}

#[test]
fn fullscreen_picker_uses_new_selection_before_the_next_frame() {
    let _gpu = gpu();
    let mut a = app();
    a.tab = Tab::Screens;
    a.screen = Some("DP-1".into());
    a.remote.status.screens[1].covered = true;
    let mut h = harness(a);
    h.run();
    h.get_by_label("Show Planet on DP-1").click();
    h.run();
    assert_eq!(h.state().screens_showing("planet"), ["DP-1"]);

    // No frame or IPC round trip between these clicks.
    h.get_by_label("Use on all screens").click();
    h.run();
    assert!(matches!(
        h.state().remote.sent.last(),
        Some(Command::Request(Request::Set { wallpaper, screen: None, .. })) if wallpaper == "planet"
    ));
    assert_eq!(
        h.state().screens_showing("planet"),
        ["HDMI-A-1", "DP-1", "DP-2"]
    );
}

#[test]
fn paused_picker_uses_saved_assignments_not_the_last_frames() {
    let mut a = app();
    a.remote.status.paused = true;
    a.remote.status.screens[2].covered = true;
    a.remote = Remote::fixed(
        a.remote.status,
        "[screens.default]\nwallpaper = 'planet'\n[screens.DP-1]\nwallpaper = 'donut'",
        a.remote.library,
    );
    assert_eq!(a.screens_showing("planet"), ["HDMI-A-1", "DP-2"]);
    assert_eq!(a.screens_showing("donut"), ["DP-1"]);
    assert!(a.screens_showing("fire").is_empty());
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
fn shader_parameters() {
    let _gpu = gpu();
    let mut a = app();
    a.selected = Some("planet".into());
    let mut h = harness(a);
    h.run();
    h.get_by_role_and_label(Role::Button, "Customize").click();
    snapshot(&mut h, "shader");
}

#[test]
fn apply_and_reset_shader_parameters() {
    let _gpu = gpu();
    let mut a = app();
    a.selected = Some("planet".into());
    let mut h = harness_sized(a, 1500.0);
    h.run();
    h.get_by_role_and_label(Role::Button, "Customize").click();
    h.run();
    h.get_by_label("Palette: dusk").click();
    h.get_by_label("Renderer: CPU").click();
    h.run();
    assert!(h.state().remote.config.params_for("planet").is_none());
    h.get_by_label("Apply to HDMI-A-1").click();
    h.run();
    let c = &h.state().remote.config;
    assert_eq!(
        c.params_for("planet").unwrap()["palette"].as_str(),
        Some("dusk")
    );
    assert_eq!(
        c.renderer_for("HDMI-A-1"),
        asciimural_core::config::RendererMode::Cpu
    );
    h.get_by_label("Reset to defaults").click();
    h.run();
    h.get_by_label("Apply to HDMI-A-1").click();
    h.run();
    assert!(
        h.state()
            .remote
            .config
            .params_for("planet")
            .is_none_or(|t| !t.contains_key("palette"))
    );
}

#[test]
fn settings() {
    let _gpu = gpu();
    let mut a = app();
    a.tab = Tab::Settings;
    let mut h = harness(a);
    snapshot(&mut h, "settings");
}

/// A hybrid computer, whatever GPUs this one has.
fn hybrid(gpu: &str) -> App {
    let mut a = app();
    a.tab = Tab::Settings;
    a.gpus = vec![
        "Intel(R) Iris(R) Xe Graphics".into(),
        "NVIDIA GeForce RTX 4060 Laptop GPU".into(),
    ];
    let settings = a.remote.settings.clone();
    let settings = settings.replace("gpu = \"auto\"", &format!("gpu = \"{gpu}\""));
    let resources = a.remote.resources.take();
    a.remote = Remote::fixed(a.remote.status, &settings, a.remote.library);
    a.remote.resources = resources;
    a
}

#[test]
fn a_gpu_is_chosen_by_name_and_sent_without_the_renderer() {
    use asciimural_core::config::{GpuPreference, RendererMode};
    let _gpu = gpu();
    let mut h = harness(hybrid("auto"));
    h.run();
    h.get_by_label("GPU: Automatic").click();
    snapshot(&mut h, "settings_gpu_choices");
    assert!(h.state().remote.sent.is_empty(), "opening changes nothing");
    h.get_by_label("GPU: NVIDIA GeForce RTX 4060 Laptop GPU")
        .click();
    h.run();
    let name = "NVIDIA GeForce RTX 4060 Laptop GPU";
    let named = GpuPreference::Named(name.into());
    let remote = &h.state().remote;
    assert_eq!(remote.sent.len(), 1);
    assert_eq!(remote.config.gpu, named);
    assert_eq!(remote.config.renderer, RendererMode::Auto);
    // Closed again; the same choice changes nothing.
    assert!(h.query_by_label("GPU: Power saving").is_none());
    h.get_by_role_and_label(Role::Button, &format!("GPU: {name}"))
        .click();
    h.run();
    h.get_by_role_and_label(Role::RadioButton, &format!("GPU: {name}"))
        .click();
    h.run();
    assert_eq!(h.state().remote.sent.len(), 1);
    for (choice, gpu) in [
        ("Power saving", GpuPreference::PowerSaving),
        ("High performance", GpuPreference::HighPerformance),
        ("Automatic", GpuPreference::Auto),
    ] {
        let current = h.state().remote.config.gpu.clone();
        h.get_all_by_role(Role::Button)
            .find(|n| {
                n.accesskit_node()
                    .label()
                    .is_some_and(|l| l.starts_with("GPU: "))
            })
            .unwrap()
            .click();
        h.run();
        h.get_by_role_and_label(Role::RadioButton, &format!("GPU: {choice}"))
            .click();
        h.run();
        assert_ne!(h.state().remote.config.gpu, current);
        assert_eq!(h.state().remote.config.gpu, gpu);
    }
}

#[test]
fn a_missing_gpu_stays_chosen_and_is_explained() {
    let _gpu = gpu();
    let mut a = hybrid("AMD Radeon RX 7600M XT");
    let why = "the GPU \"AMD Radeon RX 7600M XT\" was not found (found: \
               Intel(R) Iris(R) Xe Graphics, NVIDIA GeForce RTX 4060 Laptop GPU)";
    for id in [0, 1] {
        a.remote.status.screens[id].gpu_problem = Some(why.into());
    }
    let mut h = harness_sized(a, 1000.0);
    h.run();
    h.get_by_label(&format!("HDMI-A-1, DP-1: {why}"));
    h.get_by_label("GPU: AMD Radeon RX 7600M XT").click();
    snapshot(&mut h, "settings_gpu_missing");
    assert!(h.state().remote.sent.is_empty());
}

#[test]
fn screens_on_different_gpus_name_their_own() {
    let _gpu = gpu();
    let mut a = hybrid("auto");
    let names = [
        "Intel(R) Iris(R) Xe Graphics (Dx12, IntegratedGpu)",
        "NVIDIA GeForce RTX 4060 Laptop GPU (Dx12, DiscreteGpu)",
    ];
    let iris = "Intel(R) Iris(R) Xe Graphics";
    let geforce = "NVIDIA GeForce RTX 4060 Laptop GPU";
    let r = a.remote.resources.as_mut().unwrap();
    r.gpu = Some(names.join(", "));
    r.daemon.video = Some(measured(vec![
        on(iris, segment(41, Some(7168)), segment(0, Some(512))),
        on(geforce, segment(35, Some(7396)), segment(12, Some(15_800))),
    ]));
    r.screens[0].adapter = adapter(iris, "dx12", "integrated");
    r.screens[1].adapter = adapter(geforce, "dx12", "discrete");
    r.screens[2].adapter = adapter(geforce, "vulkan", "discrete");
    let mut h = harness_sized(a, 1200.0);
    h.run();
    h.get_by_label(&format!("{iris} · DirectX 12 · integrated"));
    h.get_by_label(&format!("{geforce} · Vulkan · discrete"));
    h.get_by_label(&format!(
        "{geforce}: 35 of 7396 MiB local · 12 of 15800 MiB non-local"
    ));
    snapshot(&mut h, "settings_two_gpus");
}

#[test]
fn resources_tell_zero_estimates_and_missing_measurements_apart() {
    let _gpu = gpu();
    let mut a = app();
    a.tab = Tab::Settings;
    let r = a.remote.resources.as_mut().unwrap();
    r.daemon = usage(
        42,
        1.2,
        168,
        unmeasured(
            VideoState::Unavailable,
            "the driver has no memory counters for GeForce",
        ),
    );
    r.software = Some("llvmpipe (Vulkan, software)".into());
    r.video_bytes = 25 << 20;
    // Software, the CPU alone, and a GPU that hasn't drawn yet.
    r.screens[0].renderer = Some(Renderer::Cpu);
    r.screens[0].software = true;
    r.screens[0].adapter = adapter("llvmpipe", "vulkan", "software");
    r.screens[0].frame_gpu_ms = None;
    r.screens[1].renderer = Some(Renderer::Cpu);
    r.screens[1].adapter = None;
    r.screens[1].frame_gpu_ms = None;
    for s in &mut r.screens {
        s.video_bytes = 0;
    }
    // This app's window has no GPU: that is measured, and zero.
    a.remote.app_usage = Some(usage(43, 2.0, 128, measured(vec![])));
    let mut h = harness_sized(a, 1200.0);
    h.run();
    h.get_by_label("Daemon: 1.2% CPU · 168 MiB RAM · ~25 MiB VRAM");
    h.get_by_label("App: 2.0% CPU · 128 MiB RAM · 0 MiB VRAM");
    h.get_by_label("No VRAM measurement: the driver has no memory counters for GeForce");
    h.get_by_label("llvmpipe · Vulkan · software");
    snapshot(&mut h, "settings_resources_unmeasured");
}

#[test]
fn the_gpu_choice_is_kept_offline_and_with_the_cpu_renderer() {
    let _gpu = gpu();
    let mut a = hybrid("power-saving");
    let settings = a
        .remote
        .settings
        .replace("renderer = \"auto\"", "renderer = \"cpu\"");
    a.remote = Remote::fixed(a.remote.status, &settings, a.remote.library);
    a.remote.link = asciimural_ui::Link::Down("not running".into());
    a.remote.status.screens.clear();
    let mut h = harness(a);
    h.run();
    h.get_by_label("GPU: Power saving").click();
    snapshot(&mut h, "settings_gpu_offline");
    assert!(h.query_by_label("GPU: Automatic").is_none(), "disabled");
}

#[test]
fn windows_settings_and_customize_keep_imported_keyboard_permissions() {
    let _gpu = gpu();
    let permissions = "enabled = true\nallow = ['moon'] # imported";
    let make = |tab| {
        let mut a = app();
        a.windows_input = true;
        a.tab = tab;
        let settings = a
            .remote
            .settings
            .replace("enabled = false\nallow = []", permissions);
        a.remote = Remote::fixed(a.remote.status, &settings, a.remote.library);
        let moon = a
            .remote
            .library
            .iter_mut()
            .find(|e| e.name == "Moon")
            .unwrap();
        std::sync::Arc::make_mut(&mut moon.wallpaper).meta.input =
            vec![asciimural_core::asc::Input::Keyboard];
        harness(a)
    };
    let mut h = make(Tab::Settings);
    let hint = "Windows never sends keys to wallpapers. Saved permissions are kept.";
    let check = |h: &mut Harness<'_, App>, label: &str| {
        h.run();
        h.get_by_label(label).scroll_to_me();
        h.run();
        let switch = h.get_by_role_and_label(Role::Switch, label);
        assert!(switch.accesskit_node().is_disabled());
        assert_eq!(switch.accesskit_node().description().as_deref(), Some(hint));
        assert_eq!(
            switch.accesskit_node().toggled(),
            Some(egui::accesskit::Toggled::False)
        );
    };
    check(&mut h, "Allow keyboard input");
    snapshot(&mut h, "windows_mouse_keyboard");
    assert!(h.state().remote.sent.is_empty());
    let mut results = h.take_snapshot_results();
    drop(h);
    let mut h = make(Tab::Library);
    h.run();
    h.get_by_role_and_label(Role::Button, "Customize").click();
    check(&mut h, "Keyboard input");
    snapshot(&mut h, "windows_customize_keyboard");
    h.get_by_label("Reset").scroll_to_me();
    h.run();
    h.get_by_label("Reset").click();
    h.get_by_label("Apply to HDMI-A-1").click();
    h.run();
    assert!(h.state().remote.config.keyboard.allows("moon"));
    assert!(matches!(
        h.state().remote.sent.last(),
        Some(Command::Edit(_))
    ));
    assert!(h.state().remote.settings.contains(permissions));
    results.extend_harness(&mut h);
    results.unwrap();
}

fn offline_diagnostics() -> (
    tempfile::TempDir,
    Harness<'static, App>,
    std::sync::mpsc::Receiver<()>,
) {
    use std::{fs, thread};

    #[cfg(unix)]
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    #[cfg(windows)]
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let exe = path.join("private-user 墨.exe");
    fs::write(&exe, []).unwrap();
    fs::write(path.join("portable.flag"), []).unwrap();
    let profile = asciimural_ipc::Profile::for_executable(&exe, Some(path.join("ipc"))).unwrap();
    fs::create_dir(profile.config().parent().unwrap()).unwrap();
    fs::write(profile.config(), "renderer = 'private-setting'").unwrap();
    // A file where the directory belongs makes the library check unavailable.
    fs::write(profile.library(), "private-wallpaper").unwrap();
    let mut a = app().with_diagnostics_profile(profile);
    a.tab = Tab::Settings;
    a.remote.link = asciimural_ui::Link::Down("not running".into());
    a.remote.status.screens.clear();
    a.remote.disk_error = Some("invalid TOML".into());
    let (wake, ready) = std::sync::mpsc::channel();
    let ui_thread = thread::current().id();
    let mut h = Harness::builder()
        .with_size([1280.0, 800.0])
        .allow_missing_glyphs() // Match the native app for user-selected paths.
        .with_render_cursor(false)
        .with_context_setup(move |ctx| {
            asciimural_ui::setup(ctx);
            ctx.set_repaint_observer(move |_| {
                if thread::current().id() != ui_thread {
                    let _ = wake.send(());
                }
            });
        })
        .wgpu()
        .build_eframe(|_| a);
    h.run();
    let run = h.get_by_role_and_label(Role::Button, "Run diagnostics");
    assert!(!run.accesskit_node().is_disabled());
    run.click();
    h.step();
    ready
        .recv_timeout(std::time::Duration::from_secs(8))
        .unwrap();
    h.run();
    (dir, h, ready)
}

fn diagnostics_snapshot(h: &mut Harness<'_, App>, name: &str) {
    h.run();
    // The report shows the real OS and architecture. Allow for those glyphs
    // to change on the Windows and macOS CI runners, but not the layout.
    h.snapshot_options(
        name,
        &SnapshotOptions::new()
            .threshold(1.5)
            .max_failed_pixels(egui_kittest::OsThreshold::new(200).windows(400).macos(400)),
    );
}

#[test]
fn diagnostics_are_available_without_a_daemon_or_valid_config() {
    let _gpu = gpu();
    let (dir, mut h, _) = offline_diagnostics();
    h.get_by_label("config · invalid · error");
    h.get_by_label("library · unavailable · warning");
    h.get_by_label("ipc · offline · info");
    h.get_by_label("Review config.toml for invalid values or TOML syntax. Use a regular UTF-8 file of at most 128 KiB.");
    assert!(!dir.path().join("ipc").exists());
    diagnostics_snapshot(&mut h, "diagnostics_offline");
}

#[test]
fn export_only_writes_a_new_file_after_confirmation() {
    use std::{fs, path::Path, time::Duration};

    fn enter_destination(h: &mut Harness<'_, App>, path: &Path) {
        h.get_by_role_and_label(Role::TextInput, "Report destination")
            .set_text_value_accesskit(path.to_str().unwrap());
        h.run();
    }

    let _gpu = gpu();
    let (dir, mut h, ready) = offline_diagnostics();
    let path = dir.path().join("sanitized report 墨.txt");
    h.get_by_label("Export report").click();
    diagnostics_snapshot(&mut h, "diagnostics_export");
    enter_destination(&mut h, &path);
    assert!(!path.exists());
    h.get_by_label("Cancel").click();
    h.run();
    assert!(!path.exists());
    assert!(h.query_by_label("Save report").is_none());

    fs::write(&path, "Keep my existing file").unwrap();
    h.get_by_label("Export report").click();
    h.run();
    enter_destination(&mut h, &path);
    h.get_by_label("Save report").click();
    h.step();
    ready.recv_timeout(Duration::from_secs(8)).unwrap();
    h.run();
    h.get_by_label("That file already exists. Choose a new filename.");
    assert_eq!(fs::read_to_string(&path).unwrap(), "Keep my existing file");

    diagnostics_snapshot(&mut h, "diagnostics_export_failed");
    let new_path = dir.path().join("new report 墨.txt");
    h.get_by_label("Export report").click();
    h.run();
    enter_destination(&mut h, &new_path);
    h.get_by_label("Save report").click();
    h.step();
    ready.recv_timeout(Duration::from_secs(8)).unwrap();
    h.run();
    h.get_by_label("Report exported.");
    h.get_by_label("Copy report").click();
    h.step();
    let [egui::OutputCommand::CopyText(copied)] = h.output().platform_output.commands.as_slice()
    else {
        panic!("expected one explicit clipboard write");
    };
    assert_eq!(fs::read_to_string(new_path).unwrap(), *copied);
    assert!(!copied.contains("private-"));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 5);
}

#[test]
fn windows_login_states_are_visible_without_a_daemon_or_valid_config() {
    use asciimural_platform::login::State;
    let _gpu = gpu();
    let mut results = egui_kittest::SnapshotResults::new();
    for (name, state, on, available, explanation) in [
        (
            "off",
            Ok(State::Off),
            false,
            true,
            "Runs the wallpaper daemon when you sign in",
        ),
        (
            "on",
            Ok(State::On),
            true,
            true,
            "Runs the wallpaper daemon when you sign in",
        ),
        (
            "portable",
            Ok(State::Portable),
            false,
            false,
            "Start at login isn't available in portable mode.",
        ),
        (
            "foreign",
            Ok(State::Foreign),
            false,
            false,
            "Another copy or a stale entry owns Start at login. Disable it from that copy or inspect the Windows Run entry.",
        ),
        (
            "blocked",
            Ok(State::Blocked),
            true,
            true,
            "Registered, but Windows disabled startup. Enable asciimural in Windows Settings → Apps → Startup.",
        ),
        (
            "failure",
            Err("Can't read Start at login: access denied".to_owned()),
            false,
            false,
            "Can't read Start at login: access denied",
        ),
    ] {
        let mut a = app();
        a.tab = Tab::Settings;
        a.remote.link = asciimural_ui::Link::Down("not running".into());
        a.remote.disk_error = Some("invalid TOML".into());
        a.apply_login_state(state);
        assert_eq!(a.autostart, on, "{name}");
        assert_eq!(a.autostart_supported, available, "{name}");
        let mut h = harness(a);
        h.run();
        h.get_by_label("Start at login").scroll_to_me();
        h.run();
        let login = h.get_by_label("Start at login");
        assert_eq!(login.accesskit_node().is_disabled(), !available, "{name}");
        if name == "failure" {
            h.get_by_label(explanation);
        } else {
            assert_eq!(
                login.accesskit_node().description().as_deref(),
                Some(explanation),
                "{name}"
            );
        }
        snapshot(&mut h, &format!("windows_login_{name}"));
        results.extend_harness(&mut h);
    }
    results.unwrap();
}

#[test]
fn terminal_command_states_are_visible_without_a_daemon_or_valid_config() {
    use asciimural_platform::cli_path::{Reach, State};
    let _gpu = gpu();
    let mut results = egui_kittest::SnapshotResults::new();
    // name, observation, switch on, switch usable, keep a snapshot
    type Case = (&'static str, Result<State, String>, bool, bool, bool);
    let cases: [Case; 11] = [
        (
            "off",
            Ok(State::Off(
                "Turning this on adds a link named asciimural to ~/.local/bin and puts that folder on PATH in ~/.zshenv.".into(),
            )),
            false,
            true,
            true,
        ),
        ("on", Ok(State::On(Reach::Ready)), true, true, true),
        (
            "new_terminal",
            Ok(State::On(Reach::NewTerminal(
                "Added to the end of your user PATH. Open a new terminal to use it.".into(),
            ))),
            true,
            true,
            false,
        ),
        (
            "shadowed",
            Ok(State::On(Reach::Shadowed("/usr/bin/asciimural".into()))),
            true,
            true,
            false,
        ),
        ("present", Ok(State::Present), false, false, false),
        (
            "foreign",
            Ok(State::Foreign("~/Downloads/asciimural/asciimural".into())),
            false,
            false,
            false,
        ),
        ("stale", Ok(State::Stale), true, true, false),
        (
            "changed",
            Ok(State::Changed(
                "asciimural's lines in ~/.bashrc were changed, so they're left alone. Restore or delete them to manage this again.".into(),
            )),
            true,
            false,
            true,
        ),
        (
            "unavailable",
            Ok(State::Unavailable(
                "asciimural can't set up nu by itself. Add ~/.local/bin to PATH in its startup file yourself.".into(),
            )),
            false,
            false,
            true,
        ),
        ("portable", Ok(State::Portable), false, false, true),
        (
            "failure",
            Err("Can't read the terminal command: access denied".to_owned()),
            false,
            false,
            true,
        ),
    ];
    for (name, state, on, available, keep) in cases {
        let hint = match &state {
            Ok(state) => state.hint(),
            Err(_) => {
                "The terminal command couldn't be read. Check permissions and try again.".into()
            }
        };
        let error = state.as_ref().err().cloned();
        let mut a = app();
        a.tab = Tab::Settings;
        a.remote.link = asciimural_ui::Link::Down("not running".into());
        a.remote.disk_error = Some("invalid TOML".into());
        a.apply_terminal_state(state);
        assert_eq!(a.terminal, on, "{name}");
        assert_eq!(a.terminal_changeable, available, "{name}");
        let mut h = harness(a);
        h.run();
        h.get_by_label("Terminal command").scroll_to_me();
        h.run();
        let row = h.get_by_label("Terminal command");
        assert_eq!(row.accesskit_node().is_disabled(), !available, "{name}");
        assert_eq!(
            row.accesskit_node().description().as_deref(),
            Some(hint.as_str()),
            "{name}"
        );
        if let Some(error) = error {
            h.get_by_label(&error);
        }
        if keep {
            snapshot(&mut h, &format!("terminal_{name}"));
            results.extend_harness(&mut h);
        }
    }
    results.unwrap();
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
        Some(Command::Request(Request::Set { wallpaper, screen: None, .. })) if wallpaper == "donut"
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
    let mut h = harness_sized(a, 1300.0);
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
