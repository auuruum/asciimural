//! Exercise the public CLI and compare fixed frames of packed script examples.

use std::fs;
use std::path::Path;
use std::process::Command;

fn decode(path: &Path) -> ((u32, u32), Vec<u8>) {
    let png = fs::File::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut reader = png::Decoder::new(std::io::BufReader::new(png))
        .read_info()
        .unwrap();
    let mut data = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut data).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgba);
    assert_eq!(info.bit_depth, png::BitDepth::Eight);
    data.truncate(info.buffer_size());
    ((info.width, info.height), data)
}

fn check(name: &str, file: &str, args: &[&str]) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let file = root.join("../../examples/scripts").join(file);
    let golden = root.join("tests/golden").join(format!("{name}.png"));
    let out = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("script-goldens")
        .join(format!("{name}.png"));
    fs::create_dir_all(out.parent().unwrap()).unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_asciimural"))
        .arg("render")
        .arg(file)
        .arg("--out")
        .arg(&out)
        .args(["--size", "640x360"])
        .args(args)
        .status()
        .unwrap();
    assert!(status.success());
    if std::env::var_os("ASCIIMURAL_UPDATE_SCRIPT_GOLDENS").is_some() {
        fs::copy(out, golden).unwrap();
        return;
    }
    let (size, actual) = decode(&out);
    let (expected_size, expected) = decode(&golden);
    assert_eq!(size, expected_size);
    let bad = actual
        .as_chunks::<4>()
        .0
        .iter()
        .zip(expected.as_chunks::<4>().0)
        .filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 2))
        .count();
    let share = bad as f64 / (f64::from(size.0) * f64::from(size.1));
    assert!(
        share <= 0.002,
        "{bad} pixels ({:.3}%) differ in {}; actual image: {}",
        share * 100.0,
        golden.display(),
        out.display()
    );
}

#[test]
fn planet() {
    check("planet-t0", "planet.asc", &[]);
    check(
        "planet-t4-cursor",
        "planet.asc",
        &[
            "--time",
            "4",
            "--cursor",
            "560,100",
            "--character-size",
            "10",
        ],
    );
}

#[test]
fn fire() {
    check("fire-t0", "fire.asc", &[]);
    check(
        "fire-t2-cursor",
        "fire.asc",
        &["--time", "2", "--cursor", "490,180"],
    );
}
