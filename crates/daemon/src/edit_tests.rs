//! Editing wallpapers and settings while they play: what the screens draw,
//! what every client is told, and what a restart brings back.

use super::*;
use crate::ipc_tests::{Desktop, WAIT, event, ok, rejected, status};
use crate::script_tests::{COUNT_FRAMES, fixture, screen, toml_path};
use asciimural_core::asc::ParamValue;
use asciimural_core::config::ScreenConfig;
use asciimural_core::{Effects, Wallpaper, builtin};
use asciimural_ipc::{Client, ErrorCode, Event, Request, Response, WallpaperStatus};
use asciimural_platform::Picture;
use asciimural_ui::{App, Clock, Command, Edit, Remote};
use std::{fs, path::Path};

const SHADER: &str = "asciimural 1\nkind = \"shader\"\nname = \"live\"\nabi = 1\n\
    [params]\nspeed = { type = \"number\", default = 1.0, min = 0.0, max = 4.0, label = \"Speed\" }\n\
    ---\n@wgsl\nfn cell(c: Cell) -> Out { return draw(35u, vec3f(params.speed), vec3f(0.0)); }\n";

fn config(dir: &Path, text: &str) {
    fs::write(
        dir.join("config.toml"),
        format!("[system]\ntray = false\n{text}"),
    )
    .unwrap();
}

/// A valid wallpaper called `name`, of each kind that needs no script.
fn still(name: &str) -> String {
    let mut w = builtin::get("moon").unwrap();
    w.meta.name = name.into();
    w.to_asc().unwrap()
}

fn set(wallpaper: &str, screen: Option<&str>) -> Request {
    Request::Set {
        wallpaper: wallpaper.into(),
        screen: screen.map(str::to_owned),
        checked: None,
    }
}

async fn settings(client: &mut Client) -> (String, Option<String>) {
    match client.request(Request::GetSettings).await.unwrap() {
        Response::Settings { toml, disk_error } => (toml, disk_error),
        other => panic!("{other:?}"),
    }
}

async fn source(client: &mut Client, spec: &str) -> String {
    let request = Request::Source {
        wallpaper: spec.into(),
    };
    match client.request(request).await.unwrap() {
        Response::Source { text } => text,
        other => panic!("{other:?}"),
    }
}

