//! Compile and render a loose file using the binary's embedded SDK.

use std::fs;
use std::process::Command;

#[test]
fn build_and_render_without_shipping_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("hello.rs");
    let packed = dir.path().join("hello.asc");
    let png = dir.path().join("hello.png");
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

    let status = Command::new(env!("CARGO_BIN_EXE_asciimural"))
        .arg("build")
        .arg(script)
        .arg("--no-source")
        .status()
        .unwrap();
    assert!(status.success());
    let text = fs::read_to_string(&packed).unwrap();
    assert!(text.contains("name = \"hello\""));
    assert!(text.contains("@wasm\n"));
    assert!(!text.contains("@source"));

    let status = Command::new(env!("CARGO_BIN_EXE_asciimural"))
        .arg("render")
        .arg(packed)
        .arg("--out")
        .arg(&png)
        .args(["--size", "128x72"])
        .status()
        .unwrap();
    assert!(status.success());
    assert!(fs::read(png).unwrap().starts_with(b"\x89PNG"));
}
