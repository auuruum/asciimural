@group(0) @binding(0) var<uniform> extent: vec4<f32>;
@group(0) @binding(1) var atlas: texture_2d<f32>;

struct Cell {
    // Per slot, fixed while the layout is.
    @location(0) rect: vec4<i32>,
    @location(1) baseline: vec2<i32>,
    // Per frame: the glyph relative to the left edge and baseline.
    @location(2) offset: vec2<i32>,
    @location(3) size: vec2<u32>,
    @location(4) texel: vec2<u32>,
    @location(5) fg: vec4<f32>,
    @location(6) bg: vec4<f32>,
}

struct Quad {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) rect: vec4<i32>,
    @location(1) @interpolate(flat) glyph: vec4<i32>,
    @location(2) @interpolate(flat) texel: vec2<u32>,
    @location(3) @interpolate(flat) fg: vec3<f32>,
    @location(4) @interpolate(flat) bg: vec4<f32>,
}

@vertex
fn vs(cell: Cell, @builtin(vertex_index) corner: u32) -> Quad {
    let origin = vec2(cell.rect.x, cell.baseline.x) + cell.offset;
    let glyph = vec4(origin, origin + vec2<i32>(cell.size));
    let ink = all(cell.size != vec2(0u));
    // An empty cell draws nothing: collapse it so no fragment runs.
    if !ink && cell.bg.a == 0.0 {
        return Quad(vec4(0.0, 0.0, 0.0, 1.0), cell.rect, glyph, cell.texel, cell.fg.rgb, cell.bg);
    }
    let lo = select(cell.rect.xy, min(cell.rect.xy, glyph.xy), ink);
    let hi = select(cell.rect.zw, max(cell.rect.zw, glyph.zw), ink);
    let pixel = select(lo, hi, vec2(corner & 1u, corner >> 1u) != vec2(0u));
    let clip = vec2<f32>(pixel) / extent.xy * vec2(2.0, -2.0) + vec2(-1.0, 1.0);
    return Quad(vec4(clip, 0.0, 1.0), cell.rect, glyph, cell.texel, cell.fg.rgb, cell.bg);
}

fn inside(pixel: vec2<i32>, rect: vec4<i32>) -> bool {
    return all(pixel >= rect.xy) && all(pixel < rect.zw);
}

@fragment
fn fs(quad: Quad) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(quad.position.xy);
    var coverage = 0.0;
    if inside(pixel, quad.glyph) {
        let texel = vec2<i32>(quad.texel) + pixel - quad.glyph.xy;
        coverage = textureLoad(atlas, texel, 0).r;
    }

    // Match the CPU's drawing order: the cell replaces its own background
    // (if nondefault), then the glyph blends, including any overhang.
    if quad.bg.a > 0.0 && inside(pixel, quad.rect) {
        return vec4(mix(quad.bg.rgb, quad.fg, coverage), 1.0);
    }
    if coverage == 0.0 {
        discard;
    }
    return vec4(quad.fg * coverage, coverage);
}
