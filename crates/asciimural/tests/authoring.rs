//! Public CLI contracts that don't need a running desktop or adapter.

use std::process::Command;

#[test]
fn new_check_and_install_work_offline() {
    let tmp = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_asciimural"))
            .current_dir(tmp.path())
            .env("ASCIIMURAL_RUNTIME_DIR", tmp.path().join("ipc"))
            .args(args)
            .output()
            .unwrap()
    };
    assert!(run(&["new", "waves"]).status.success());
    assert!(
        run(&["skill", "install", "--dir", "skills"])
            .status
            .success()
    );
    let skill = "asciimural-wallpaper/SKILL.md";
    assert_eq!(
        std::fs::read(tmp.path().join("skills").join(skill)).unwrap(),
        run(&["skill", "install", "--print"]).stdout
    );
    let path = tmp.path().join("waves/waves.asc");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replace("return draw(", "return unknown(")).unwrap();
    let bad = run(&["check", "waves/waves.asc", "--json"]);
    assert_eq!(bad.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&bad.stdout).unwrap();
    assert_eq!(report["check"], 1);
    assert_eq!(report["verdict"], "invalid");
    assert!(report["errors"][0].as_str().unwrap().contains("unknown"));
    assert_eq!(report["frames"], serde_json::json!([]));

    std::fs::write(&path, include_str!("../../../examples/moon.asc")).unwrap();
    let ok = run(&["check", "waves/waves.asc", "--json", "--out", "photos"]);
    assert!(ok.status.success());
    let report: serde_json::Value = serde_json::from_slice(&ok.stdout).unwrap();
    assert_eq!(report["verdict"], "ok");
    let frames = report["frames"].as_array().unwrap();
    assert_eq!(frames.len(), 5);
    for frame in frames {
        assert!(tmp.path().join(frame["path"].as_str().unwrap()).is_file());
    }
}

#[test]
fn resources_without_a_daemon_still_emits_json() {
    let tmp = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_asciimural"))
        .env("ASCIIMURAL_RUNTIME_DIR", tmp.path().join("ipc"))
        .args(["resources", "--json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["resources"], 1);
    assert_eq!(report["daemon_running"], false);
    assert!(report["daemon"].is_null());
    assert!(report["app"].is_array());
    assert!(String::from_utf8_lossy(&out.stderr).contains("daemon not running"));
}