/// Waits until the scene on screen `id` satisfies `want`, like a backend
/// that draws whenever it is woken.
async fn until(desktop: &Desktop, id: u32, what: &str, want: impl Fn(&WallpaperStatus) -> bool) {
    let deadline = Instant::now() + WAIT;
    loop {
        let view = desktop.call(move |host| host.view_mut(id).map(|v| v.status()));
        if view.as_ref().is_some_and(&want) {
            return;
        }
        assert!(Instant::now() < deadline, "{what}: still {view:?}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn plays(name: &str) -> impl Fn(&WallpaperStatus) -> bool {
    move |w| w.name == name && !w.error && w.warning.is_none()
}

fn holds(name: &str) -> impl Fn(&WallpaperStatus) -> bool {
    move |w| w.name == name && !w.error && w.warning.is_some()
}

fn script(dir: &Path, name: &str) -> String {
    let path = fixture(dir, name, COUNT_FRAMES, vec![]);
    fs::read_to_string(path).unwrap()
}

/// Every kind: a valid save reaches only the screens that show the file, a
/// broken one is reported everywhere while the old scene plays on, and the
/// next valid save recovers.
#[tokio::test]
async fn each_kind_reloads_holds_and_recovers() {
    let scripts = tempfile::tempdir().unwrap();
    let frames = |name: &str| {
        let mut w = builtin::get("fire").unwrap();
        w.meta.name = name.into();
        w.to_asc().unwrap()
    };
    let shader = |name: &str| SHADER.replace("\"live\"", &format!("\"{name}\""));
    // Valid WebAssembly can still not be a wallpaper, or fail to start.
    let wasm = |wat: &str| {
        let text = script(scripts.path(), "broken");
        let mut w = Wallpaper::parse(&text).unwrap().wallpaper;
        let asciimural_core::asc::Content::Script(s) = &mut w.content else {
            unreachable!()
        };
        s.wasm = wat::parse_str(wat).unwrap();
        w.to_asc().unwrap()
    };
    let traps = r#"(module (memory (export "memory") 1)
        (func (export "am_init") (param i64) unreachable)
        (func (export "am_resize") (param i32 i32 f32) (result i32) (i32.const 0))
        (func (export "am_event") (param i32 f32 f32 i32))
        (func (export "am_frame") (param f64)))"#;
    let cases: [(&str, [String; 3], Vec<String>); 4] = [
        (
            "static",
            [still("one"), still("two"), still("three")],
            vec![String::new(), "asciimural 1\nkind = ".into()],
        ),
        (
            "frames",
            [frames("one"), frames("two"), frames("three")],
            vec![frames("cut").split("---").next().unwrap().to_owned()],
        ),
        (
            "script",
            ["one", "two", "three"].map(|n| script(scripts.path(), n)),
            vec![wasm("(module)"), wasm(traps)],
        ),
        (
            "shader",
            [shader("one"), shader("two"), shader("three")],
            vec![SHADER.replace("fn cell", "fn invalid")],
        ),
    ];
    for (kind, [one, two, three], broken) in cases {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("live.asc");
        let spec = path.to_str().unwrap().to_owned();
        fs::write(&path, &one).unwrap();
        config(
            dir.path(),
            &format!(
                "[screens.default]\nwallpaper = {}\n[screens.DP-2]\nwallpaper = 'moon'\n",
                toml_path(&spec)
            ),
        );
        let desktop = Desktop::start(dir.path());
        desktop.call(|host| {
            for id in [1, 2, 3] {
                host.screen(&screen(id));
            }
        });
        for id in [1, 2, 3] {
            desktop.draw(id, 1).await;
        }
        let (first, mut sub) = desktop.connect().await.subscribe().await.unwrap();
        let shown = first.screens[0].wallpaper.as_ref().unwrap();
        assert_eq!((&*shown.name, shown.kind.as_deref()), ("one", Some(kind)));
        let mut client = desktop.connect().await;

        fs::write(&path, &two).unwrap();
        until(&desktop, 1, kind, plays("two")).await;
        until(&desktop, 3, kind, plays("two")).await;
        assert_eq!(source(&mut client, &spec).await, two);

        for broken in &broken {
            fs::write(&path, broken).unwrap();
            let Event::WallpaperChanged { wallpaper, .. } = event(
                &mut sub,
                |e| matches!(e, Event::WallpaperChanged { id: 3, wallpaper } if wallpaper.warning.is_some()),
            )
            .await
            else {
                unreachable!()
            };
            assert!(holds("two")(&wallpaper), "{kind}: {wallpaper:?}");
            let now = status(&mut client).await;
            assert_eq!(now.screens[0].wallpaper.as_ref(), Some(&wallpaper));
            let other = now.screens[1].wallpaper.as_ref().unwrap();
            assert_eq!((&*other.selection, &other.warning), ("moon", &None));
            assert_eq!(source(&mut client, &spec).await, two, "{kind}");
            rejected(&mut client, set(&spec, None), ErrorCode::InvalidWallpaper).await;
            // The next broken version must be reported too.
            fs::write(&path, &two).unwrap();
            event(
                &mut sub,
                |e| matches!(e, Event::WallpaperChanged { id: 3, wallpaper } if wallpaper.warning.is_none()),
            )
            .await;
        }
        fs::write(&path, &three).unwrap();
        until(&desktop, 1, kind, plays("three")).await;
        until(&desktop, 3, kind, plays("three")).await;
        until(&desktop, 2, kind, plays("Moon")).await;
    }
}

/// A monitor's file changes while it is unplugged: valid edits show when it
/// returns, broken ones keep the last good version.
#[tokio::test]
async fn an_unplugged_screens_file_is_current_when_it_returns() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("away.asc");
    fs::write(&path, still("one")).unwrap();
    let spec = toml_path(path.to_str().unwrap());
    let saved = format!("[screens.DP-2]\nwallpaper = {spec}\nfit = 'fit'\n");
    config(dir.path(), &saved);
    let desktop = Desktop::start(dir.path());
    desktop.call(|host| {
        host.screen(&screen(1));
        host.screen(&screen(2));
    });
    until(&desktop, 2, "connected", plays("one")).await;
    let replug = async |text: String| {
        desktop.call(|host| host.screen_removed(2));
        fs::write(&path, text).unwrap();
        // Longer than a save takes to settle: nothing is watching.
        tokio::time::sleep(Duration::from_millis(500)).await;
        desktop.call(|host| host.screen(&screen(2)));
    };
    replug(still("two")).await;
    until(&desktop, 2, "edited while away", plays("two")).await;
    replug("broken".into()).await;
    until(&desktop, 2, "broken while away", holds("two")).await;
    replug(still("three")).await;
    until(&desktop, 2, "repaired while away", plays("three")).await;
}

