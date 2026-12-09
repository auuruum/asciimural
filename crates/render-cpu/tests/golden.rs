//! Golden-image tests: render fixed frames of the example wallpapers and
//! compare them with the committed PNGs in `tests/golden/`.
//!
//! After an intentional visual change, regenerate them with
//!
//! ```sh
//! ASCIIMURAL_UPDATE_GOLDENS=1 cargo test -p asciimural-render-cpu --test golden
//! ```
//!
//! and commit the new PNGs in the same pull request. On a mismatch the
//! actual image and a diff are written next to the test binary's temp
//! folder (the failure message prints the paths).

use std::path::{Path, PathBuf};

use asciimural_core::{Effects, Fit, Wallpaper};
use asciimural_render_cpu::{Font, Renderer, Still, render_still};

/// Channel differences up to this are ignored (rounding).
const TOLERANCE: u8 = 2;
/// At most this share of pixels may differ by more than `TOLERANCE`. Leaves
/// room for a few cells whose character flips because a platform's math
/// library rounds differently.
const MAX_DIFF_SHARE: f64 = 0.002;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn load(name: &str) -> Wallpaper {
    let path = root().join("../../examples").join(name);
    let text = std::fs::read_to_string(&path).unwrap();
    Wallpaper::parse(&text).unwrap().wallpaper
}

fn decode(path: &Path) -> Option<(u32, u32, Vec<u8>)> {
    let file = std::fs::File::open(path).ok()?;
    let mut reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    buf.truncate(info.buffer_size());
    Some((info.width, info.height, buf))
}

fn check(name: &str, file: &str, still: Still) {
    let wallpaper = load(file);
    let mut renderer = Renderer::new(Font::bundled());
    let canvas = render_still(&mut renderer, &wallpaper, &still).unwrap();
    let golden = root().join("tests/golden").join(format!("{name}.png"));

    if std::env::var_os("ASCIIMURAL_UPDATE_GOLDENS").is_some() {
        let f = std::fs::File::create(&golden).unwrap();
        canvas.write_png(f).unwrap();
        return;
    }

    let actual = canvas.to_rgba();
    let (w, h) = (canvas.width(), canvas.height());
    let failure = match decode(&golden) {
        None => Some(format!("{} is missing or unreadable", golden.display())),
        Some((gw, gh, _)) if (gw, gh) != (w, h) => {
            Some(format!("size {w}×{h} differs from the golden {gw}×{gh}"))
        }
        Some((_, _, expected)) => {
            let mut diff = vec![0u8; actual.len()];
            let mut bad = 0usize;
            for (i, (a, e)) in actual
                .as_chunks::<4>()
                .0
                .iter()
                .zip(expected.as_chunks::<4>().0)
                .enumerate()
            {
                let d = (0..3).map(|k| a[k].abs_diff(e[k])).max().unwrap_or(0);
                if d > TOLERANCE {
                    bad += 1;
                    diff[i * 4..i * 4 + 4].copy_from_slice(&[255, 0, 255, 255]);
                } else {
                    // Faded copy of the golden, so the changes stand out.
                    for k in 0..3 {
                        diff[i * 4 + k] = e[k] / 4;
                    }
                    diff[i * 4 + 3] = 255;
                }
            }
            let share = bad as f64 / (w as f64 * h as f64);
            (share > MAX_DIFF_SHARE).then(|| {
                let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("golden-failures");
                std::fs::create_dir_all(&out).unwrap();
                let diff_path = out.join(format!("{name}.diff.png"));
                let f = std::fs::File::create(&diff_path).unwrap();
                let mut enc = png::Encoder::new(f, w, h);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                enc.write_header().unwrap().write_image_data(&diff).unwrap();
                format!(
                    "{bad} pixels ({:.3}%) differ; diff (magenta = changed): {}",
                    share * 100.0,
                    diff_path.display()
                )
            })
        }
    };

    if let Some(why) = failure {
        let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("golden-failures");
        std::fs::create_dir_all(&out).unwrap();
        let actual_path = out.join(format!("{name}.png"));
        canvas
            .write_png(std::fs::File::create(&actual_path).unwrap())
            .unwrap();
        panic!(
            "golden image `{name}` does not match: {why}\nactual image: {}\n\
             If the change is intentional, run\n  \
             ASCIIMURAL_UPDATE_GOLDENS=1 cargo test -p asciimural-render-cpu --test golden",
            actual_path.display()
        );
    }
}

fn still(width: u32, height: u32, time: f64, fit: Fit) -> Still {
    Still {
        time,
        fit,
        ..Still::new(width, height)
    }
}

#[test]
fn moon_fit() {
    check("moon-fit", "moon.asc", still(640, 360, 0.0, Fit::Fit));
}

#[test]
fn moon_portrait_fill() {
    check(
        "moon-portrait-fill",
        "moon.asc",
        still(360, 640, 0.0, Fit::Fill),
    );
}

#[test]
fn fire_frames() {
    check("fire-t0", "fire.asc", still(640, 360, 0.0, Fit::Fit));
    check("fire-t1.3", "fire.asc", still(640, 360, 1.3, Fit::Fit));
}

#[test]
fn donut_fill() {
    check("donut-t0.5", "donut.asc", still(640, 360, 0.5, Fit::Fill));
}

#[test]
fn effects_glow_and_lens() {
    check(
        "fire-glow-lens",
        "fire.asc",
        Still {
            effects: "glow,lens".parse::<Effects>().unwrap(),
            cursor: Some((320.0, 220.0)),
            ..still(640, 360, 0.5, Fit::Fit)
        },
    );
}

#[test]
fn effects_ripple() {
    check(
        "moon-ripple",
        "moon.asc",
        Still {
            effects: "ripple".parse::<Effects>().unwrap(),
            cursor: Some((300.0, 160.0)),
            ripple_age: Some(0.35),
            ..still(640, 360, 0.0, Fit::Fit)
        },
    );
}
