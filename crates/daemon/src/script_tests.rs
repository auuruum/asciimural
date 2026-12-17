//! Drive the real daemon Host without connecting to a compositor.

use super::*;
use asciimural_core::Wallpaper;
use asciimural_core::asc::{Content, Input, Meta, SCRIPT_ABI, Script};
use asciimural_platform::{Button, Key};
use asciimural_render_cpu::{Canvas, PixelFormat, Renderer};
use std::{fs, path::Path};

pub(super) fn fixture(dir: &Path, name: &str, frame: &str, input: Vec<Input>) -> String {
    let path = dir.join(format!("{name}.asc"));
    let wasm = wat::parse_str(format!(
        r#"(module
            (memory (export "memory") 1)
            (global $red (mut i32) (i32.const 0))
            (func (export "am_init") (param i64))
            (func (export "am_resize") (param i32 i32 f32) (result i32) (i32.const 1024))
            (func (export "am_event") (param $kind i32) (param f32 f32 i32)
                (global.set $red (local.get $kind)))
            (func (export "am_frame") (param f64)
                {frame}))"#
    ))
    .unwrap();
    let wallpaper = Wallpaper {
        meta: Meta {
            input,
            ..Meta::named(name)
        },
        content: Content::Script(Script {
            abi: SCRIPT_ABI,
            wasm,
            sources: vec![],
        }),
    };
    fs::write(&path, wallpaper.to_asc().unwrap()).unwrap();
    path.to_str().unwrap().to_owned()
}

pub(super) fn screen(id: ScreenId) -> Screen {
    Screen {
        primary: false,
        assignment_warning: None,
        id,
        name: format!("DP-{id}"),
        description: String::new(),
        width: 320,
        height: 200,
        area: None,
        refresh_mhz: None,
    }
}

fn draw(daemon: &mut Daemon, id: ScreenId, at: Instant) -> Vec<u8> {
    let frame = daemon.frame(id, at).unwrap();
    let mut canvas = Canvas::new(320, 200, PixelFormat::Bgra);
    let grid = crate::scene::Offscreen::new(asciimural_shader::AdapterChoice::Any)
        .grid(&frame, &mut asciimural_shader::Runner::new(), at)
        .unwrap()
        .into_owned();
    Renderer::new(Font::bundled()).draw(&grid, &frame.placement, frame.background, &mut canvas);
    daemon.shown(
        id,
        at,
        asciimural_platform::Drawn {
            presented: true,
            ..Default::default()
        },
    );
    canvas.pixels().to_vec()
}

fn with_screens(dir: &Path, config: Config, ids: std::ops::RangeInclusive<ScreenId>) -> Daemon {
    let mut settings = Settings::open(dir.join("config.toml")).unwrap();
    settings.config = config;
    let (work, inbox) = mpsc::channel();
    let mut daemon = Daemon::new(
        settings,
        dir.join("wallpapers"),
        Endpoint::in_directory(dir.join("ipc")).unwrap(),
        Arc::new(Live::new()),
        work,
        inbox,
    );
    let (wake, woken) = mpsc::channel();
    daemon
        .started(Waker::new(move || {
            let _ = wake.send(());
        }))
        .unwrap();
    for id in ids.clone() {
        daemon.screen(&screen(id));
    }
    while ids
        .clone()
        .any(|id| daemon.next_frame(id, Instant::now()).is_none())
    {
        woken.recv_timeout(Duration::from_secs(5)).unwrap();
        daemon.woken();
    }
    daemon
}

pub(super) const COUNT_FRAMES: &str = "
    (global.set $red (i32.add (global.get $red) (i32.const 1)))
    (i32.store8 (i32.const 1032) (global.get $red))";

#[test]
fn crash_timeout_and_memory_limit_only_replace_the_failed_screen() {
    let dir = tempfile::tempdir().unwrap();
    let healthy = fixture(dir.path(), "healthy", COUNT_FRAMES, vec![]);
    let crash = fixture(dir.path(), "crash", "unreachable", vec![]);
    let timeout = fixture(dir.path(), "timeout", "(loop $again (br $again))", vec![]);
    // The exported memory already has one page. Growing by another
    // 2,048 pages would exceed the 128 MiB playback limit.
    let memory = fixture(
        dir.path(),
        "memory",
        "(drop (memory.grow (i32.const 2048)))",
        vec![],
    );
    let config = Config::parse(&format!(
        "renderer = 'cpu'\n[screens.default]\nwallpaper = {}\nfps = 20\neffects = []\n[screens.DP-1]\nwallpaper = {}\n[screens.DP-2]\nwallpaper = {}\n[screens.DP-3]\nwallpaper = {}\n",
        toml_path(&healthy), toml_path(&crash), toml_path(&timeout), toml_path(&memory),
    )).unwrap().config;
    let mut daemon = with_screens(dir.path(), config, 1..=5);
    let (observed, warnings) = mpsc::channel();
    daemon.notices = Notices::new(move |notification| {
        observed.send(notification).unwrap();
        Ok(())
    });
    let at = Instant::now();
    for id in 1..=3 {
        let pixels = draw(&mut daemon, id, at);
        let warning = warnings
            .try_recv()
            .expect("script failure warns on its screen");
        assert!(
            warning.summary.ends_with(&format!("DP-{id}")),
            "{warning:?}"
        );
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[2] > 100 && p[1] < p[2])
        );
        assert_eq!(
            daemon.live.status().screens[(id - 1) as usize]
                .wallpaper
                .as_ref()
                .unwrap()
                .name,
            "error"
        );
        assert_eq!(
            daemon.next_frame(id, at),
            None,
            "failed scripts must not restart"
        );
    }
    let status = daemon.live.status();
    let memory_warning = status.screens[2]
        .wallpaper
        .as_ref()
        .unwrap()
        .warning
        .as_deref()
        .unwrap();
    assert!(memory_warning.contains("128 MiB"), "{memory_warning}");
    let first = draw(&mut daemon, 4, at);
    assert_eq!(
        first,
        draw(&mut daemon, 5, at),
        "screens start with independent state"
    );
    let due = daemon.next_frame(4, at).unwrap();
    assert_eq!(due, at + Duration::from_millis(50));
    assert_eq!(draw(&mut daemon, 4, at + Duration::from_millis(17)), first);
    assert_eq!(
        daemon.next_frame(4, at + Duration::from_millis(17)),
        Some(due)
    );
    let second = draw(&mut daemon, 4, due);
    assert_ne!(first, second, "the healthy screen kept drawing");
    assert!(warnings.try_recv().is_err());
}

