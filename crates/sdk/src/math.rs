//! Small helpers most wallpapers need: a seeded random generator, hashing,
//! smooth noise and brightness ramps. All deterministic, so a frame at a
//! given time and seed is always the same.

/// The usual brightness ramp, dark to bright.
pub const RAMP: &str = " .,:;-=+*oaO#%@";

/// The character of `ramp` for `brightness` in 0..=1 (clamped).
pub fn ramp(ramp: &str, brightness: f32) -> char {
    let index = |n: usize| (brightness.clamp(0.0, 1.0) * (n - 1) as f32).round() as usize;
    if ramp.is_ascii() {
        // Most ramps: index the bytes, no UTF-8 decoding.
        let bytes = ramp.as_bytes();
        return match bytes.len() {
            0 => ' ',
            n => char::from(bytes[index(n)]),
        };
    }
    let n = ramp.chars().count();
    if n == 0 {
        return ' ';
    }
    ramp.chars().nth(index(n)).unwrap_or(' ')
}

/// A small, fast random number generator (SplitMix64). Not for secrets.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number in `0.0..1.0`.
    pub fn f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// A number in `lo..hi`.
    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.f32()
    }

    /// A whole number in `0..n` (0 when `n` is 0).
    pub fn below(&mut self, n: u32) -> u32 {
        if n == 0 {
            0
        } else {
            (((self.next_u64() >> 32) * u64::from(n)) >> 32) as u32
        }
    }
}

/// A hash of three integers to `0.0..1.0`.
pub fn hash(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1)
        ^ (y as u32).wrapping_mul(0x85EB_CA77)
        ^ seed.wrapping_mul(0xC2B2_AE3D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    (h >> 8) as f32 / (1u32 << 24) as f32
}

/// `0` below `e0`, `1` above `e1`, smooth in between.
pub fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Smooth value noise in `0.0..1.0`, repeating every `period` units in `x`
/// (no repeat when `period` is 0).
pub fn noise(x: f32, y: f32, seed: u32, period: i32) -> f32 {
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let (ix, iy) = (x0 as i32, y0 as i32);
    let wrap = |v: i32| if period > 0 { v.rem_euclid(period) } else { v };
    let h = |dx: i32, dy: i32| hash(wrap(ix + dx), iy + dy, seed);
    let (sx, sy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let top = lerp(h(0, 0), h(1, 0), sx);
    let bottom = lerp(h(0, 1), h(1, 1), sx);
    lerp(top, bottom, sy)
}

/// Fractal noise: `octaves` layers of [`noise`], each twice as fine and half
/// as strong. In `0.0..1.0`.
pub fn fbm(x: f32, y: f32, seed: u32, octaves: u32) -> f32 {
    let (mut sum, mut amp, mut freq, mut total) = (0.0, 0.5, 1.0, 0.0);
    for i in 0..octaves {
        sum += amp * noise(x * freq, y * freq, seed.wrapping_add(i * 101), 0);
        total += amp;
        amp *= 0.5;
        freq *= 2.0;
    }
    if total > 0.0 { sum / total } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rng_is_deterministic_and_in_range() {
        let (mut a, mut b) = (Rng::new(7), Rng::new(7));
        for _ in 0..1000 {
            let x = a.f32();
            assert_eq!(x, b.f32());
            assert!((0.0..1.0).contains(&x));
            assert!(a.below(10) < 10);
            b.below(10);
        }
        assert_eq!(Rng::new(1).below(0), 0);
    }

    #[test]
    fn noise_is_smooth_and_bounded() {
        for i in 0..200 {
            let x = i as f32 * 0.37;
            let n = noise(x, x * 0.5, 3, 0);
            assert!((0.0..=1.0).contains(&n));
            let near = noise(x + 0.001, x * 0.5, 3, 0);
            assert!((n - near).abs() < 0.01);
            assert!((0.0..=1.0).contains(&fbm(x, 1.0, 3, 4)));
        }
        assert!((noise(0.3, 0.7, 1, 4) - noise(4.3, 0.7, 1, 4)).abs() < 1e-6);
    }

    #[test]
    fn ramp_ends() {
        assert_eq!(ramp(RAMP, 0.0), ' ');
        assert_eq!(ramp(RAMP, 2.0), '@');
        assert_eq!(ramp("", 0.5), ' ');
        assert_eq!(ramp("░▒▓█", 1.0), '█');
        assert_eq!(ramp("░▒▓█", 0.4), '▒');
    }
}
