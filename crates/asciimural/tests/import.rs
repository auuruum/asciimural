//! Exercise the shipped CLI with a private XDG library and no daemon.
#![cfg(target_os = "linux")]

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const MOON: &str = include_str!("../../../examples/moon.asc");
const DONUT: &str = include_str!("../../../examples/donut.asc");
const LIBRARY: &str = "data/asciimural/wallpapers";

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_asciimural"))
        .current_dir(root)
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("ASCIIMURAL_RUNTIME_DIR", root.join("ipc"))
        .args(args)
        .output()
        .unwrap()
}

fn imported_files(dir: &Path) -> usize {
    fs::read_dir(dir)
        .unwrap()
        .filter(|entry| entry.as_ref().unwrap().file_name() != ".import.lock")
        .count()
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .trim_end()
        .to_owned()
}

#[test]
fn import_and_list_work_offline_without_changing_settings() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let config = root.join("config/asciimural/config.toml");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    let settings = "[screens.default]\nwallpaper = \"fire\"\n";
    fs::write(&config, settings).unwrap();
    fs::write(root.join("test.asc"), MOON).unwrap();
    let target = root.join(LIBRARY).join("test.asc");
    let printed = success(run(root, &["import", "test.asc"]));
    assert_eq!(Path::new(&printed), target);
    assert_eq!(fs::read_to_string(target).unwrap(), MOON);
    fs::remove_file(root.join("test.asc")).unwrap();
    let listing = success(run(root, &["list"]));
    assert!(
        listing
            .lines()
            .any(|line| line == format!("Moon\t{printed}"))
    );
    assert_eq!(fs::read_to_string(config).unwrap(), settings);
}

#[test]
fn concurrent_imports_compete_for_the_last_slot() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let library = root.join(LIBRARY);
    fs::create_dir_all(&library).unwrap();
    for i in 0..511 {
        fs::write(library.join(format!("{i}.asc")), "").unwrap();
    }
    fs::write(root.join("moon.asc"), MOON).unwrap();
    fs::write(root.join("noon.asc"), MOON.replace("Moon", "Noon")).unwrap();
    let start = std::sync::Barrier::new(2);
    let import = |name| {
        start.wait();
        run(root, &["import", name])
    };
    let mut results = std::thread::scope(|s| {
        let first = s.spawn(|| import("moon.asc"));
        [import("noon.asc"), first.join().unwrap()]
    });
    results.sort_by_key(|out| out.status.success());
    assert!(String::from_utf8_lossy(&results[0].stderr).contains("library is full"));
    assert!(results[1].status.success());
    success(run(root, &["list"]));
}

#[test]
fn invalid_import_leaves_no_files() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let library = root.join(LIBRARY);
    fs::create_dir_all(&library).unwrap();
    for (name, text) in [("bad.asc", "not a wallpaper"), ("wrong.txt", MOON)] {
        fs::write(root.join(name), text).unwrap();
        let output = run(root, &["import", name]);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains(name));
        assert!(output.stdout.is_empty());
        assert_eq!(fs::read_dir(&library).unwrap().count(), 0);
    }
}

#[test]
fn failed_publish_cleans_up_the_temporary_file() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let library = root.join(LIBRARY);
    fs::create_dir_all(&library).unwrap();
    // The existing name fits Linux's 255-byte limit, but adding "-2" won't.
    let name = format!("{}.asc", "x".repeat(251));
    fs::write(library.join(&name), MOON).unwrap();
    fs::write(root.join(&name), DONUT).unwrap();
    let output = run(root, &["import", &name]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains(&name));
    assert_eq!(fs::read_to_string(library.join(&name)).unwrap(), MOON);
    assert_eq!(imported_files(&library), 1);
}

#[test]
fn repeated_import_reuses_the_existing_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("test.asc"), MOON).unwrap();
    let first = success(run(root, &["import", "test.asc"]));
    assert_eq!(success(run(root, &["import", "test.asc"])), first);
    assert_eq!(success(run(root, &["import", &first])), first);
    assert_eq!(imported_files(&root.join(LIBRARY)), 1);
}

#[test]
fn name_conflict_keeps_both_files_and_reuses_the_numbered_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let library = root.join(LIBRARY);
    fs::create_dir_all(&library).unwrap();
    fs::write(library.join("test.asc"), MOON).unwrap();
    fs::write(root.join("test.asc"), DONUT).unwrap();
    let printed = success(run(root, &["import", "test.asc"]));
    assert_eq!(Path::new(&printed), library.join("test-2.asc"));
    assert_eq!(fs::read_to_string(library.join("test.asc")).unwrap(), MOON);
    assert_eq!(fs::read_to_string(&printed).unwrap(), DONUT);
    assert_eq!(success(run(root, &["import", "test.asc"])), printed);
    assert_eq!(imported_files(&library), 2);
}

#[test]
fn installed_file_imports_from_a_read_only_library() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let library = root.join(LIBRARY);
    fs::create_dir_all(&library).unwrap();
    fs::write(library.join("moon.asc"), MOON).unwrap();
    fs::write(root.join("test.asc"), MOON).unwrap();
    fs::set_permissions(&library, fs::Permissions::from_mode(0o555)).unwrap();
    let output = run(root, &["import", "test.asc"]);
    fs::set_permissions(&library, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(Path::new(&success(output)), library.join("moon.asc"));
    assert!(!library.join(".import.lock").exists());
}
