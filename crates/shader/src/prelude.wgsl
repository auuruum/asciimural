// asciimural shader API 1 (docs/shader-api.md). Prepended to every shader.

struct Cell {
    col: u32,
    row: u32,
    pos: vec2f,
    size: vec2f,
    aspect: f32,
    time: f32,
    dt: f32,
    frame: u32,
    seed: u32,
}

struct Out {
    ch: u32,
    fg: vec3f,
    bg: vec3f,
    state: vec4f,
}

struct Click {
    pos: vec2f,
    age: f32,
    button: u32,
}

struct Mouse {
    pos: vec2f,
    presence: f32,
    clicks: array<Click, 4>,
}

const PI: f32 = 3.14159265358979;
const TAU: f32 = 6.28318530717959;

var<private> mouse: Mouse;

fn draw(ch: u32, fg: vec3f, bg: vec3f) -> Out {
    return Out(ch, fg, bg, vec4f(0.0));
}

fn draw_state(ch: u32, fg: vec3f, bg: vec3f, state: vec4f) -> Out {
    return Out(ch, fg, bg, state);
}

fn rgb(hex: u32) -> vec3f {
    return vec3f(f32((hex >> 16u) & 255u), f32((hex >> 8u) & 255u), f32(hex & 255u)) / 255.0;
}

// asciimural_sdk::math::hash
fn hash(x: i32, y: i32, seed: u32) -> f32 {
    var h = (bitcast<u32>(x) * 0x9E3779B1u) ^ (bitcast<u32>(y) * 0x85EBCA77u) ^ (seed * 0xC2B2AE3Du);
    h ^= h >> 15u;
    h *= 0x2C1B3C6Du;
    h ^= h >> 12u;
    h *= 0x297A2D39u;
    h ^= h >> 15u;
    return f32(h >> 8u) / 16777216.0;
}

fn am_wrap(v: i32, period: i32) -> i32 {
    if period > 0 {
        let r = v % period;
        return select(r, r + period, r < 0);
    }
    return v;
}

// asciimural_sdk::math::noise
fn noise(x: f32, y: f32, seed: u32, period: i32) -> f32 {
    let x0 = floor(x);
    let y0 = floor(y);
    let fx = x - x0;
    let fy = y - y0;
    let ix = i32(x0);
    let iy = i32(y0);
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let a = hash(am_wrap(ix, period), iy, seed);
    let b = hash(am_wrap(ix + 1, period), iy, seed);
    let c = hash(am_wrap(ix, period), iy + 1, seed);
    let d = hash(am_wrap(ix + 1, period), iy + 1, seed);
    let top = a + (b - a) * sx;
    let bottom = c + (d - c) * sx;
    return top + (bottom - top) * sy;
}

// asciimural_sdk::math::fbm
fn fbm(x: f32, y: f32, seed: u32, octaves: u32) -> f32 {
    var sum = 0.0;
    var amp = 0.5;
    var freq = 1.0;
    var total = 0.0;
    for (var i = 0u; i < octaves; i += 1u) {
        sum += amp * noise(x * freq, y * freq, seed + i * 101u, 0);
        total += amp;
        amp *= 0.5;
        freq *= 2.0;
    }
    if total > 0.0 {
        return sum / total;
    }
    return 0.0;
}

// The index of `v` (0..1, clamped) on a ramp of `n` characters, rounding
// halves up like asciimural_sdk::math::ramp.
fn am_ramp_index(v: f32, n: u32) -> u32 {
    let i = floor(clamp(v, 0.0, 1.0) * f32(n - 1u) + 0.5);
    return min(u32(max(i, 0.0)), n - 1u);
}

const AM_RAMP = array<u32, 15>(32u, 46u, 44u, 58u, 59u, 45u, 61u, 43u, 42u, 111u, 97u, 79u, 35u, 37u, 64u);

// asciimural_sdk::math::ramp with asciimural_sdk::math::RAMP
fn ramp(v: f32) -> u32 {
    return AM_RAMP[am_ramp_index(v, 15u)];
}
