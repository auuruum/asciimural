//! Compile and render a loose file using the binary's embedded SDK.

use std::fs;
use std::process::Command;

#[test]
fn build_and_render_without_shipping_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("author café 日本");
    fs::create_dir(&work).unwrap();
    let source = std::path::Path::new(env!("CARGO_BIN_EXE_asciimural"));
    let exe = work.join(source.file_name().unwrap());
    fs::hard_link(source, &exe)
        .or_else(|_| fs::copy(source, &exe).map(|_| ()))
        .unwrap();
    fs::write(work.join("portable.flag"), "").unwrap();
    let script = work.join("hello café 日本.rs");
    let packed = work.join("hello café 日本.asc");
    let png = work.join("hello café 日本.png");
    fs::write(
        &script,
        r#"
use asciimural_sdk::{Canvas, Rgb, Wallpaper, wallpaper};

struct Hello;
impl Wallpaper for Hello {
    fn new(_: u64) -> Self { Hello }
    fn draw(&mut self, canvas: &mut Canvas, _: f64) {
        canvas.text(0, 0, "hello", Rgb::WHITE, Rgb::BLACK);
    }
}
wallpaper!(Hello);
"#,
    )
    .unwrap();

    let status = Command::new(&exe)
        .arg("build")
        .env("ASCIIMURAL_RUNTIME_DIR", work.join("ipc"))
        .arg(&script)
        .arg("--no-source")
        .status()
        .unwrap();
    assert!(status.success());
    let text = fs::read_to_string(&packed).unwrap();
    assert!(text.contains("name = \"hello café 日本\""));
    assert!(text.contains("@wasm\n"));
    assert!(!text.contains("@source"));

    let status = Command::new(&exe)
        .arg("render")
        .env("ASCIIMURAL_RUNTIME_DIR", work.join("ipc"))
        .arg(&packed)
        .arg("--out")
        .arg(&png)
        .args(["--size", "128x72"])
        .status()
        .unwrap();
    assert!(status.success());
    let decoder = png::Decoder::new(std::io::BufReader::new(fs::File::open(&png).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    assert_eq!((reader.info().width, reader.info().height), (128, 72));
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut pixels).unwrap();

    let sources = work.join("with sources café 日本.asc");
    let output = Command::new(&exe)
        .env("ASCIIMURAL_RUNTIME_DIR", work.join("ipc"))
        .arg("build")
        .arg(&script)
        .arg("--out")
        .arg(&sources)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = fs::read_to_string(&sources).unwrap();
    assert!(text.contains("@source Cargo.toml\n"));
    assert!(text.contains("@source src/lib.rs\n"));
    assert!(text.contains("wallpaper!(Hello)"));
    // Both modules remain usable after the author's source has gone away.
    fs::remove_file(script).unwrap();
    for file in [packed, sources] {
        let output = Command::new(&exe)
            .env("ASCIIMURAL_RUNTIME_DIR", work.join("ipc"))
            .arg("check")
            .arg(file)
            .args(["--json", "--out"])
            .arg(work.join("previews"))
            .output()
            .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(matches!(output.status.code(), Some(0 | 2)), "{report}");
        assert_eq!(report["kind"], "script");
        assert_eq!(report["frames"].as_array().unwrap().len(), 5);
        assert!(
            report["cost"]["script_percent_of_core"]["value"].is_number(),
            "{report}"
        );
    }
    assert!(!work.join("ipc").exists());
    assert!(
        !work.join("data").exists(),
        "script authoring initialized the profile"
    );
}
