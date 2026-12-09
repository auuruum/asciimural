//! Built-in mouse effects. They work on any grid, so on every wallpaper kind
//! and every platform.
//!
//! - **Glow**: characters near the cursor get denser and brighter; faint
//!   dust appears in empty space.
//! - **Ripple**: a click sends a ring outwards that pushes characters aside.
//! - **Lens**: a magnifying glass around the cursor.
//!
//! [`apply`] is a pure function of the source grid, the input state and the
//! time, so the same inputs always give the same picture.

use std::fmt;
use std::str::FromStr;

use crate::{Cell, Grid, Rgb};

/// How long a ripple lasts, in seconds.
pub const RIPPLE_LIFETIME: f32 = 1.2;

/// Which effects are on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Effects {
    pub glow: bool,
    pub ripple: bool,
    pub lens: bool,
}

impl Default for Effects {
    /// Glow and ripple on, lens off (as in `docs/design.md`).
    fn default() -> Self {
        Effects {
            glow: true,
            ripple: true,
            lens: false,
        }
    }
}

impl Effects {
    pub const NONE: Effects = Effects {
        glow: false,
        ripple: false,
        lens: false,
    };

    /// Whether drawing `input` with these effects changes anything.
    pub fn visible(&self, input: &InputState) -> bool {
        let pointer = input.pointer.is_some_and(|p| p.presence > 0.0);
        ((self.glow || self.lens) && pointer)
            || (self.ripple && input.ripples.iter().any(|r| r.age < RIPPLE_LIFETIME))
    }
}

impl FromStr for Effects {
    type Err = String;

    /// Parses a comma-separated list such as `glow,ripple`, or `none`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut fx = Effects::NONE;
        for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            match part {
                "glow" => fx.glow = true,
                "ripple" => fx.ripple = true,
                "lens" => fx.lens = true,
                "none" => {}
                _ => {
                    return Err(format!(
                        "unknown effect `{part}`; expected glow, ripple, lens or none"
                    ));
                }
            }
        }
        Ok(fx)
    }
}

impl fmt::Display for Effects {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = [
            (self.glow, "glow"),
            (self.ripple, "ripple"),
            (self.lens, "lens"),
        ]
        .into_iter()
        .filter_map(|(on, n)| on.then_some(n))
        .collect();
        if names.is_empty() {
            f.write_str("none")
        } else {
            f.write_str(&names.join(","))
        }
    }
}

/// The cursor, in fractional cell coordinates of the grid being drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pointer {
    pub col: f32,
    pub row: f32,
    /// 0 to 1: fades in when the cursor arrives and out when it leaves or
    /// stops moving.
    pub presence: f32,
}

/// A click that started a ripple.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ripple {
    pub col: f32,
    pub row: f32,
    /// Seconds since the click.
    pub age: f32,
}

/// Everything the effects need to know about input.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InputState {
    pub pointer: Option<Pointer>,
    pub ripples: Vec<Ripple>,
}

/// Characters from light to dense, used to make cells look brighter.
const RAMP: &[char] = &[' ', '.', ':', '-', '=', '+', '*', '#', '%', '@'];

/// Printable ASCII ordered by how much ink it has, used to estimate the
/// density of any ASCII character.
const DENSITY: &str = " .'`^\",:;Il!i><~+_-?][}{1)(|/tfjrxnuvczXYUJCLQ0OZmwqpdbkhao*#MW&8%B@$";