pub(super) fn toml_path(path: &str) -> String {
    // Use double-quoted paths, escaping Windows separators.
    format!("\"{}\"", path.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(windows)]
#[test]
fn windows_ignores_imported_keyboard_permissions_even_for_an_opted_in_script() {
    let dir = tempfile::tempdir().unwrap();
    let spec = fixture(dir.path(), "opts-in", COUNT_FRAMES, vec![Input::Keyboard]);
    let spec_toml = toml_path(&spec);
    let settings = format!(
        "[screens.default]\nwallpaper = {spec_toml}\n[keyboard]\nenabled = true\nallow = [{spec_toml}]\n"
    );
    let mut daemon = with_screens(dir.path(), Config::parse(&settings).unwrap().config, 1..=1);
    assert!(daemon.config.keyboard.allows(&spec));
    assert!(!daemon.wants_keyboard(1));
    daemon.keyboard(1, KeyboardEvent::Down(Key::Char('x')));
    daemon.keyboard(1, KeyboardEvent::Text('x'));
    assert_eq!(draw(&mut daemon, 1, Instant::now())[2], 1);
    assert!(daemon.config.keyboard.allows(&spec));
}

#[test]
fn script_input_needs_the_header_and_keyboard_permissions() {
    let dir = tempfile::tempdir().unwrap();
    let spec = fixture(
        dir.path(),
        "interactive",
        COUNT_FRAMES,
        vec![Input::Mouse, Input::Keyboard],
    );
    let no_input = fixture(dir.path(), "quiet", COUNT_FRAMES, vec![]);
    let mut c = Config::default();
    c.default_screen.wallpaper = spec.clone();
    c.default_screen.effects = asciimural_core::Effects::NONE;
    c.screens.push((
        "DP-2".into(),
        asciimural_core::config::ScreenOverride {
            wallpaper: Some(no_input.clone()),
            ..Default::default()
        },
    ));
    c.keyboard.allow = vec![spec, no_input];
    let mut daemon = with_screens(dir.path(), c, 1..=2);
    let now = Instant::now();

    daemon.keyboard(1, KeyboardEvent::Down(Key::Char('x')));
    assert_eq!(draw(&mut daemon, 1, now)[2], 1, "disabled globally");
    let now = now + Duration::from_secs(1);
    daemon.config.keyboard.enabled = true;
    assert_eq!(daemon.wants_keyboard(1), !cfg!(windows));
    assert!(!daemon.wants_keyboard(2));
    daemon.keyboard(1, KeyboardEvent::Down(Key::Char('x')));
    assert_eq!(
        draw(&mut daemon, 1, now)[2],
        if cfg!(windows) { 2 } else { 7 }
    );
    daemon.keyboard(2, KeyboardEvent::Down(Key::Char('x')));
    assert_eq!(draw(&mut daemon, 2, now)[2], 1, "no keyboard declaration");
    let now = now + Duration::from_secs(1);
    daemon.config.keyboard.allow.clear();
    assert!(!daemon.wants_keyboard(1));

    daemon.pointer(
        1,
        PointerEvent::Button {
            button: Button::Right,
            pressed: false,
            x: 10.0,
            y: 8.0,
        },
        now,
    );
    assert_eq!(draw(&mut daemon, 1, now)[2], 5, "4 = ABI mouse up");
    let now = now + Duration::from_secs(1);
    daemon.pointer(1, PointerEvent::Scroll { dx: 0.0, dy: 1.0 }, now);
    daemon.pointer(2, PointerEvent::Scroll { dx: 0.0, dy: 1.0 }, now);
    assert_eq!(draw(&mut daemon, 1, now)[2], 6, "5 = ABI scroll");
    assert_eq!(draw(&mut daemon, 2, now)[2], 2, "no mouse declaration");
}
