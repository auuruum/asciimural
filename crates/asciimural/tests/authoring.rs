//! Offline public CLI contracts. Shader authoring needs a compute adapter,
//! but never a running daemon or desktop.

use std::process::Command;

#[test]
fn new_check_and_install_work_offline() {
    let tmp = tempfile::tempdir().unwrap();
    // Select a genuinely empty profile on every OS, including Windows where
    // known-folder APIs need not honor HOME/XDG environment overrides.
    let source = std::path::Path::new(env!("CARGO_BIN_EXE_asciimural"));
    let exe = tmp.path().join(source.file_name().unwrap());
    std::fs::hard_link(source, &exe)
        .or_else(|_| std::fs::copy(source, &exe).map(|_| ()))
        .unwrap();
    std::fs::write(tmp.path().join("portable.flag"), "").unwrap();
    let run = |args: &[&str]| {
        Command::new(&exe)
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
    let agents = std::fs::read_to_string(tmp.path().join("waves/AGENTS.md")).unwrap();
    assert!(
        agents.contains("asciimural check waves.asc --json"),
        "{agents}"
    );
    assert!(!agents.contains("{{"), "unexpanded project instructions");
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("waves/CLAUDE.md")).unwrap(),
        "@AGENTS.md\n"
    );
    for asset in [
        "SKILL.md",
        "references/shader-api.md",
        "references/asc-format.md",
        "references/script-abi.md",
        "references/performance.md",
        "gallery/plasma.asc",
        "gallery/rain.asc",
        "gallery/stars.asc",
        "gallery/tunnel.asc",
        "gallery/fire.asc",
        "gallery/planet.asc",
        "gallery/ouranos.asc",
        "gallery/earth.asc",
        "gallery/life.asc",
        "gallery/ripples.asc",
    ] {
        let installed =
            std::fs::read(tmp.path().join("skills/asciimural-wallpaper").join(asset)).unwrap();
        assert!(!installed.is_empty(), "{asset}");
        for local in [".agents", ".claude"] {
            assert_eq!(
                std::fs::read(
                    tmp.path()
                        .join("waves")
                        .join(local)
                        .join("skills/asciimural-wallpaper")
                        .join(asset)
                )
                .unwrap(),
                installed,
                "local skill differs from installed skill: {asset}",
            );
        }
    }
    let path = tmp.path().join("waves/waves.asc");
    let text = std::fs::read_to_string(&path).unwrap();
    // Check exactly what `new` produced, before making any authoring edits.
    let ok = run(&[
        "check",
        "waves/waves.asc",
        "--adapter",
        "any",
        "--json",
        "--out",
        "photos",
    ]);
    let report: serde_json::Value = serde_json::from_slice(&ok.stdout).unwrap();
    assert!(matches!(ok.status.code(), Some(0 | 2)), "{report}");
    assert_eq!(report["kind"], "shader");
    assert_eq!(report["name"], "waves");
    assert_eq!(report["errors"], serde_json::json!([]));
    assert_eq!(report["warnings"], serde_json::json!([]));
    assert_eq!(report["cost"]["screen"], serde_json::json!([1920, 1080]));
    assert_eq!(report["cost"]["character_size"], 12.0);
    assert_eq!(report["cost"]["fps"], 30.0);
    // ADR 0024: 2 ms on hardware, 5% of one core on software.
    let measured: Vec<_> = [("gpu_ms_per_frame", 2.0), ("software_percent_of_core", 5.0)]
        .into_iter()
        .filter_map(|(key, budget)| report["cost"][key].as_object().map(|m| (m, budget)))
        .collect();
    assert!(!measured.is_empty(), "no adapter measured: {report}");
    for (measure, budget) in &measured {
        assert!(!measure["on"].as_str().unwrap().is_empty());
        let value = measure["value"].as_f64().unwrap();
        assert!(value >= 0.0);
        assert_eq!(measure["budget"], *budget);
        assert_eq!(measure["ok"], value <= *budget);
    }
    let within_budget = measured
        .iter()
        .all(|(m, budget)| m["value"].as_f64().unwrap() <= *budget);
    assert_eq!(ok.status.code(), Some(if within_budget { 0 } else { 2 }));
    assert_eq!(
        report["verdict"],
        if within_budget { "ok" } else { "over budget" }
    );
    assert_eq!(report["ok"], within_budget);
    let frames = report["frames"].as_array().unwrap();
    assert_eq!(frames.len(), 5);
    for (frame, (name, time)) in frames.iter().zip([
        ("t0", 0.0),
        ("t2", 2.0),
        ("t5", 5.0),
        ("mouse", 2.0),
        ("click", 2.3),
    ]) {
        assert_eq!(frame["time"], time);
        assert_eq!(
            frame["path"],
            format!("photos/{name}.png").replace('/', std::path::MAIN_SEPARATOR_STR)
        );
        assert_png(
            &tmp.path().join(frame["path"].as_str().unwrap()),
            (1280, 720),
        );
    }
    assert!(frames[0]["cursor"].is_null());
    assert_eq!(frames[3]["cursor"], serde_json::json!([640.0, 360.0]));
    assert!(frames[4]["click_age"].as_f64().unwrap() > 0.0);
    let render = run(&[
        "render",
        "waves/waves.asc",
        "--adapter",
        "any",
        "--out",
        "still.png",
        "--size",
        "320x180",
        "--time",
        "2",
        "--cursor",
        "160,90",
    ]);
    assert!(
        render.status.success(),
        "{}",
        String::from_utf8_lossy(&render.stderr)
    );
    assert_png(&tmp.path().join("still.png"), (320, 180));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    std::fs::write(&path, text.replace("return draw(", "return unknown(")).unwrap();
    let bad = run(&["check", "waves/waves.asc", "--json"]);
    assert_eq!(bad.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&bad.stdout).unwrap();
    assert_eq!(report["check"], 1);
    assert_eq!(report["verdict"], "invalid");
    assert!(report["errors"][0].as_str().unwrap().contains("unknown"));
    assert_eq!(report["frames"], serde_json::json!([]));

    assert!(
        !tmp.path().join("ipc").exists(),
        "offline authoring must not bind IPC"
    );
    assert!(
        !tmp.path().join("data").exists(),
        "authoring must not initialize the profile"
    );
}