/// Draws `src` with `effects` into `dst` (resized to match).
///
/// - `aspect`: cell width / cell height, so circles are round on screen.
/// - `t`: seconds since the start; picks the dust pattern.
/// - `dust`: color of the dust glow draws in empty cells.
pub fn apply(
    effects: Effects,
    src: &Grid,
    dst: &mut Grid,
    input: &InputState,
    aspect: f32,
    t: f64,
    dust: Rgb,
) {
    let (cols, rows) = (src.cols(), src.rows());
    let blank = Cell::blank(dust, Rgb::BLACK);
    dst.resize(cols, rows, blank);
    if !effects.visible(input) {
        dst.cells_mut().copy_from_slice(src.cells());
        return;
    }

    // Sizes are relative to the grid height, in rows.
    let h = rows as f32;
    let radius = h * 0.14;
    let lens_radius = radius * 1.4;
    let speed = h * 0.55;
    let band = (h * 0.05).max(0.5);
    let seed = (t * 12.0).max(0.0) as u32;
    let pointer = input.pointer.filter(|p| p.presence > 0.0);

    for r in 0..rows {
        for c in 0..cols {
            let (x, y) = (c as f32 + 0.5, r as f32 + 0.5);
            // Sample offset (in row units) and brightness boost.
            let (mut ox, mut oy, mut boost) = (0.0f32, 0.0f32, 0.0f32);

            if let Some(p) = pointer {
                let dx = (x - p.col) * aspect;
                let dy = y - p.row;
                let d = (dx * dx + dy * dy).sqrt().max(1e-3);
                if effects.lens && d < lens_radius {
                    let k = 1.0 - d / lens_radius;
                    let pull = k * k * d * 0.6 * p.presence;
                    ox -= dx / d * pull;
                    oy -= dy / d * pull;
                }
                if effects.glow && d < radius {
                    let k = 1.0 - d / radius;
                    boost += k * k * p.presence;
                }
            }

            if effects.ripple {
                for rp in input.ripples.iter().filter(|r| r.age < RIPPLE_LIFETIME) {
                    let dx = (x - rp.col) * aspect;
                    let dy = y - rp.row;
                    let d = (dx * dx + dy * dy).sqrt().max(1e-3);
                    let off = d - rp.age.max(0.0) * speed;
                    if off.abs() < band * 2.5 {
                        let fade = 1.0 - rp.age / RIPPLE_LIFETIME;
                        let wave = (-(off / band).powi(2)).exp() * fade;
                        let push = wave * band * 1.2;
                        ox += dx / d * push;
                        oy += dy / d * push;
                        boost += wave * 0.9;
                    }
                }
            }

            let sc = (c as f32 + ox / aspect).round();
            let sr = (r as f32 + oy).round();
            let mut cell = if sc >= 0.0 && sr >= 0.0 {
                src.get(sc as usize, sr as usize).copied()
            } else {
                None
            }
            .unwrap_or_else(|| {
                // Pulled in from outside the grid: background only.
                let own = src.get(c, r).expect("inside the grid");
                Cell::blank(own.fg, own.bg)
            });

            if boost > 0.01 {
                cell = brighten(cell, boost.min(1.0), hash(c as u32, r as u32, seed), dust);
            }
            dst.set(c, r, cell);
        }
    }
}

fn brighten(cell: Cell, amount: f32, rnd: f32, dust: Rgb) -> Cell {
    if cell.is_blank() {
        if rnd < amount * 0.55 {
            return Cell {
                ch: ramp(amount * 0.45 * (0.5 + rnd)),
                fg: dust,
                ..cell
            };
        }
        return cell;
    }
    let fg = cell.fg.lerp(Rgb::WHITE, amount * 0.35);
    match DENSITY.chars().position(|d| d == cell.ch) {
        Some(i) => {
            let v = i as f32 / (DENSITY.chars().count() - 1) as f32;
            Cell {
                ch: ramp(v + amount * 0.35),
                fg,
                ..cell
            }
        }
        // Not plain ASCII (box drawing, blocks): keep the shape, brighten it.
        None => Cell { fg, ..cell },
    }
}

fn ramp(v: f32) -> char {
    let i = (v.clamp(0.0, 1.0) * (RAMP.len() - 1) as f32).round() as usize;
    RAMP[i]
}

