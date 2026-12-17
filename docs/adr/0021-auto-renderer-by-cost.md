# 21. `auto` renderer: CPU first, GPU only when it pays off

- Status: accepted; amended for shader wallpapers by [0024](0024-shader-wallpapers.md)
- Date: 2026-12-10
- Amends: [0011](0011-rendering.md); on Windows see also [0030](0030-windows-gpu-windows.md)

## Context

ADR 0011 made `auto` mean "GPU when possible". Measured on Hyprland with
three 1080p screens (`crates/bench/live.sh`):

- A static wallpaper on the GPU kept about 51 MiB of proportional memory
  (driver, heap) plus swapchain images in video memory, for a picture that
  never changes. On the CPU, with idle buffers freed, it keeps about 9 MiB.
- For `.asc` frame animations and scripts at the default character size,
  the CPU renderer draws only changed cells; it costs well under 2% of one
  core per screen, close to what the GPU path itself costs the CPU.
- Only dense, fast content (small characters, high frame rates, 4K) costs
  the CPU renderer noticeably more than the GPU path.

## Decision

With `renderer = "auto"`:

- Every screen starts on the CPU.
- A screen moves to the GPU once drawing it on the CPU took more than 2% of
  one core over 3 seconds.
- A screen that drew nothing on the GPU for 30 seconds (static wallpaper,
  paused behind a fullscreen app) moves back to the CPU. The GPU device
  closes when no screen uses it.
- A GPU failure keeps the screen on the CPU, as before, and `auto` doesn't
  try the GPU again until the `renderer` setting changes. Shaders and
  `gpu` first try a lost GPU again ([0031](0031-graphics-recovery.md)).

`gpu` and `cpu` keep their meaning.

## Consequences

- Static and light wallpapers never open a GPU device.
- A heavy wallpaper draws on the CPU for its first 3 seconds.
- Switching costs one GPU start (about 100 ms on the daemon thread); the
  30-second idle rule keeps it rare.
