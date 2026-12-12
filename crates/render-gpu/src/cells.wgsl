// Finishes a shader wallpaper's cells on the GPU: the screen's color
// settings, then the mouse effects (a port of asciimural_core::effects),
// then the glyph lookup. Writes the grid renderer's instances.
//
// DENSITY_INDEX is prepended by the renderer (see cells.rs).

struct Fx {
    cols: u32,
    rows: u32,
    // 1 glow, 2 ripple, 4 lens, 8 fixed foreground, 16 replace background.
    flags: u32,
    seed: u32,
    aspect: f32,
    radius: f32,
    lens_radius: f32,
    band: f32,
    // col, row, presence (0 = no pointer), unused
    pointer: vec4f,
    dust: u32,
    fixed_fg: u32,
    bg_from: u32,
    bg_to: u32,
    background: u32,
    rings: u32,
    extra: u32,
    _pad: u32,
    // col, row, radius now, fade
    ring: array<vec4f, 32>,
}

struct Src {
    ch: u32,
    fg: u32,
    bg: u32,
}

struct Glyph {
    offset: u32,
    size: u32,
    texel: u32,
}

struct Quad {
    glyph: Glyph,
    fg: u32,
    bg: u32,
}

@group(0) @binding(0) var<uniform> fx: Fx;
@group(0) @binding(1) var<storage, read> cells: array<Src>;
// 128 ASCII glyphs, then `fx.extra` pairs of (code point, glyph) sorted
// by code point, as 4 words each: code, offset, size, texel.
@group(0) @binding(2) var<storage, read> glyphs: array<vec4u>;
@group(0) @binding(3) var<storage, read_write> quads: array<Quad>;

const RAMP = array<u32, 10>(32u, 46u, 58u, 45u, 61u, 43u, 42u, 35u, 37u, 64u);

fn src(c: u32, r: u32) -> Src {
    var s = cells[r * fx.cols + c];
    if (fx.flags & 8u) != 0u {
        s.fg = fx.fixed_fg;
    }
    if (fx.flags & 16u) != 0u && s.bg == fx.bg_from {
        s.bg = fx.bg_to;
    }
    return s;
}

// Rust's f32::round: halves away from zero.
fn round_away(x: f32) -> f32 {
    return select(ceil(x - 0.5), floor(x + 0.5), x >= 0.0);
}

fn fx_hash(x: u32, y: u32, seed: u32) -> f32 {
    var h = x * 0x9E3779B1u + y * 0x85EBCA77u + seed * 0xC2B2AE3Du;
    h ^= h >> 15u;
    h *= 0x2C1B3C6Du;
    h ^= h >> 12u;
    h *= 0x297A2D39u;
    h ^= h >> 15u;
    return f32(h >> 8u) / 16777216.0;
}

fn ramp(v: f32) -> u32 {
    let i = u32(round_away(clamp(v, 0.0, 1.0) * 9.0));
    return RAMP[min(i, 9u)];
}

// Rgb::lerp towards white: each channel rounds.
fn brighter(c: u32, t: f32) -> u32 {
    let k = clamp(t, 0.0, 1.0);
    var out = 0u;
    for (var i = 0u; i < 3u; i += 1u) {
        let a = f32((c >> (8u * i)) & 255u);
        let v = u32(round_away(a + (255.0 - a) * k));
        out |= min(v, 255u) << (8u * i);
    }
    return out;
}

fn brighten(cell: Src, amount: f32, rnd: f32) -> Src {
    var s = cell;
    if s.ch == 32u {
        if rnd < amount * 0.55 {
            s.ch = ramp(amount * 0.45 * (0.5 + rnd));
            s.fg = fx.dust;
        }
        return s;
    }
    s.fg = brighter(s.fg, amount * 0.35);
    if s.ch < 128u {
        let d = DENSITY_INDEX[s.ch];
        if d != 255u {
            s.ch = ramp(f32(d) / DENSITY_LAST + amount * 0.35);
        }
    }
    return s;
}

fn effected(c: u32, r: u32) -> Src {
    let aspect = fx.aspect;
    let x = f32(c) + 0.5;
    let y = f32(r) + 0.5;
    var ox = 0.0;
    var oy = 0.0;
    var boost = 0.0;
    let p = fx.pointer;
    if p.z > 0.0 {
        let dx = (x - p.x) * aspect;
        let dy = y - p.y;
        let d = max(sqrt(dx * dx + dy * dy), 1e-3);
        if (fx.flags & 4u) != 0u && d < fx.lens_radius {
            let k = 1.0 - d / fx.lens_radius;
            let pull = k * k * d * 0.6 * p.z;
            ox -= dx / d * pull;
            oy -= dy / d * pull;
        }
        if (fx.flags & 1u) != 0u && d < fx.radius {
            let k = 1.0 - d / fx.radius;
            boost += k * k * p.z;
        }
    }
    if (fx.flags & 2u) != 0u {
        let band = fx.band;
        for (var i = 0u; i < fx.rings; i += 1u) {
            let g = fx.ring[i];
            let dx = (x - g.x) * aspect;
            let dy = y - g.y;
            let d = max(sqrt(dx * dx + dy * dy), 1e-3);
            let off = d - g.z;
            if abs(off) < band * 2.5 {
                let q = off / band;
                let wave = exp(-(q * q)) * g.w;
                let push = wave * band * 1.2;
                ox += dx / d * push;
                oy += dy / d * push;
                boost += wave * 0.9;
            }
        }
    }
    let sc = round_away(f32(c) + ox / aspect);
    let sr = round_away(f32(r) + oy);
    var cell: Src;
    if sc >= 0.0 && sr >= 0.0 && sc < f32(fx.cols) && sr < f32(fx.rows) {
        cell = src(u32(sc), u32(sr));
    } else {
        cell = src(c, r);
        cell.ch = 32u;
    }
    if boost > 0.01 {
        cell = brighten(cell, min(boost, 1.0), fx_hash(c, r, fx.seed));
    }
    return cell;
}

fn glyph_of(ch: u32) -> Glyph {
    if ch < 128u {
        let g = glyphs[ch];
        return Glyph(g.y, g.z, g.w);
    }
    var lo = 0u;
    var hi = fx.extra;
    while lo < hi {
        let mid = (lo + hi) / 2u;
        let g = glyphs[128u + mid];
        if g.x == ch {
            return Glyph(g.y, g.z, g.w);
        }
        if g.x < ch {
            lo = mid + 1u;
        } else {
            hi = mid;
        }
    }
    let q = glyphs[63u];
    return Glyph(q.y, q.z, q.w);
}

@compute @workgroup_size(8, 8)
fn finish(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= fx.cols || id.y >= fx.rows {
        return;
    }
    var cell: Src;
    if (fx.flags & 7u) != 0u {
        cell = effected(id.x, id.y);
    } else {
        cell = src(id.x, id.y);
    }
    let i = id.y * fx.cols + id.x;
    let fill = cell.bg != fx.background;
    if !fill && cell.ch == 32u {
        quads[i] = Quad(Glyph(0u, 0u, 0u), 0u, 0u);
        return;
    }
    var glyph = Glyph(0u, 0u, 0u);
    if cell.ch != 32u {
        glyph = glyph_of(cell.ch);
    }
    quads[i] = Quad(glyph, cell.fg | 0xff000000u, cell.bg | select(0u, 0xff000000u, fill));
}