/// A cheap, deterministic hash of a cell and a seed, in 0..1.
fn hash(x: u32, y: u32, seed: u32) -> f32 {
    let mut h = x
        .wrapping_mul(0x9E37_79B1)
        .wrapping_add(y.wrapping_mul(0x85EB_CA77))
        .wrapping_add(seed.wrapping_mul(0xC2B2_AE3D));
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    (h >> 8) as f32 / (1u32 << 24) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(cols: usize, rows: usize, ch: char) -> Grid {
        let mut g = Grid::new(cols, rows, Cell::blank(Rgb::WHITE, Rgb::BLACK));
        for r in 0..rows {
            for c in 0..cols {
                g.set(
                    c,
                    r,
                    Cell {
                        ch,
                        fg: Rgb::new(100, 100, 100),
                        bg: Rgb::BLACK,
                    },
                );
            }
        }
        g
    }

    fn at(col: f32, row: f32) -> InputState {
        InputState {
            pointer: Some(Pointer {
                col,
                row,
                presence: 1.0,
            }),
            ripples: vec![],
        }
    }

    #[test]
    fn parse_and_print_lists() {
        let fx: Effects = "glow, lens".parse().unwrap();
        assert_eq!(
            fx,
            Effects {
                glow: true,
                ripple: false,
                lens: true
            }
        );
        assert_eq!(fx.to_string(), "glow,lens");
        assert_eq!("none".parse::<Effects>().unwrap(), Effects::NONE);
        assert_eq!(Effects::NONE.to_string(), "none");
        assert!("sparkle".parse::<Effects>().is_err());
    }

    #[test]
    fn no_input_copies_the_source() {
        let src = grid(20, 10, 'x');
        let mut dst = Grid::new(1, 1, Cell::blank(Rgb::WHITE, Rgb::BLACK));
        apply(
            Effects::default(),
            &src,
            &mut dst,
            &InputState::default(),
            0.5,
            0.0,
            Rgb::WHITE,
        );
        assert_eq!(dst, src);
    }

    #[test]
    fn glow_brightens_only_near_the_cursor() {
        let src = grid(80, 40, '.');
        let mut dst = src.clone();
        let fx = Effects {
            glow: true,
            ..Effects::NONE
        };
        apply(fx, &src, &mut dst, &at(40.0, 20.0), 0.5, 0.0, Rgb::WHITE);
        let center = dst.get(40, 20).unwrap();
        assert_ne!(center.ch, '.');
        assert!(center.fg.r > 100);
        assert_eq!(dst.get(0, 0), src.get(0, 0));
    }

    #[test]
    fn ripple_ring_moves_outwards_and_ends() {
        let src = grid(80, 40, ':');
        let mut dst = src.clone();
        let fx = Effects {
            ripple: true,
            ..Effects::NONE
        };
        let click = |age| InputState {
            pointer: None,
            ripples: vec![Ripple {
                col: 40.0,
                row: 20.0,
                age,
            }],
        };
        apply(fx, &src, &mut dst, &click(0.3), 0.5, 0.0, Rgb::WHITE);
        // Ring radius at 0.3 s: 0.3 * 0.55 * 40 = 6.6 rows.
        assert_ne!(dst.get(40, 27), src.get(40, 27));
        assert_eq!(dst.get(40, 20), src.get(40, 20));
        apply(
            fx,
            &src,
            &mut dst,
            &click(RIPPLE_LIFETIME),
            0.5,
            0.0,
            Rgb::WHITE,
        );
        assert_eq!(dst, src);
    }

    #[test]
    fn lens_magnifies() {
        let mut src = grid(80, 40, ' ');
        src.put_str(40, 20, "#", Rgb::WHITE, Rgb::BLACK);
        let mut dst = src.clone();
        let fx = Effects {
            lens: true,
            ..Effects::NONE
        };
        apply(fx, &src, &mut dst, &at(40.5, 20.5), 0.5, 0.0, Rgb::WHITE);
        let hashes = dst.cells().iter().filter(|c| c.ch == '#').count();
        assert!(hashes > 1, "the center character should be enlarged");
    }

    #[test]
    fn deterministic() {
        let src = grid(60, 30, ' ');
        let (mut a, mut b) = (src.clone(), src.clone());
        let input = at(30.0, 15.0);
        apply(
            Effects::default(),
            &src,
            &mut a,
            &input,
            0.5,
            1.25,
            Rgb::WHITE,
        );
        apply(
            Effects::default(),
            &src,
            &mut b,
            &input,
            0.5,
            1.25,
            Rgb::WHITE,
        );
        assert_eq!(a, b);
        assert!(a.cells().iter().any(|c| !c.is_blank()), "dust expected");
    }
}
