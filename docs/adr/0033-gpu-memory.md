# 33. GPU memory: each process measures itself, per adapter

- Status: accepted
- Date: 2026-12-17
- Extends: [0005](0005-process-model.md),
  [0012](0012-saving-resources.md), [0032](0032-gpu-preference.md)

## Context

`resources` showed one video memory number per process: what a Linux driver
reported, or asciimural's own estimate. Windows had only the estimate. A
missing counter and a process without a GPU both read "n/a", and on a
computer with several GPUs the number said nothing about which. DXGI and
Metal answer only for the process that asks, so a CLI that measured "the
daemon" there would report itself.

## Decision

- The daemon and the app each read their own counters. The CLI passes the
  daemon's on and reads the app's only where the OS attributes memory to a
  PID (Linux). Elsewhere it says `unsupported`; the app's Settings show it.
- Measurements are per adapter and per process: local and non-local use, each
  with the OS's budget where there is one. Adapters are told apart by LUID,
  PCI address or registry ID, so several devices, APIs or screens on one
  adapter count once.
- A result is `measured` (zero is a measurement), `unsupported` or
  `unavailable` with a reason. A total with an unknown part is unknown.
- The renderer's estimates stay, because no OS splits memory by screen. They
  are always marked as estimates and never added to measurements.
- Windows asks DXGI directly instead of through wgpu's devices: it counts
  DirectX, Vulkan and OpenGL alike, and works without an open device.
- Counters are read when someone asks, on the asking connection's thread,
  never while drawing and never by opening an adapter.
- The new fields are optional additions to IPC version 3 and to
  `resources: 2`.

## Consequences

- On Windows and macOS `asciimural resources` has no number for the app, and
  its total is marked partial while the app is open. Passing it through IPC
  would need the hidden app to wake up for every sample.
- `video_driver_bytes` on Linux now prefers resident over allocated memory,
  adds up the tiles of a GPU, covers integrated GPUs, adds NVIDIA's memory to
  another GPU's, and is 0 instead of null without a GPU.
- Numbers of different drivers aren't comparable to the byte; limits are in
  [performance.md](../performance.md#what-the-gpu-memory-numbers-mean).
