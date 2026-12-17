# Performance

asciimural runs all day, so the daemon has to stay light on old laptops too.
This page records what was measured, what changed, and how to measure
again. Update it when a change moves these numbers.

## How to measure

```sh
# Micro benchmarks of every stage (filter by substring).
cargo run --release -p asciimural-bench [filter...]

# The real daemon on the current Wayland session: CPU, memory, fps per
# case. Mouse off, nothing else should be busy. Compare with an older build:
# ASCIIMURAL_BIN=… ASCIIMURAL_EXAMPLES=…/examples crates/bench/live.sh 20
crates/bench/live.sh [seconds-per-case] [name-regex]
```

CPU is the share of one core for the whole process, PSS is its
proportional memory (shared pages split between the processes using them).

## Live shaders vs scripts (2026-12-12)

Hyprland, three 1080p outputs, RTX 4060 (Vulkan). Same release binary,
GPU presentation for both paths, 30 fps target, 12 px, mouse and effects
off. Short smoke measurements: 5 s warmup, then 4 s of process CPU from
`/proc`, one run each. These are not cross-machine thresholds.

```sh
bash crates/bench/live.sh 4 '(script|shader).*30fps.*\(gpu\)'
```

| Scene | Wasm CPU | Shader CPU | Wasm PSS | Shader PSS |
|---|---:|---:|---:|---:|
| Fire | 2.7% | 1.5% | 83 MiB | 103 MiB |
| Planet | 8.2% | 1.2% | 106 MiB | 104 MiB |

The shaders reduce CPU time, not necessarily resident memory. Both are
built in as `fire-shader` and `planet`. The original `fire` is a different
12 fps frame animation and stays the default. The script examples remain
available, including keyboard control in Planet. Both shader ports are
tested against the scripts' four golden PNGs: at most one level per
channel (GPU rounding). On this machine lavapipe matched exactly.

