//! Exercise the shipped CLI with a private portable library and no daemon.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const MOON: &str = include_str!("../../../examples/moon.asc");
const DONUT: &str = include_str!("../../../examples/donut.asc");
const LIBRARY: &str = "data/wallpapers";

fn profile() -> tempfile::TempDir {
    let source = Path::new(env!("CARGO_BIN_EXE_asciimural"));
    // Stay on the binary's filesystem so fixtures can link, not rewrite,
    // an executable while the tests launch concurrent copies.
    let tmp = tempfile::tempdir_in(source.parent().unwrap()).unwrap();
    let exe = tmp.path().join(source.file_name().unwrap());
    fs::hard_link(source, &exe)
        .or_else(|_| fs::copy(source, &exe).map(|_| ()))
        .unwrap();
    fs::write(tmp.path().join("portable.flag"), "").unwrap();
    tmp
}

fn run(root: &Path, args: &[&str]) -> Output {
    let name = Path::new(env!("CARGO_BIN_EXE_asciimural"))
        .file_name()
        .unwrap();
    Command::new(root.join(name))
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
    let tmp = profile();
    let root = tmp.path();
    let config = root.join("data/config.toml");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    let settings = "[screens.default]\nwallpaper = \"fire\"\n";
    fs::write(&config, settings).unwrap();
    fs::write(root.join("test.asc"), MOON).unwrap();
    let target = root.join(LIBRARY).join("test.asc");
    let printed = success(run(root, &["import", "test.asc"]));
    assert_eq!(Path::new(&printed), target.canonicalize().unwrap());
    assert_eq!(fs::read_to_string(target).unwrap(), MOON);
    fs::remove_file(root.join("test.asc")).unwrap();
    let listing = success(run(root, &["list"]));
    assert!(
        listing
            .lines()
            .any(|line| line == format!("Moon\t{}", printed.escape_debug()))
    );
    assert_eq!(fs::read_to_string(config).unwrap(), settings);
}

#[test]
fn unicode_projects_import_only_into_the_selected_profile() {
    let first = profile();
    let second = profile();
    let project = first.path().join("project 月 with spaces");
    fs::create_dir(&project).unwrap();
    let source = project.join("月 wallpaper.ASC");
    fs::write(&source, MOON).unwrap();
    fs::write(project.join("notes.txt"), "keep this project").unwrap();
    let selected = run(first.path(), &["set", source.to_str().unwrap()]);
    assert!(!selected.status.success()); // No daemon; direct selection isn't import.
    assert!(!first.path().join(LIBRARY).exists());
    let imported = success(run(first.path(), &["import", source.to_str().unwrap()]));
    assert_eq!(
        Path::new(&imported),
        first
            .path()
            .join(LIBRARY)
            .join("月 wallpaper.asc")
            .canonicalize()
            .unwrap()
    );
    assert!(
        success(run(first.path(), &["list"]))
            .contains(&format!("Moon\t{}", imported.escape_debug()))
    );
    assert!(!success(run(second.path(), &["list"])).contains("Moon\t"));
    assert!(!second.path().join("data").exists());
    assert_eq!(fs::read_to_string(source).unwrap(), MOON);
    assert_eq!(
        fs::read_to_string(project.join("notes.txt")).unwrap(),
        "keep this project"
    );
    assert!(!first.path().join("data/config.toml").exists());
    assert!(!first.path().join("ipc").exists());
}

