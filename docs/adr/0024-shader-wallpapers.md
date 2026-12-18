# 24. Shader wallpapers: one WGSL file, computed on the GPU or the CPU

- Status: accepted; amended by [0037](0037-notification-escalation.md)
- Date: 2026-12-12
- Amends: [0021](0021-auto-renderer-by-cost.md) for shader wallpapers

## Context

Script wallpapers ([ADR 0008](0008-wasm-scripts.md)) compute every cell on
the CPU in Wasm. Drawing them with the GPU renderer saves little: the
computation stays on the CPU. The GPU Planet experiment
(`experiment/gpu-planet`, `docs/experiments/gpu-planet.md` on that branch)
ported Planet by hand to a WGSL compute pass that writes the grid
renderer's glyph instances. With three 1080p screens at 30 fps, process CPU
went from 6.0% (Wasm + GPU drawing) and 7.2% (Wasm + CPU drawing) to 1.0%,
and from 18.5–23.7% to 1.0% at 6 px. Pictures matched within 1/255 per
channel.

Wasm cannot be translated to the GPU automatically. Most built-in scenes
(Fire, Planet, plasma, rain, stars) don't need general code anyway: each
cell is a formula of its position, the time and the mouse. Writing a
separate shader per wallpaper by hand doesn't scale, and most wallpapers
will be written by coding agents (see [ADR 0025](0025-ai-first-authoring.md)).

## Decision

### A fourth wallpaper kind

- `kind = "shader"`: the body is WGSL source after an `@wgsl` marker
  ([format](../asc-format.md#7-body-of-a-shader-wallpaper),
  [API](../shader-api.md)). The author writes one function,
  `fn cell(c: Cell) -> Out`, which returns the character, foreground and
  background of one cell. asciimural calls it for every cell of every frame.
- asciimural prepends a fixed prelude: the input types, the `mouse` and
  `params` globals, and helpers with the same names and results as
  `asciimural_sdk::math` (`hash`, `noise`, `fbm`, `ramp`, `rgb`). Functions
  the author doesn't call are removed by the shader compiler and cost
  nothing.
- Characters come from the header's `ramps` (generated `ramp_<name>`
  functions) or from printable ASCII code points. Any other character draws
  as `?`. This keeps the GPU glyph table known before the first frame.
- **Memory** (`memory = true`): every cell also returns four numbers
  (`state`) and can read its own and any other cell's numbers from the
  previous frame with `prev(col, row)`. This is enough for trails, waves,
  cellular automata and fluids. Without `memory` no extra buffer exists.
  State is cleared on resize and on reload.
- **Params** (`[params]`): numbers, colors, toggles and choices with
  defaults and limits. The app shows them as controls; they reach the
  shader as fields of `params`. User values are saved in `config.toml`
  under `[params."<wallpaper setting>"]`.
- Mouse input (`input = ["mouse"]`): `mouse.pos`, `mouse.presence` (0–1,
  fades like the built-in effects' pointer) and the last 4 clicks (position,
  age, button). Keyboard input is not available to shaders in version 1.

### Where the shader runs

The same WGSL runs in two places:

- **GPU**: a compute pass writes the cells into a GPU buffer; the grid
  renderer draws them from there. No per-frame CPU work besides one small
  uniform write per screen and the Wayland frame loop.
- **CPU**: wgpu's software adapter (lavapipe on Linux, WARP on Windows)
  runs the same compute pass on CPU threads. The cells are read back and
  drawn by the CPU renderer. macOS has no software adapter: shaders there
  are GPU only. When no software adapter is installed, the screen shows an
  error wallpaper that names the package to install (Linux:
  `vulkan-swrast` on Arch, `mesa-vulkan-drivers` on Debian or Fedora) or suggests
  the GPU.

Renderer choice for shader wallpapers:

| `renderer` | Shader wallpaper |
|---|---|
| `auto` | Hardware GPU. If there is none or it fails, the software adapter. |
| `gpu` | Hardware GPU only; failing is an error, as today. |
| `cpu` | Software adapter only. |

`renderer` can also be set per screen (`[screens."NAME"]`), so a user can
pick CPU or GPU for the wallpaper on that screen. Other kinds keep
[ADR 0021](0021-auto-renderer-by-cost.md).

### Mouse effects

Glow, ripple and lens read neighbouring cells, so they run after `cell()`:
on the CPU path the existing `core::effects::apply` runs on the read-back
grid; on the GPU path a second compute pass, a WGSL port of the same
formulas, reads the cell buffer and writes the instances. A parity test
compares both.

### Telling the user what it costs

- The daemon measures each screen's CPU cost. Over **5% of one core**
  averaged over 10 seconds, or running on the software adapter because the
  GPU failed, is a **heavy** screen.
- `asciimural status` and the IPC status show it, with the reason
  ("software adapter: no GPU", "software adapter: chosen", "slow shader").
- The app shows a warning on the screen's card.
- The daemon sends one desktop notification per wallpaper and session.

### Safety

WGSL can't touch files, memory outside its buffers or the network, but it
can loop for a long time and stall the GPU, and with it the desktop.

- The loader parses and validates the whole module with naga before any GPU
  sees it. The author's code may not declare bindings, global variables,
  entry points or names starting with `am_`. Source is limited to 256 KiB.
- `asciimural check` reports a failing verdict for a shader over budget (more than 2 ms
  of GPU time, or 5% of one core on the software adapter, at 1920×1080,
  12 px and the wallpaper's fps). `set` refuses it unless `--force` is given.
- The live guard scales the reference allowance proportionally above
  30,000 cells so that higher resolution alone need not disqualify a shader.
  While running, a screen that stays over budget for 3 seconds halves its
  fps, down to 10. If it is still over budget, it shows an error wallpaper,
  like a script that runs out of time.
- A shader that hangs the GPU for seconds is only stopped by the driver's
  timeout, which may reset the GPU. The checks above exist so that this
  never reaches a user's desktop.

## Consequences

- Fire and Planet become shader wallpapers only if their shader versions
  look the same (picture test) and cost less (`docs/performance.md`). The
  Rust Fire stays as the example for script authors.
- `asciimural render` and the picture tests run shaders on the software
  adapter; CI installs lavapipe. Golden PNGs come from the software adapter.
  GPUs may differ from it by rounding; don't promise bit-identical output.
- App previews ([ADR 0023](0023-previews-use-daemon-scenes.md)) run the
  shader on the app's own wgpu device or the software adapter.
- The prototype's memory hint test showed `MemoryHints::MemoryUsage` cuts
  the GPU renderer's video memory from 255 to 75 MiB; that change is
  separate and applies to every kind.
- Scripts remain for anything that needs more than a per-cell formula plus
  memory: game logic, keyboard input, text, data structures.
