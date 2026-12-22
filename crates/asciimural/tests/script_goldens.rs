//! Exercise the public CLI and compare fixed frames of packed script
//! examples, and of their shader ports, with the same golden images.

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
    compare(
        name,
        &root.join("../../examples/scripts").join(file),
        args,
        name,
    );
}

/// The shader port must draw the script's golden picture.
fn check_shader(name: &str, file: &str, args: &[&str]) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let adapter =
        std::env::var("ASCIIMURAL_SHADER_ADAPTER").unwrap_or_else(|_| "software".to_owned());
    let mut args = args.to_vec();
    args.extend(["--adapter", &adapter]);
    compare(
        name,
        &root.join("../../examples/shaders").join(file),
        &args,
        &format!("shader-{name}"),
    );
}

fn compare(name: &str, file: &Path, args: &[&str], out_name: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let golden = root.join("tests/golden").join(format!("{name}.png"));
    let out = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("script-goldens")
        .join(format!("{out_name}.png"));
    fs::create_dir_all(out.parent().unwrap()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_asciimural"))
        .arg("render")
        .arg(file)
        .arg("--out")
        .arg(&out)
        .args(args)
        .args(if args.contains(&"--size") {
            &[][..]
        } else {
            &["--size", "640x360"][..]
        })
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success()
        && stderr.contains("no software GPU adapter")
        && std::env::var_os("ASCIIMURAL_REQUIRE_GPU_TEST").is_none()
    {
        eprintln!("skipping {out_name}: {stderr}");
        return;
    }
    assert!(output.status.success(), "{stderr}");
    if out_name != name {
        // Name what really ran: software is never evidence for hardware.
        let stdout = String::from_utf8_lossy(&output.stdout);
        let ran = stdout.trim();
        eprintln!("{out_name}: {ran}");
        assert!(ran.starts_with("shader ran on "), "{ran:?}");
        match args.last() {
            Some(&"software") => assert!(ran.ends_with("software)"), "{ran}"),
            Some(&"gpu") => assert!(!ran.ends_with("software)"), "{ran}"),
            _ => {}
        }
        if std::env::var("WGPU_BACKEND").as_deref() == Ok("dx12") {
            assert!(ran.contains("(Dx12, "), "{ran}");
        }
    }
    // Refreshing copies the script pictures only. The shader comparisons
    // would race the copies (tests run in parallel), so they are skipped.
    if std::env::var_os("ASCIIMURAL_UPDATE_SCRIPT_GOLDENS").is_some() {
        if out_name == name {
            fs::copy(out, golden).unwrap();
        }
        return;
    }
    let (size, actual) = decode(&out);
    let (expected_size, expected) = decode(&golden);
    assert_eq!(size, expected_size);
    if out_name != name {
        let max = actual
            .iter()
            .zip(&expected)
            .map(|(x, y)| x.abs_diff(*y))
            .max()
            .unwrap();
        assert!(
            max <= 1,
            "{out_name} differs by {max}/255; actual image: {}",
            out.display()
        );
        return;
    }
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

#[test]
fn planet_shader_matches_the_script() {
    check_shader("planet-t0", "planet.asc", &[]);
    check_shader(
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

/// Earth has no script twin, so its goldens come from the shader itself.
#[test]
fn earth_shader() {
    check_shader("earth-t0", "earth.asc", &[]);
    check_shader(
        "earth-t21-cursor",
        "earth.asc",
        &["--time", "21", "--cursor", "350,200"],
    );
}

#[test]
fn fire_shader_matches_the_script() {
    check_shader("fire-t0", "fire.asc", &[]);
    check_shader(
        "fire-t2-cursor",
        "fire.asc",
        &["--time", "2", "--cursor", "490,180"],
    );
}

/// Both styles. Rounding may flip a few characters or dither dots between
/// drivers, so this allows the scripts' small share of different pixels.
#[test]
fn ouranos_shader() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let letters = root.join("../../examples/shaders/ouranos.asc");
    let text = fs::read_to_string(&letters).unwrap();
    let in_dots = text.replace(r#"default = "letters""#, r#"default = "dots""#);
    assert_ne!(in_dots, text);
    let dots = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ouranos-dots.asc");
    fs::write(&dots, in_dots).unwrap();
    let adapter =
        std::env::var("ASCIIMURAL_SHADER_ADAPTER").unwrap_or_else(|_| "software".to_owned());
    for (name, file) in [("ouranos-letters", &letters), ("ouranos-dots", &dots)] {
        compare(
            name,
            file,
            &[
                "--time",
                "2",
                "--character-size",
                "6",
                "--size",
                "1280x960",
                "--adapter",
                &adapter,
            ],
            name,
        );
    }
}

/// Neither explicit class substitutes the other when the backend filter
/// leaves no adapter, and the message says which class is missing.
#[test]
fn a_filter_without_adapters_reports_the_missing_class() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    // A backend this system doesn't have.
    let filter = if cfg!(target_os = "macos") {
        "dx12"
    } else {
        "metal"
    };
    for (adapter, expected) in [
        ("software", "no software GPU adapter"),
        ("gpu", "no hardware GPU found"),
        ("any", "no software GPU adapter"),
    ] {
        let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("missing-{adapter}.png"));
        let _ = fs::remove_file(&out);
        let output = Command::new(env!("CARGO_BIN_EXE_asciimural"))
            .env("WGPU_BACKEND", filter)
            .arg("render")
            .arg(root.join("../../examples/shaders/planet.asc"))
            .arg("--out")
            .arg(&out)
            .args(["--adapter", adapter])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{adapter}");
        assert!(stderr.contains(expected), "{adapter}: {stderr}");
        if cfg!(windows) && adapter != "gpu" {
            assert!(
                stderr.contains("WGPU_BACKEND excludes DirectX 12"),
                "{stderr}"
            );
        }
        assert!(!out.exists(), "{adapter} drew something");
    }
}
