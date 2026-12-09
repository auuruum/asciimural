//! Generates the example wallpapers in `examples/`.
//!
//! ```sh
//! cargo run -p asciimural-core --example gen-examples           # write them
//! cargo run -p asciimural-core --example gen-examples -- --check # verify
//! ```
//!
//! The output is deterministic, so `--check` fails if a committed file was
//! edited by hand or the generator changed without regenerating.

use std::f32::consts::TAU;
use std::path::PathBuf;
use std::process::ExitCode;

use asciimural_core::asc::{Content, Input, Meta, Wallpaper};
use asciimural_core::{Cell, Grid, Rgb};

fn main() -> ExitCode {
    let check = std::env::args().any(|a| a == "--check");
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut ok = true;
    for (file, wp) in [
        ("moon.asc", moon()),
        ("fire.asc", fire()),
        ("donut.asc", donut()),
    ] {
        let text = wp.to_asc().expect("generated wallpapers are valid");
        let path = dir.join(file);
        if check {
            let current = std::fs::read_to_string(&path).unwrap_or_default();
            if current != text {
                eprintln!("{} is out of date; run the generator", path.display());
                ok = false;
            }
        } else {
            std::fs::write(&path, text).expect("can write the example");
            println!("wrote {}", path.display());
        }
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

const BG: Rgb = Rgb::BLACK;

fn blank() -> Cell {
    Cell::blank(asciimural_core::asc::DEFAULT_FG, BG)
}

fn hex(s: &str) -> Rgb {
    Rgb::from_hex(s).expect("valid color")
}

/// A deterministic hash in 0..1.
fn hash(x: i32, y: i32, s: i32) -> f32 {
    let mut h = (x as u32)
        .wrapping_mul(374_761_393)
        .wrapping_add((y as u32).wrapping_mul(668_265_263))
        .wrapping_add((s as u32).wrapping_mul(2_246_822_519));
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^= h >> 16;
    (h & 0xff_ffff) as f32 / 16_777_216.0
}

/// A full moon with craters and a few stars.
fn moon() -> Wallpaper {
    let (cols, rows) = (96, 36);
    let mut g = Grid::new(cols, rows, blank());
    let shades = [
        hex("#5c5546"),
        hex("#9c917a"),
        hex("#d6c9a6"),
        hex("#f2e8c9"),
    ];
    let ramp = [':', '-', '=', '+', '*', '#', '%', '@'];
    let (cx, cy, r) = (48.0f32, 18.0f32, 15.0f32);
    let aspect = 0.5; // cells are about twice as tall as wide
    let craters = [
        (-5.0, -4.0, 3.5),
        (4.0, 3.0, 2.5),
        (6.5, -6.0, 1.8),
        (-3.0, 7.0, 2.2),
        (-9.0, 2.0, 1.6),
    ];

    for row in 0..rows {
        for col in 0..cols {
            let x = (col as f32 + 0.5 - cx) * aspect;
            let y = row as f32 + 0.5 - cy;
            let d = (x * x + y * y).sqrt();
            if d < r {
                // Lit from the upper left.
                let z = (r * r - d * d).sqrt() / r;
                let (nx, ny) = (x / r, y / r);
                let mut light = (-0.5 * nx - 0.45 * ny + 0.75 * z).clamp(0.0, 1.0);
                for (kx, ky, kr) in craters {
                    let cd = ((x - kx).powi(2) + (y - ky).powi(2)).sqrt();
                    if cd < kr {
                        light *= 0.55 + 0.35 * (cd / kr);
                    }
                }
                light = (light * 0.9 + 0.1 * hash(col as i32, row as i32, 7)).clamp(0.0, 0.999);
                let ch = ramp[(light * ramp.len() as f32) as usize];
                let fg = shades[(light * shades.len() as f32) as usize];
                g.set(col, row, Cell { ch, fg, bg: BG });
            } else if hash(col as i32, row as i32, 1) < 0.012 {
                let star = if hash(col as i32, row as i32, 2) < 0.3 {
                    '*'
                } else {
                    '.'
                };
                let fg = if hash(col as i32, row as i32, 3) < 0.5 {
                    hex("#8a8f9e")
                } else {
                    hex("#c8ccd8")
                };
                g.set(
                    col,
                    row,
                    Cell {
                        ch: star,
                        fg,
                        bg: BG,
                    },
                );
            }
        }
    }
    Wallpaper {
        meta: Meta {
            author: Some("asciimural".into()),
            description: Some("A full moon over a quiet sky.".into()),
            accent: Some(hex("#e8d9a8")),
            ..Meta::named("Moon")
        },
        content: Content::Static(g),
    }
}

/// Smooth value noise that repeats every `period` lattice cells vertically.
fn noise(x: f32, y: f32, period: i32) -> f32 {
    let (xi, yi) = (x.floor() as i32, y.floor() as i32);
    let (xf, yf) = (x - xi as f32, y - yi as f32);
    let s = |t: f32| t * t * (3.0 - 2.0 * t);
    let v = |dx: i32, dy: i32| hash(xi + dx, (yi + dy).rem_euclid(period), 11);
    let top = v(0, 0) + (v(1, 0) - v(0, 0)) * s(xf);
    let bottom = v(0, 1) + (v(1, 1) - v(0, 1)) * s(xf);
    top + (bottom - top) * s(yf)
}

/// Flames rising from the bottom. Loops seamlessly.
fn fire() -> Wallpaper {
    let (cols, rows, frames) = (72, 26, 48);
    let ramp = [' ', '.', ':', '-', '=', '+', '*', '#', '%', '@'];
    let colors = [
        hex("#3a0a06"),
        hex("#6e1408"),
        hex("#a8240a"),
        hex("#d8440e"),
        hex("#f06a18"),
        hex("#ff9a2e"),
        hex("#ffc44d"),
        hex("#ffe9a3"),
    ];
    // Noise scrolls up by exactly one period over the loop.
    let (period, scale) = (8, 4.0f32);
    let grids = (0..frames)
        .map(|f| {
            let phase = f as f32 / frames as f32;
            let mut g = Grid::new(cols, rows, blank());
            for row in 0..rows {
                // 0 at the bottom row, 1 at the top.
                let up = 1.0 - (row as f32 + 0.5) / rows as f32;
                for col in 0..cols {
                    let ny = row as f32 / scale + phase * period as f32;
                    let nx = col as f32 / 5.0;
                    let n = 0.6 * noise(nx, ny, period)
                        + 0.4 * noise(nx * 2.0 + 17.0, ny * 2.0, period * 2);
                    // Wide at the base, narrowing to tongues at the top.
                    let across = ((col as f32 + 0.5) / cols as f32 * 2.0 - 1.0).abs();
                    let width = 1.0 - up * 0.55;
                    let body = (1.0 - (across / width).powi(2)).max(0.0);
                    let heat = body * (1.15 - up * 1.2) + (n - 0.5) * (0.3 + up) * body.sqrt();
                    let v = heat.clamp(0.0, 0.999);
                    let ch = ramp[(v * ramp.len() as f32) as usize];
                    if ch != ' ' {
                        let fg = colors[(v * colors.len() as f32) as usize];
                        g.set(col, row, Cell { ch, fg, bg: BG });
                    }
                }
            }
            g
        })
        .collect();
    Wallpaper {
        meta: Meta {
            author: Some("asciimural".into()),
            description: Some("A campfire that never goes out.".into()),
            accent: Some(hex("#ff8a3d")),
            fps: Some(12.0),
            input: vec![Input::Mouse],
            ..Meta::named("Fire")
        },
        content: Content::Frames(grids),
    }
}

/// A spinning donut, lit from above. Loops seamlessly.
fn donut() -> Wallpaper {
    let (cols, rows, frames) = (64, 30, 40);
    let ramp: Vec<char> = ".,-~:;=!*#$@".chars().collect();
    let shades = [
        hex("#7a4a1c"),
        hex("#b8732c"),
        hex("#f2b45c"),
        hex("#ffe2ad"),
    ];
    let grids = (0..frames)
        .map(|f| {
            let a = TAU * f as f32 / frames as f32; // one turn around x
            let b = a * 2.0; // two turns around z
            let (sa, ca, sb, cb) = (a.sin(), a.cos(), b.sin(), b.cos());
            let mut depth = vec![0.0f32; cols * rows];
            let mut g = Grid::new(cols, rows, blank());
            let (r1, r2, k2) = (1.0f32, 2.0f32, 5.0f32);
            let k1 = cols as f32 * k2 * 3.0 / (8.0 * (r1 + r2)) * 0.95;
            let mut theta = 0.0f32;
            while theta < TAU {
                let (st, ct) = theta.sin_cos();
                let mut phi = 0.0f32;
                while phi < TAU {
                    let (sp, cp) = phi.sin_cos();
                    let cx = r2 + r1 * ct;
                    let cy = r1 * st;
                    let x = cx * (cb * cp + sa * sb * sp) - cy * ca * sb;
                    let y = cx * (sb * cp - sa * cb * sp) + cy * ca * cb;
                    let z = k2 + ca * cx * sp + cy * sa;
                    let ooz = 1.0 / z;
                    let xp = (cols as f32 / 2.0 + k1 * ooz * x) as isize;
                    let yp = (rows as f32 / 2.0 - k1 * ooz * y * 0.5) as isize;
                    let lum = cp * ct * sb - ca * ct * sp - sa * st + cb * (ca * st - ct * sa * sp);
                    if lum > 0.0
                        && (0..cols as isize).contains(&xp)
                        && (0..rows as isize).contains(&yp)
                    {
                        let i = yp as usize * cols + xp as usize;
                        if ooz > depth[i] {
                            depth[i] = ooz;
                            let l = (lum / 1.5).clamp(0.0, 0.999);
                            let ch = ramp[(l * ramp.len() as f32) as usize];
                            let fg = shades[(l * shades.len() as f32) as usize];
                            g.set(xp as usize, yp as usize, Cell { ch, fg, bg: BG });
                        }
                    }
                    phi += 0.02;
                }
                theta += 0.07;
            }
            g
        })
        .collect();
    Wallpaper {
        meta: Meta {
            author: Some("asciimural".into()),
            description: Some("The classic spinning ASCII donut.".into()),
            accent: Some(hex("#f2b45c")),
            fps: Some(15.0),
            input: vec![Input::Mouse],
            ..Meta::named("Donut")
        },
        content: Content::Frames(grids),
    }
}