Run `asciimural resources` for current measurements, `--watch` to refresh
once per second, or `--json` for the [machine format](ipc.md#resources).
Screen CPU is process time during drawing, including software workers;
the daemon total also includes work outside frames. Windows process CPU is
kernel plus user time across all threads; RAM is working set. It uses only
`OpenProcess` (limited query access), `GetProcessTimes` and
`GetProcessMemoryInfo`; no process enumeration, command lines or WMI. Missing or
initial CPU samples are unavailable rather than zero. Offline cost checks
use process CPU time rather than elapsed wall time and report failures.
Per-screen video
memory estimates (marked `~`) include up to three presentation images,
buffers and shader memory. They are part of the measured totals; don't sum
them. See [what the GPU memory numbers mean](#what-the-gpu-memory-numbers-mean).
Heavy means more than 5% of a core for ten seconds, automatic software
fallback, or a guard slowdown. See [shader limits](shader-api.md#cost-and-limits).

## What the GPU memory numbers mean

Each process measures itself ([ADR 0033](adr/0033-gpu-memory.md)). The
numbers are for the whole process on one adapter, including the driver's own
allocations, so they are higher than the estimates and can't be split by
screen.

| OS | counter | local / non-local | budget | another process |
|---|---|---|---|---|
| Windows | DXGI `QueryVideoMemoryInfo`, all APIs | both | both | never: the CLI shows the app's as unsupported |
| Linux, Mesa drivers | DRM fdinfo, resident memory if the driver has it | both | no | by PID, same user |
| Linux, NVIDIA | NVML, the larger of its graphics and compute entries | local only | no | by PID |
| macOS | Metal `currentAllocatedSize` | together, as local | recommended working set | never |

- **Zero** means measured: the process has no GPU file open (Linux) or the
  OS counts nothing for it. **Not reported / null** means there is no
  counter: an old kernel, a missing `libnvidia-ml.so.1`, a container whose
  PIDs the driver doesn't know, a failed query. One missing part makes the
  total unknown rather than too small.
- An adapter without memory of its own (most integrated GPUs) reports the
  system memory it uses as local; that is also part of the RAM you have, but
  not always of the process's RSS.
- Software adapters (WARP, lavapipe) use ordinary memory, already in RAM, and
  are left out. Windows counts only node 0 of linked adapters.
- Windows' budget changes with what other programs do. It is what the OS
  currently grants, not the size of the card. Usage can exceed it.
- Buffers shared between processes (on Linux, pictures handed to the
  compositor) can be counted in both.
- Drivers free memory late: after a screen leaves the GPU the number can
  take a moment to drop, and some of the driver's stays while any device is
  open.
- Nothing is measured while drawing. One `resources` request reads the
  counters once; Settings asks once a second while it is visible. On Linux a
  daemon without a GPU file open never touches a driver for it. Otherwise
  NVML may wake a sleeping NVIDIA GPU whose driver the process has loaded;
  it is closed again if the process holds nothing there.

Checked on 2026-12-17 (release build, three screens, RTX 4060, 620.85
driver, about 10 s per case): `moon` on the CPU reads 0 MiB with no GPU file
open and used no CPU time in 3 s unwatched. `planet` on the GPU reads 76 MiB,
against an estimate of about 25 MiB per screen. On lavapipe it reads 2 MiB,
which NVIDIA's loaded driver holds. A whole `asciimural resources --json` call
takes about 2 ms, and 20 in a row cost the daemon at most one 10 ms tick.

## Live daemon, before and after (2026-12-10)

Hyprland, three screens (2 × 1920 × 1080, 1 × 1080 × 1920), Ryzen 7 7700X,
RTX 4060. "Before" is `ca7ab84` (GPU renderer, before any of this work),
"after" is `perf/lightweight`. Default settings unless the case says
otherwise; `auto` is the default renderer.

| case | before: CPU | after: CPU | before: PSS | after: PSS |
|---|---|---|---|---|
| static `moon` (auto) | 0.1% | 0.0% | 49 MiB | 8 MiB |
| `fire` frames, 12 fps (auto, the default wallpaper) | 0.6% | 1.4% | 59 MiB | 24 MiB |
| script fire, 30 fps @12px (auto) | 5.0% | 3.1% | 71 MiB | 30 MiB |
| script planet, 30 fps @12px (auto) | 9.6% | 8.8% | 72 MiB | 30 MiB |
| script planet, 60 fps @6px (auto, moves to the GPU) | 62.0% | 48.8% | 73 MiB | 71 MiB |
| static `moon` (cpu) | 0.0% | 0.0% | 20 MiB | 8 MiB |
| `fire` frames (cpu) | 5.4% | 1.3% | 24 MiB | 24 MiB |
| script fire (cpu) | 12.6% | 2.8% | 37 MiB | 30 MiB |
| script planet 30 fps (cpu) | 19.5% | 8.7% | 38 MiB | 30 MiB |
| script planet 60 fps @6px (cpu) | 88.0% | 57.2% | 42 MiB | 36 MiB |
| script planet 60 fps @6px (gpu) | 64.7% | 50.4% | 74 MiB | 71 MiB |

Threads while a script runs: 21–26 before, 5–10 after. Video memory of the
GPU path on these screens: 281 → 253 MiB (one swapchain image fewer); with
`auto`, static and light wallpapers no longer open a GPU device at all.

The default wallpaper costs 0.8% of a core more than before because `auto`
now keeps it on the CPU (0.5% per screen), which saves 35 MiB of memory and
the GPU's own video memory. See [ADR 0021](adr/0021-auto-renderer-by-cost.md).

## IPC status smoke measurement

On an isolated Sway 1.12 headless 1920×1080 output, release builds before and
with IPC both used 0.00% of one core for idle `moon` (3 s). With `fire` set to
60 fps on the CPU, they used 2.82% and 2.73% respectively (11 s), both
presenting at about 60 fps. `status` reported 0.0 and 60.0 fps respectively
for the two wallpapers. These short single-output samples are a smoke check,
not a replacement for the real-desktop measurements above.

## Micro benchmarks (selected, per frame, one screen)

| stage | before | after |
|---|---|---|
| script fire frame, 1080p @12px | 267 µs | 108 µs |
| script planet frame, 1080p @12px | 592 µs | 592 µs |
| GPU, CPU side, planet 1080p @6px (consecutive frames) | 808 µs | 234 µs |
| GPU, CPU side, planet 4K @6px (consecutive frames) | 3.18 ms | 0.79 ms |
| GPU, CPU side, `fire.asc` 1080p | 20 µs | 25 µs |
| CPU update, planet 1080p @6px | 1.13 ms | 1.04 ms |

A full GPU rebuild (new layout, new atlas) got slower (planet 1080p @6px:
808 → 969 µs) because every slot is written; it happens only when the
screen or the font size changes.

## The app (2026-12-10)

Same machine, release build, the Library tab animating the built-in
wallpapers (tiled by Hyprland to 945 × 1025), measured from `/proc` over 8 s:
3.1% of one core, 190 MiB RSS (mostly the GPU driver, as in the egui spike
of ADR 0015), 10 threads. Previews are drawn by the CPU renderer with
partial repaint, at most 30 fps, only while on screen; a texture is
uploaded only when its preview changed. Not yet measured: the window hidden
or minimized (the spike measured about 0% with egui on Wayland, because the
compositor stops frame callbacks).

## What changed

- Partial repaint on the CPU: only changed cells are redrawn and damaged,
  exactly (see `crates/render-cpu/src/draw.rs`). Changed cells are found
  64 at a time (`core::changed_cells`).
- GPU path: each surface keeps its instance buffers. Cell positions upload
  only when the layout changes; a 20-byte quad per cell (was 48) uploads
  only when the cell changes, through a reused staging belt.
- `auto` renderer: CPU first, GPU only when CPU drawing costs more than 2%
  of a core; back to the CPU after 30 idle seconds, closing the device.
- Idle screens free their shared-memory buffers (a static wallpaper keeps
  none).
- Screens behind a fullscreen app at start-up are paused.
- Fewer threads for scripts; the fire example skips noise where it can't
  show (same pixels).

## What is left

1. **Script content.** The planet example spends about 590 µs per 1080p
   frame in its own noise math; wasm build flags (LTO, SIMD) and the
   wasmtime settings change nothing measurable, and epoch interruption
   costs about 5%. Faster means cheaper noise (it would look different).
2. **CPU glyph blending** is about half of a full CPU draw. Run-length
   filling of big glyphs was tried and was slower; a SIMD blend may help.
3. **Ripple effect:** about 25 ns per cell in a ring (sqrt and exp). It
   only runs for a moment after a click.
4. Not yet measured: an old laptop or iGPU, HiDPI (scale 2).
