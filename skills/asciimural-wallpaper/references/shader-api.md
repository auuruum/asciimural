# Shader wallpapers: API 1

A shader wallpaper is one `.asc` file with `kind = "shader"` and WGSL source
after `@wgsl` ([format](asc-format.md#7-body-of-a-shader-wallpaper)). You
write one function:

```wgsl
fn cell(c: Cell) -> Out
```

asciimural calls it for every cell of the grid, every frame, all cells at
once. It answers one question: what does this one cell show now? There is no
loop over the screen, no window and no GPU setup in your code. The same file
runs on the GPU or, through a software adapter, on the CPU.

## A complete example

```text
asciimural 1
kind = "shader"
name = "Plasma"
accent = "#ff8a3d"
fps = 30
input = ["mouse"]
abi = 1

[params]
speed = { type = "number", default = 1.0, min = 0.2, max = 3.0, label = "Speed" }
hot = { type = "color", default = "#ff8a3d", label = "Hot color" }
---
@wgsl
fn cell(c: Cell) -> Out {
    let t = c.time * params.speed;
    let p = c.pos * vec2f(c.aspect, 1.0) * 0.12;

    // Three waves, then 0..1.
    var v = sin(p.x + t) + sin(p.y + t * 1.3) + sin(p.x + p.y + t * 0.7);
    v = v / 6.0 + 0.5;

    // Brighter around the mouse.
    let d = distance((c.pos - mouse.pos) * vec2f(c.aspect, 1.0), vec2f(0.0));
    v += 0.4 * mouse.presence * exp(-d * 0.15);

    let fg = mix(rgb(0x2a1050), params.hot, v);
    return draw(ramp(v), fg, rgb(0x05060a));
}
```

## What `cell` gets

```wgsl
struct Cell {
    col: u32,       // this cell; (0, 0) is the top-left
    row: u32,
    pos: vec2f,     // its center in cells: (col + 0.5, row + 0.5)
    size: vec2f,    // the grid: (columns, rows)
    aspect: f32,    // cell width / cell height; multiply x by it for round shapes
    time: f32,      // seconds since the wallpaper started on this screen
    dt: f32,        // seconds since the previous frame, at most 0.1
    frame: u32,     // frames drawn since start (memory: since it was cleared)
    seed: u32,      // differs per screen; use it for random patterns
}
```

`time` is an `f32`: after a day of running its steps are about 8 ms, which
is invisible. Use `time` for motion, not for counting.

The grid covers the whole screen at the user's character size, so its size
changes with the screen and the setting. Lay things out relative to `size`.

## What `cell` returns

```wgsl
struct Out { ch: u32, fg: vec3f, bg: vec3f, state: vec4f }

fn draw(ch: u32, fg: vec3f, bg: vec3f) -> Out          // state = 0
fn draw_state(ch: u32, fg: vec3f, bg: vec3f, state: vec4f) -> Out
```

- `ch` is a Unicode scalar. Allowed: printable ASCII (`32u`–`126u`) and the
  characters in the header's `ramps`. Anything else draws as `?`.
  `32u` (space) draws only the background. In WGSL write a character by its
  code: `43u` is `+`, `0x2Eu` is `.`.
- Colors are `vec3f` with channels from 0 to 1, the same values as
  `#rrggbb / 255` (no gamma conversion). Values are clamped.
- `state` is kept only with `memory = true` (see below).

## Globals

```wgsl
struct Click { pos: vec2f, age: f32, button: u32 }
struct Mouse {
    pos: vec2f,        // the cursor, in cells
    presence: f32,     // 0..1: fades in when the cursor arrives,
                       // out when it leaves or stops moving
    clicks: array<Click, 4>,
}
var<private> mouse: Mouse;
var<private> params: Params;   // generated from [params]
```

- `mouse` needs `input = ["mouse"]`. Without it, or when the user's mouse
  mode is `off`, `presence` is 0 and every click is unused.
- `clicks` are the last four button presses, newest first. `age` is seconds
  since the press; an unused slot has `age` = 1e9. `button`: 0 left,
  1 right, 2 middle.
- Keyboard input is not available to shaders in API 1. Use a script.

## Params: settings the user can change

Each entry under `[params]` in the header becomes a field of `params` and a
control in the app. The user's values are stored in `config.toml`; the
header holds the defaults.

| `type` | Keys | WGSL field | App control |
|---|---|---|---|
| `"number"` | `default`, `min`, `max`, optional `step` | `f32` | slider |
| `"color"` | `default` (`"#rrggbb"`) | `vec3f` (0..1) | color picker |
| `"toggle"` | `default` (`true`/`false`) | `bool` | switch |
| `"choice"` | `default`, `options` (list of strings) | `u32`, index into `options` | segments for up to four short options, otherwise dropdown |

Every entry needs a `label` (1–32 characters) shown in the app. Names are
lowercase identifiers (`[a-z][a-z0-9_]*`, at most 32 characters), at most
32 params. A value from the config that is out of range or of the wrong
type is replaced by the default with a log warning.

```toml
[params]
density = { type = "number", default = 0.3, min = 0.0, max = 1.0, step = 0.05, label = "Density" }
tint = { type = "color", default = "#7fd4ff", label = "Color" }
lightning = { type = "toggle", default = false, label = "Lightning" }
mood = { type = "choice", default = "calm", options = ["calm", "storm"], label = "Mood" }
```

```wgsl
if params.lightning && params.mood == 1u { ... }   // "storm" is index 1
```

## Memory

With `memory = true` in the header, every cell also stores the `state` it
returns. On the next frame any cell can read it:

```wgsl
fn prev(col: i32, row: i32) -> vec4f   // vec4f(0.0) outside the grid
```

The first frame, every resize and every reload start with all states at 0.
Frames are drawn in order; `dt` says how much time passed. A paused or
covered screen keeps its state and continues where it stopped.

Example: a trail that follows the mouse and fades.

```wgsl
fn cell(c: Cell) -> Out {
    let me = prev(i32(c.col), i32(c.row));
    let d = distance((c.pos - mouse.pos) * vec2f(c.aspect, 1.0), vec2f(0.0));
    let heat = max(me.x * exp(-c.dt * 1.5), mouse.presence * (1.0 - smoothstep(0.0, 3.0, d)));
    return draw_state(ramp(heat), mix(rgb(0x101828), rgb(0x8fd3ff), heat),
                      rgb(0x05060a), vec4f(heat, 0.0, 0.0, 0.0));
}
```

Each `prev` call is a memory read; reading the 8 neighbours is fine, reading
a whole row per cell is not.

## Helpers

The same names and results as `asciimural_sdk::math`, so code moves between
scripts and shaders. WGSL's own `mix`, `smoothstep`, `clamp`, `sin`, `exp`,
`fract`, `distance` and friends are available too. Helpers you don't call
cost nothing.

| Helper | Result |
|---|---|
| `ramp(v: f32) -> u32` | character of `" .,:;-=+*oaO#%@"` for brightness `v` in 0..1 |
| `ramp_NAME(v: f32) -> u32` | the same for the header's `ramps.NAME` |
| `rgb(hex: u32) -> vec3f` | `rgb(0x2a70d4)`, like `"#2a70d4"` |
| `hash(x: i32, y: i32, seed: u32) -> f32` | random-looking 0..1, always the same for the same inputs |
| `noise(x: f32, y: f32, seed: u32, period: i32) -> f32` | smooth noise 0..1, repeating every `period` in x (0: never) |
| `fbm(x: f32, y: f32, seed: u32, octaves: u32) -> f32` | layered noise 0..1; each octave costs one more `noise` |
| `PI`, `TAU` | constants |

Ramps in the header:

```toml
ramps = { rain = " .:|", blocks = " ░▒▓█" }
```

At most 16 ramps of 1–64 characters each. Names follow the params rules.
Characters must be allowed in cells ([format section 3](asc-format.md#3-cells-and-colors)).

## Rules the loader enforces

- The module must have `fn cell(c: Cell) -> Out` and may add any functions,
  `const`s, structs and aliases.
- No `@group`/`@binding` resources, no module-scope `var`, no entry points
  (`@compute`, `@vertex`, `@fragment`), no `override`, no names starting
  with `am_` or `AM_`.
- At most 256 KiB of source. The whole module must pass naga validation.

## Cost and limits

`asciimural check` measures a frame at 1920×1080, 12 px (about 30,000 cells)
and the wallpaper's fps. Budget: **2 ms of GPU time** per frame, and
**5% of one core** on the software adapter. Over budget, `check` fails and
`set` refuses the file unless `--force` is given. A running screen that
stays over budget for 3 seconds of drawing halves the fps it really runs at
(after the `fps` caps, down to 10), then shows an error wallpaper if still
over at the minimum. Pausing or a resize starts the count over. The live
guard scales its allowance up for grids larger than 30,000 cells. A GPU
without timestamps is timed by waiting for one frame a second, from submit
to done (including the glyph pass); offline checks then use elapsed time
including readback. `set` sends the daemon the revision it measured, so a
save in between makes it fail rather than show an unchecked file; later
saves of a wallpaper on screen are covered by the live guard only. Validation and the budget are not an execution sandbox: an
unbounded loop can stall the driver before the first measurement. Only
run shaders you trust.

What usually costs the most: `fbm` octaves (each one is a `noise`, which is
four `hash`es), loops that run per cell, and many `prev` reads. Typical
fixes: fewer octaves, lower frequencies, computing a value once per cell
instead of per loop step.

## CPU and GPU

The user picks with `renderer` (globally or per screen):

- `auto`: hardware GPU, otherwise the software adapter;
- `gpu`: hardware GPU only;
- `cpu`: software adapter (lavapipe on Linux, WARP on Windows). macOS has
  no software adapter, so shaders need the GPU there.

Which GPU is the separate [`gpu`](config.md#gpu) setting.

Results on different GPUs and the software adapter can differ by rounding.
Don't rely on exact float equality (`==` on computed floats, or
`hash` of a computed float); compare with tolerances and hash integers.
