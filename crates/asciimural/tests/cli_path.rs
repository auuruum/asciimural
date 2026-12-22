//! `asciimural path` through the shipped binary. Every run gets a scratch
//! home and environment; the real PATH, shell files and registry are never
//! used (on Windows only portable copies run here, which read nothing).
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn copy(dir: &Path, portable: bool) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let exe = dir.join(if cfg!(windows) {
        "asciimural.exe"
    } else {
        "asciimural"
    });
    std::fs::hard_link(env!("CARGO_BIN_EXE_asciimural"), &exe)
        .or_else(|_| std::fs::copy(env!("CARGO_BIN_EXE_asciimural"), &exe).map(|_| ()))
        .unwrap();
    if portable {
        std::fs::write(dir.join("portable.flag"), "").unwrap();
    }
    exe
}

/// A command with nothing from the real environment but what it needs.
fn isolated(program: impl AsRef<std::ffi::OsStr>, home: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("SHELL", "/bin/bash")
        .env("PATH", "/usr/bin:/bin");
    if cfg!(windows) {
        for key in ["SystemRoot", "TEMP", "TMP"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
    }
    command
}

fn text(output: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn portable_copies_never_change_the_terminal_setup() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let exe = copy(&root.join("portable café 日本"), true);
    let home = root.join("home");
    std::fs::create_dir(&home).unwrap();
    let explanation = "Portable copies never change your terminal setup.";
    for (args, ok) in [
        (&["path"][..], true),
        (&["path", "add"][..], false),
        (&["path", "remove"][..], false),
    ] {
        let output = isolated(&exe, &home).args(args).output().unwrap();
        let (stdout, stderr) = text(&output);
        assert_eq!(output.status.success(), ok, "{args:?}: {stdout}{stderr}");
        assert!(
            stdout.contains(explanation) || stderr.contains(explanation),
            "{args:?}: {stdout}{stderr}"
        );
    }
    assert_eq!(std::fs::read_dir(&home).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn a_new_terminal_in_another_folder_runs_the_copy_that_was_set_up() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let home = root.join("home Zoë 日本");
    let elsewhere = root.join("projects ü");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    let exe = copy(&root.join("opt café/asciimural 1"), false);
    let startup = if cfg!(target_os = "macos") {
        ".bash_profile"
    } else {
        ".bashrc"
    };
    let rc = home.join(startup);
    std::fs::write(&rc, "alias ll='ls -l'\n").unwrap();
    let run = |args: &[&str]| {
        let output = isolated(&exe, &home)
            .args(args)
            .current_dir(&elsewhere)
            .output()
            .unwrap();
        let (stdout, stderr) = text(&output);
        assert!(output.status.success(), "{args:?}: {stdout}{stderr}");
        stdout
    };

    let plan = run(&["path"]);
    assert!(plan.contains(&format!("~/{startup}")), "{plan}");
    run(&["path", "add"]);
    let link = home.join(".local/bin/asciimural");
    assert_eq!(std::fs::read_link(&link).unwrap(), exe);

    // A new bash reads its startup file and finds this copy from anywhere.
    let output = isolated("/bin/bash", &home)
        .arg("-c")
        .arg(format!(". ~/{startup} && cd \"$1\" && asciimural path"))
        .arg("bash")
        .arg(&elsewhere)
        .output()
        .unwrap();
    let (stdout, stderr) = text(&output);
    assert!(output.status.success(), "{stdout}{stderr}");
    assert_eq!(stdout, "Terminals can run asciimural from any folder.\n");

    // Removal keeps what the user added since.
    let mut edited = std::fs::read_to_string(&rc).unwrap();
    edited.push_str("export EDITOR=vi\n");
    std::fs::write(&rc, edited).unwrap();
    run(&["path", "remove"]);
    assert_eq!(
        std::fs::read_to_string(&rc).unwrap(),
        "alias ll='ls -l'\nexport EDITOR=vi\n"
    );
    assert!(std::fs::symlink_metadata(&link).is_err());
    assert!(run(&["path"]).contains("Turning this on"));
}