/// A valid but far too expensive shader is measured, named with its
/// adapter and refused, on whatever adapters this machine has.
#[test]
fn an_over_budget_shader_is_reported_with_the_adapter_that_measured_it() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("heavy.asc");
    std::fs::write(
        &file,
        "asciimural 1\nkind = \"shader\"\nname = \"heavy\"\nabi = 1\nfps = 30\n---\n@wgsl\n\
         fn cell(c: Cell) -> Out {\n    var v = f32(c.col) * 0.01 + c.time;\n    \
         for (var i = 0u; i < u32(c.size.x) * 6u; i++) { v = sin(v * 1.7 + f32(c.row)); }\n    \
         return draw(ramp(abs(v)), vec3f(1.0), vec3f(0.0));\n}\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_asciimural"))
        .arg("check")
        .arg(&file)
        .args(["--adapter", "any", "--json", "--out"])
        .arg(tmp.path().join("photos"))
        .output()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let software = &report["cost"]["software_percent_of_core"];
    if software.is_null() {
        let required = std::env::var("ASCIIMURAL_REQUIRE_GPU_TEST").as_deref() == Ok("software");
        assert!(!required, "{report}");
        eprintln!("over-budget shader: skipped, no software adapter");
        return;
    }
    eprintln!(
        "over-budget shader: {} of a core on {}",
        software["value"], software["on"]
    );
    assert_eq!(output.status.code(), Some(2), "{report}");
    assert_eq!(report["verdict"], "over budget");
    assert_eq!(software["ok"], false);
    assert!(software["value"].as_f64().unwrap() > 5.0);
    assert!(!software["on"].as_str().unwrap().is_empty());
}

/// `check` and `import` follow the GPU setting like the wallpaper does. An
/// explicit `--adapter` decides alone.
#[test]
fn an_explicit_adapter_overrides_the_gpu_setting() {
    let tmp = tempfile::tempdir().unwrap();
    let source = std::path::Path::new(env!("CARGO_BIN_EXE_asciimural"));
    let exe = tmp.path().join(source.file_name().unwrap());
    std::fs::hard_link(source, &exe)
        .or_else(|_| std::fs::copy(source, &exe).map(|_| ()))
        .unwrap();
    std::fs::write(tmp.path().join("portable.flag"), "").unwrap();
    std::fs::create_dir(tmp.path().join("data")).unwrap();
    let config = tmp.path().join("data/config.toml");
    std::fs::write(&config, "renderer = \"cpu\"\ngpu = \"No Such GPU\"\n").unwrap();
    std::fs::write(
        tmp.path().join("tint.asc"),
        "asciimural 1\nkind = \"shader\"\nname = \"tint\"\nabi = 1\nfps = 1\n---\n@wgsl\n\
         fn cell(c: Cell) -> Out { return draw(35u, vec3f(1.0), vec3f(0.0)); }\n",
    )
    .unwrap();
    let check = |adapter: &[&str]| {
        let output = Command::new(&exe)
            .current_dir(tmp.path())
            .env("ASCIIMURAL_RUNTIME_DIR", tmp.path().join("ipc"))
            .args(["check", "tint.asc", "--json", "--out", "photos"])
            .args(adapter)
            .output()
            .unwrap();
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let missing = "the GPU \"No Such GPU\" was not found";
    // The setting names a GPU: nothing else may stand in for it.
    let saved = check(&[]);
    assert!(saved["cost"]["gpu_ms_per_frame"].is_null(), "{saved}");
    let text = saved.to_string().replace("\\\"", "\"");
    assert!(text.contains(missing), "{text}");
    for explicit in ["any", "gpu", "software"] {
        let report = check(&["--adapter", explicit]).to_string();
        assert!(!report.contains("No Such GPU"), "{explicit}: {report}");
    }
    // Only the software adapter was asked for: no GPU is opened for it.
    let software = check(&["--adapter", "software"]);
    assert!(software["cost"]["gpu_ms_per_frame"].is_null(), "{software}");
    if !software["cost"].is_null() {
        let notes = software["cost"]["notes"].to_string();
        assert!(notes.contains("only the software adapter"), "{notes}");
    }
}

fn assert_png(path: &std::path::Path, size: (u32, u32)) {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    assert_eq!((reader.info().width, reader.info().height), size);
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let output = reader.next_frame(&mut pixels).unwrap();
    let pixel_bytes = output.line_size / size.0 as usize;
    assert!(
        pixels[..output.buffer_size()]
            .chunks_exact(pixel_bytes)
            .any(|pixel| pixel != &pixels[..pixel_bytes]),
        "uniform preview"
    );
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
    assert_eq!(report["resources"], 2);
    assert_eq!(report["daemon_running"], false);
    assert!(report["daemon"].is_null());
    assert!(report["app"].is_array());
    assert!(String::from_utf8_lossy(&out.stderr).contains("daemon not running"));
}