#[test]
fn concurrent_imports_compete_for_the_last_slot() {
    let tmp = profile();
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
    let tmp = profile();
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

#[cfg(target_os = "linux")]
#[test]
fn failed_publish_cleans_up_the_temporary_file() {
    let tmp = profile();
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
    let tmp = profile();
    let root = tmp.path();
    fs::write(root.join("test.asc"), MOON).unwrap();
    let first = success(run(root, &["import", "test.asc"]));
    assert_eq!(success(run(root, &["import", "test.asc"])), first);
    assert_eq!(success(run(root, &["import", &first])), first);
    assert_eq!(imported_files(&root.join(LIBRARY)), 1);
}

#[test]
fn name_conflict_keeps_both_files_and_reuses_the_numbered_copy() {
    let tmp = profile();
    let root = tmp.path();
    let library = root.join(LIBRARY);
    fs::create_dir_all(&library).unwrap();
    fs::write(library.join("test.asc"), MOON).unwrap();
    fs::write(root.join("test.asc"), DONUT).unwrap();
    let printed = success(run(root, &["import", "test.asc"]));
    assert_eq!(
        Path::new(&printed),
        library.join("test-2.asc").canonicalize().unwrap()
    );
    assert_eq!(fs::read_to_string(library.join("test.asc")).unwrap(), MOON);
    assert_eq!(fs::read_to_string(&printed).unwrap(), DONUT);
    assert_eq!(success(run(root, &["import", "test.asc"])), printed);
    assert_eq!(imported_files(&library), 2);
}

#[test]
fn an_unwritable_portable_library_never_falls_back_to_another_profile() {
    let tmp = profile();
    let root = tmp.path();
    fs::create_dir(root.join("data")).unwrap();
    // A non-directory is an OS-independent write failure, including when
    // elevated test accounts would bypass Unix permissions or Windows ACLs.
    fs::write(root.join(LIBRARY), "not a directory").unwrap();
    fs::write(root.join("source.asc"), MOON).unwrap();
    let output = run(root, &["import", "source.asc"]);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("can't import") && error.contains("wallpapers"),
        "{error}"
    );
    assert_eq!(
        fs::read_to_string(root.join(LIBRARY)).unwrap(),
        "not a directory"
    );
    assert_eq!(fs::read_to_string(root.join("source.asc")).unwrap(), MOON);
    assert!(!root.join("data/asciimural").exists());
    assert!(!root.join("data/config.toml").exists());
}

#[cfg(windows)]
#[test]
fn read_only_library_allows_listing_and_duplicates_but_refuses_new_imports() {
    struct DenyWrite<'a>(&'a Path, String);
    impl Drop for DenyWrite<'_> {
        fn drop(&mut self) {
            let status = Command::new("icacls")
                .arg(self.0)
                .arg("/remove:d")
                .arg(&self.1)
                .status()
                .unwrap();
            assert!(status.success(), "restore test library ACL");
        }
    }
    let tmp = profile();
    let root = tmp.path();
    let library = root.join(LIBRARY);
    fs::create_dir_all(&library).unwrap();
    fs::write(library.join("moon.asc"), MOON).unwrap();
    fs::write(root.join("duplicate.asc"), MOON).unwrap();
    fs::write(root.join("new.asc"), DONUT).unwrap();
    let identity = Command::new("whoami")
        .args(["/user", "/fo", "csv", "/nh"])
        .output()
        .unwrap();
    assert!(identity.status.success());
    // The SID is ASCII even if the account name uses the system code page.
    let identity = String::from_utf8_lossy(&identity.stdout);
    let sid = identity
        .trim()
        .rsplit(',')
        .next()
        .unwrap()
        .trim_matches('"');
    assert!(sid.starts_with("S-1-"), "expected a Windows SID");
    let guard = DenyWrite(&library, format!("*{sid}"));
    let status = Command::new("icacls")
        .arg(&library)
        .arg("/deny")
        .arg(format!("{}:(WD,AD)", guard.1))
        .status()
        .unwrap();
    assert!(status.success(), "deny writes to the test library");
    assert!(success(run(root, &["list"])).contains("Moon\t"));
    assert_eq!(
        Path::new(&success(run(root, &["import", "duplicate.asc"]))),
        library.join("moon.asc").canonicalize().unwrap()
    );
    let output = run(root, &["import", "new.asc"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("can't import"));
    assert!(!root.join("data/config.toml").exists());
    assert_eq!(fs::read_to_string(root.join("new.asc")).unwrap(), DONUT);
}

#[cfg(unix)]
#[test]
fn installed_file_imports_from_a_read_only_library() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = profile();
    let root = tmp.path();
    let library = root.join(LIBRARY);
    fs::create_dir_all(&library).unwrap();
    fs::write(library.join("moon.asc"), MOON).unwrap();
    fs::write(root.join("test.asc"), MOON).unwrap();
    fs::set_permissions(&library, fs::Permissions::from_mode(0o555)).unwrap();
    let output = run(root, &["import", "test.asc"]);
    fs::set_permissions(&library, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        Path::new(&success(output)),
        library.join("moon.asc").canonicalize().unwrap()
    );
    assert!(!library.join(".import.lock").exists());
}