/// `next` walks past library files that don't compile, and knows a
/// library file by any spelling of its path.
#[tokio::test]
async fn next_skips_library_files_that_cannot_play() {
    let dir = tempfile::tempdir().unwrap();
    let library = dir.path().join("wallpapers");
    fs::create_dir(&library).unwrap();
    fs::write(library.join("a.asc"), still("a")).unwrap();
    let uncompilable = SHADER.replace("fn cell", "fn invalid");
    fs::write(library.join("b.asc"), uncompilable).unwrap();
    fs::write(library.join("c.asc"), still("c")).unwrap();
    config(dir.path(), "");
    let desktop = Desktop::start(dir.path());
    desktop.call(|host| host.screen(&screen(1)));
    let mut client = desktop.connect().await;
    ok(&mut client, set("a", None)).await;
    ok(&mut client, Request::Next).await;
    until(&desktop, 1, "after a", plays("c")).await;
    ok(&mut client, Request::Next).await;
    until(&desktop, 1, "wrapped", plays("Fire")).await;
    let spelled = format!("{}/./a.asc", library.display());
    ok(&mut client, set(&spelled, None)).await;
    ok(&mut client, Request::Next).await;
    until(&desktop, 1, "another spelling", plays("c")).await;
}

/// Another spelling of `dir`, like macOS's `/var` for `/private/var`.
#[cfg(unix)]
fn linked(dir: &Path) -> std::path::PathBuf {
    fs::create_dir(dir.join("real")).unwrap();
    std::os::unix::fs::symlink(dir.join("real"), dir.join("alias")).unwrap();
    dir.join("alias")
}

/// Saves keep arriving when the file's folder is replaced (a checkout, a
/// build output) or a symlink starts naming another file.
#[tokio::test]
async fn saves_are_seen_after_the_folder_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    folder_replaced(dir.path()).await;
}

#[cfg(unix)]
#[tokio::test]
async fn saves_are_seen_after_the_folder_is_replaced_through_a_linked_folder() {
    let dir = tempfile::tempdir().unwrap();
    folder_replaced(&linked(dir.path())).await;
}

