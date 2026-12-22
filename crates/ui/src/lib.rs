//! The asciimural app, built with egui and following `docs/design.md`. It
//! is a client of the daemon: closing it never stops the wallpaper.

mod app;
mod autostart;
mod customize;
mod edit;
mod library;
mod preview;
mod remote;
mod screens;
mod settings;
mod theme;
mod widgets;

pub use app::{App, Tab};
pub use edit::Edit;
pub use preview::Clock;
pub use remote::{Command, Entry, Link, Remote};

/// Window size (`docs/design.md`).
pub const DEFAULT_SIZE: [f32; 2] = [1280.0, 800.0];
pub const MIN_SIZE: [f32; 2] = [960.0, 640.0];

/// Opens the app window unless it is already running.
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let profile = asciimural_ipc::Profile::current()?;
    let Some(_app_lock) = profile
        .endpoint()
        .try_lock_app()
        .map_err(|e| format!("can't reserve the app window: {e}"))?
    else {
        if let Some(identity) = profile.endpoint().app_identity()?
            && let Some(started) = identity.started
            && asciimural_platform::process::process(identity.pid)
                .is_some_and(|process| process.started == started)
        {
            asciimural_platform::manager::allow_activation(identity.pid);
        }
        let token = std::env::var("XDG_ACTIVATION_TOKEN").unwrap_or_default();
        profile.endpoint().signal_app_activation(&token)?;
        return Ok(());
    };
    let env = env_logger::Env::default().default_filter_or("warn");
    let _ = env_logger::Builder::from_env(env)
        .format_target(false)
        .try_init();
    // `asciimural resources` finds the app by this record, not by scanning
    // processes. Measurements are optional; the window is not.
    let me = asciimural_platform::process::own_pid();
    let started = asciimural_platform::process::process(me).map(|p| p.started);
    if let Err(e) = _app_lock.publish(asciimural_ipc::AppIdentity { pid: me, started }) {
        log::warn!("can't publish the app's process identity: {e}");
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("asciimural")
            .with_app_id("asciimural")
            .with_inner_size(DEFAULT_SIZE)
            .with_min_inner_size(MIN_SIZE)
            .with_drag_and_drop(true),
        ..Default::default()
    };
    #[cfg(windows)]
    let mut setup_stop = None;
    eframe::run_native(
        "asciimural",
        options,
        Box::new(|cc| {
            setup(&cc.egui_ctx);
            #[cfg(windows)]
            if !profile.portable() {
                let ctx = cc.egui_ctx.clone();
                match asciimural_platform::installer::listen(profile.executable(), move || {
                    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
                }) {
                    Ok(listener) => setup_stop = Some(listener),
                    Err(e) => log::warn!("close the manager manually before uninstalling: {e}"),
                }
            }
            let remote = Remote::connect(cc.egui_ctx.clone(), profile);
            let mut app = App::new(remote, Clock::Real);
            // eframe lists every adapter to choose the window's.
            if let Some(gpu) = &cc.wgpu_render_state {
                let found: Vec<_> = gpu
                    .available_adapters
                    .iter()
                    .map(|a| a.get_info())
                    .collect();
                app.gpus = asciimural_shader::gpu_names(&found);
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| format!("can't open the app window: {e}").into())
}

/// Fonts and style; tests call this too.
pub fn setup(ctx: &egui::Context) {
    theme::install(ctx);
}