async fn folder_replaced(dir: &Path) {
    let art = dir.join("art");
    let path = art.join("live.asc");
    fs::create_dir(&art).unwrap();
    fs::write(&path, still("one")).unwrap();
    let spec = toml_path(path.to_str().unwrap());
    config(dir, &format!("[screens.default]\nwallpaper = {spec}\n"));
    let desktop = Desktop::start(dir);
    desktop.call(|host| host.screen(&screen(1)));
    until(&desktop, 1, "start", plays("one")).await;

    fs::remove_dir_all(&art).unwrap();
    until(&desktop, 1, "removed", holds("one")).await;
    fs::create_dir(&art).unwrap();
    fs::write(&path, still("two")).unwrap();
    until(&desktop, 1, "recreated", plays("two")).await;
    fs::write(&path, still("three")).unwrap();
    until(&desktop, 1, "saved again", plays("three")).await;

    // Swapped in one go, without a moment when the folder is missing.
    let next = dir.join("next");
    fs::create_dir(&next).unwrap();
    fs::write(next.join("live.asc"), still("four")).unwrap();
    fs::rename(&art, dir.join("old")).unwrap();
    fs::rename(&next, &art).unwrap();
    until(&desktop, 1, "swapped", plays("four")).await;
    fs::write(&path, still("five")).unwrap();
    until(&desktop, 1, "saved after the swap", plays("five")).await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_retargeted_symlink_is_followed() {
    let dir = tempfile::tempdir().unwrap();
    retargeted_symlink(dir.path()).await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_retargeted_symlink_is_followed_through_a_linked_folder() {
    let dir = tempfile::tempdir().unwrap();
    retargeted_symlink(&linked(dir.path())).await;
}

#[cfg(unix)]
async fn retargeted_symlink(dir: &Path) {
    for name in ["a", "b"] {
        fs::create_dir(dir.join(name)).unwrap();
        fs::write(dir.join(name).join("live.asc"), still(name)).unwrap();
    }
    let links = dir.join("links");
    fs::create_dir(&links).unwrap();
    let path = links.join("live.asc");
    std::os::unix::fs::symlink(dir.join("a/live.asc"), &path).unwrap();
    let spec = toml_path(path.to_str().unwrap());
    config(dir, &format!("[screens.default]\nwallpaper = {spec}\n"));
    let desktop = Desktop::start(dir);
    desktop.call(|host| host.screen(&screen(1)));
    until(&desktop, 1, "start", plays("a")).await;
    let staged = links.join("staged");
    std::os::unix::fs::symlink(dir.join("b/live.asc"), &staged).unwrap();
    fs::rename(&staged, &path).unwrap();
    until(&desktop, 1, "retargeted", plays("b")).await;
    fs::write(dir.join("b/live.asc"), still("b2")).unwrap();
    until(&desktop, 1, "new target saved", plays("b2")).await;
    fs::remove_file(dir.join("b/live.asc")).unwrap();
    until(&desktop, 1, "target removed", holds("b2")).await;
    fs::write(dir.join("b/live.asc"), still("b3")).unwrap();
    until(&desktop, 1, "target back", plays("b3")).await;
}

/// `set` on a path shows that file; an import is a copy of its own.
#[tokio::test]
async fn editing_a_source_never_changes_its_imported_copy() {
    let dir = tempfile::tempdir().unwrap();
    let direct = dir.path().join("mine.asc");
    fs::write(&direct, still("draft")).unwrap();
    let library = dir.path().join("wallpapers");
    let copy = crate::import(&direct, &library, &GpuPreference::Auto)
        .unwrap()
        .path;
    config(dir.path(), "");
    let desktop = Desktop::start(dir.path());
    desktop.call(|host| {
        host.screen(&screen(1));
        host.screen(&screen(2));
    });
    let mut client = desktop.connect().await;
    let direct_spec = direct.to_str().unwrap();
    ok(&mut client, set(direct_spec, Some("DP-1"))).await;
    ok(&mut client, set("draft", Some("DP-2"))).await;
    let saved = Config::parse(&settings(&mut client).await.0)
        .unwrap()
        .config;
    assert_eq!(saved.screen("DP-1").wallpaper, direct_spec);
    assert_eq!(Path::new(&saved.screen("DP-2").wallpaper), copy);

    fs::write(&direct, still("edited")).unwrap();
    until(&desktop, 1, "source", plays("edited")).await;
    until(&desktop, 2, "copy", plays("draft")).await;
    fs::write(&copy, still("library edit")).unwrap();
    until(&desktop, 2, "copy edited", plays("library edit")).await;
    until(&desktop, 1, "source", plays("edited")).await;
    assert_eq!(fs::read_to_string(&direct).unwrap(), still("edited"));
}

/// Effects, shader parameters and overrides from one client reach the
/// running scenes and the other clients, and a restart restores them.
/// Pause is for the session only.
#[tokio::test]
async fn looks_reach_scenes_and_clients_and_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("live.asc");
    fs::write(&path, SHADER).unwrap();
    let spec = path.to_str().unwrap();
    config(
        dir.path(),
        "[screens.DP-9]\nwallpaper = 'donut'\ncolor = '#123456'\n",
    );
    let desktop = Desktop::start(dir.path());
    desktop.call(|host| {
        host.screen(&screen(1));
        host.screen(&screen(2));
    });
    let (_, mut other) = desktop.connect().await.subscribe().await.unwrap();
    let mut client = desktop.connect().await;
    ok(&mut client, set(spec, Some("DP-1"))).await;
    let (before, _) = settings(&mut client).await;
    let edited = format!(
        "{}effects = ['lens']\n[params.{}]\nspeed = 2.5\n",
        before.replace(
            "[screens.DP-9]",
            "[screens.DP-2]\neffects = []\n\n[screens.DP-9]"
        ),
        toml_path(spec)
    );
    let request = Request::SetSettings {
        expected: before.clone(),
        toml: edited.clone(),
    };
    ok(&mut client, request).await;
    event(&mut other, |e| {
        matches!(e, Event::SettingsChanged { disk_error: None })
    })
    .await;
    let mut second = desktop.connect().await;
    assert_eq!(settings(&mut second).await, (edited.clone(), None));
    // A client that edits an older copy must not undo this.
    let stale = Request::SetSettings {
        expected: before,
        toml: String::new(),
    };
    rejected(&mut second, stale, ErrorCode::SettingsConflict).await;
    ok(&mut second, Request::Pause).await;
    event(&mut other, |e| {
        matches!(e, Event::PlaybackChanged { paused: true })
    })
    .await;
    assert!(status(&mut client).await.paused);

    let looks = |desktop: &Desktop| {
        desktop.call(|host| {
            let effects = [1, 2].map(|id| host.view_mut(id).unwrap().settings.effects);
            let now = Instant::now();
            let frame = host.frame(1, now).unwrap();
            let Picture::Shader(s) = &frame.picture else {
                panic!("expected the shader")
            };
            (effects, s.input.params.to_vec())
        })
    };
    let live = looks(&desktop);
    assert_eq!(live.0, ["lens".parse().unwrap(), Effects::NONE]);
    assert_eq!(live.1, [ParamValue::Number(2.5)]);
    drop((client, second, other, desktop));

    let desktop = Desktop::start(dir.path());
    desktop.call(|host| {
        host.screen(&screen(1));
        host.screen(&screen(2));
    });
    until(&desktop, 1, "restored", plays("live")).await;
    until(&desktop, 2, "restored", plays("Ouranos")).await;
    assert_eq!(looks(&desktop), live);
    let mut client = desktop.connect().await;
    assert!(!status(&mut client).await.paused);
    assert_eq!(settings(&mut client).await.0, edited);
}

/// A burst of saves and selections ends on the last one, everywhere.
#[tokio::test]
async fn a_burst_of_edits_settles_on_the_last() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("live.asc");
    let spec = path.to_str().unwrap().to_owned();
    fs::write(&path, still("v0")).unwrap();
    config(dir.path(), "");
    let desktop = Desktop::start(dir.path());
    desktop.call(|host| {
        host.screen(&screen(1));
        host.screen(&screen(2));
    });
    let mut client = desktop.connect().await;
    for i in 1..=30 {
        let text = match i % 3 {
            0 => "half a fi".into(),
            _ => still(&format!("v{i}")),
        };
        fs::write(&path, text).unwrap();
        if i % 3 == 1 {
            let pick = if i % 2 == 0 { "moon" } else { &spec };
            ok(&mut client, set(pick, Some("DP-1"))).await;
            ok(&mut client, set(&spec, Some("DP-2"))).await;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    until(&desktop, 2, "ended on a broken save", holds("v28")).await;
    fs::write(&path, still("last")).unwrap();
    until(&desktop, 2, "last save", plays("last")).await;
    assert_eq!(source(&mut client, &spec).await, still("last"));
    until(&desktop, 1, "last selection", |w| w.selection == "moon").await;
    let saved = Config::parse(&settings(&mut client).await.0)
        .unwrap()
        .config;
    assert_eq!(saved.screen("DP-1").wallpaper, "moon");
    assert_eq!(saved.screen("DP-2").wallpaper, spec);
}

/// Draws whatever is due and polls the app until it agrees with `want`.
async fn app_until(desktop: &Desktop, app: &mut App, what: &str, want: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + WAIT;
    loop {
        desktop.call(|host| {
            let now = Instant::now();
            for id in [1, 2] {
                if host.next_frame(id, now).is_some_and(|at| at <= now) {
                    let _ = host.frame(id, now);
                    host.shown(id, now, Drawn::default());
                }
            }
        });
        app.remote.poll();
        if want(app) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{what}: {:?}\n{:?}\n{}",
            app.remote.notice,
            app.remote.status,
            app.remote.settings
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The real app and a second client (the CLI sends the same requests) take
/// turns. After every step the app, the other client, the file and the
/// running scenes say the same.
#[tokio::test]
async fn the_app_other_clients_and_the_scenes_agree() {
    // Keep the socket below macOS's path limit.
    #[cfg(unix)]
    let root = tempfile::tempdir_in("/tmp").unwrap();
    #[cfg(windows)]
    let root = tempfile::tempdir().unwrap();
    let exe = root.path().join("asciimural");
    fs::write(&exe, "").unwrap();
    fs::write(root.path().join("portable.flag"), "").unwrap();
    let profile = Profile::for_executable(&exe, Some(root.path().join("ipc"))).unwrap();
    let data = profile.config().parent().unwrap();
    fs::create_dir_all(data).unwrap();
    config(data, "");
    let path = root.path().join("live.asc");
    fs::write(&path, SHADER).unwrap();
    let spec = path.to_str().unwrap();
    let start = || {
        let desktop = Desktop::start_at(
            profile.endpoint().clone(),
            profile.config().to_owned(),
            profile.library().to_owned(),
        );
        desktop.call(|host| {
            host.screen(&screen(1));
            host.screen(&screen(2));
        });
        desktop
    };
    let desktop = start();
    let remote = Remote::connect(egui::Context::default(), profile.clone());
    let mut app = App::new(remote, Clock::Real);
    let showing = |app: &App, name: &str| app.screen_named(name).map(|s| app.showing(s));
    let presented = |app: &App, name: &str| {
        let screen = app.screen_named(name)?;
        screen.wallpaper.clone()
    };
    let preview = |app: &App| app.entry(spec).map(|e| e.wallpaper.meta.name.clone());
    app_until(&desktop, &mut app, "connected", |a| {
        presented(a, "DP-1").is_some() && presented(a, "DP-2").is_some()
    })
    .await;
    let mut client = desktop.connect().await;

    // Selected elsewhere, customized here.
    ok(&mut client, set(spec, Some("DP-1"))).await;
    app_until(&desktop, &mut app, "selected by the CLI", |a| {
        showing(a, "DP-1").as_deref() == Some(spec)
            && presented(a, "DP-1").is_some_and(|w| w.selection == spec)
            && preview(a).as_deref() == Some("live")
    })
    .await;
    let shader = app.entry(spec).unwrap().shader.clone().unwrap();
    let mut look = app.remote.config.screen("DP-1");
    look.effects = "lens".parse().unwrap();
    let customize = |screen: &str, look: &ScreenConfig, speed| {
        Command::Edit(Edit::Customize {
            screen: screen.into(),
            look: look.clone(),
            keyboard: None,
            params: vec![(shader.params[0].clone(), ParamValue::Number(speed))],
        })
    };
    // Dragging and applying quickly: only the last one counts.
    for speed in [0.5, 1.5, 3.5, 2.5] {
        app.remote.send(customize("DP-1", &look, speed));
    }
    app.remote.send(Command::Request(Request::Pause));
    let deadline = Instant::now() + WAIT;
    while !status(&mut client).await.paused {
        assert!(Instant::now() < deadline, "the app's commands were lost");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let (toml, _) = settings(&mut client).await;
    assert_eq!(toml, fs::read_to_string(profile.config()).unwrap());
    app_until(&desktop, &mut app, "settled", |a| a.remote.settings == toml).await;
    let agreed = app.remote.config.clone();
    assert_eq!(desktop.call(|host| host.config.clone()), agreed);
    let drawn = |desktop: &Desktop| {
        desktop.call(|host| {
            let frame = host.frame(1, Instant::now()).unwrap();
            let Picture::Shader(s) = &frame.picture else {
                panic!("expected the shader")
            };
            (s.input.params.to_vec(), s.finish.effects)
        })
    };
    let live = drawn(&desktop);
    assert_eq!(live, (vec![ParamValue::Number(2.5)], look.effects));
    let entry = app.entry(spec).unwrap();
    assert_eq!(entry.params_as(&agreed, spec), live.0);

    // The preview follows the version that plays, also while paused.
    fs::write(&path, SHADER.replace("fn cell", "fn invalid")).unwrap();
    app_until(&desktop, &mut app, "a broken save", |a| {
        presented(a, "DP-1").is_some_and(|w| w.warning.is_some() && !w.error)
    })
    .await;
    assert_eq!(preview(&app).as_deref(), Some("live"));
    fs::write(&path, SHADER.replace("\"live\"", "\"fixed\"")).unwrap();
    app_until(&desktop, &mut app, "repaired", |a| {
        presented(a, "DP-1").is_some_and(|w| w.warning.is_none() && w.name == "fixed")
            && preview(a).as_deref() == Some("fixed")
    })
    .await;
    ok(&mut client, Request::Resume).await;
    app_until(&desktop, &mut app, "resumed", |a| !a.remote.status.paused).await;

    // Customizing a screen that was just unplugged keeps its override.
    desktop.call(|host| host.screen_removed(2));
    let mut away = app.remote.config.screen("DP-2");
    away.wallpaper = "donut".into();
    app.remote.send(customize("DP-2", &away, 2.5));
    app_until(&desktop, &mut app, "unplugged", |a| {
        a.remote.status.screens.len() == 1
    })
    .await;
    desktop.call(|host| host.screen(&screen(2)));
    app_until(&desktop, &mut app, "replugged", |a| {
        presented(a, "DP-2").is_some_and(|w| w.selection == "donut")
    })
    .await;

    drop(client);
    drop(desktop);
    let desktop = start();
    app_until(&desktop, &mut app, "restarted", |a| {
        a.remote.is_up()
            && presented(a, "DP-1").is_some_and(|w| w.name == "fixed")
            && presented(a, "DP-2").is_some_and(|w| w.selection == "donut")
    })
    .await;
    assert_eq!(drawn(&desktop), live);

    // Next changes every screen, and the app's choice after it wins.
    let mut client = desktop.connect().await;
    ok(&mut client, Request::Next).await;
    app_until(&desktop, &mut app, "next", |a| {
        let first = presented(a, "DP-1").map(|w| w.selection);
        // The default is the last built-in, so this wraps to the first.
        first.as_deref() == Some("fire")
            && presented(a, "DP-2").map(|w| w.selection) == first
            && showing(a, "DP-1") == first
    })
    .await;
    app.remote.send(Command::Request(set("planet", None)));
    app_until(&desktop, &mut app, "the app's choice", |a| {
        presented(a, "DP-1").is_some_and(|w| w.selection == "planet")
    })
    .await;
    assert_eq!(desktop.call(|host| host.config.clone()), app.remote.config);
}
