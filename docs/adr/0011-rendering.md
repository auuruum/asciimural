# 11. Rendering: wgpu, with a CPU fallback

- Status: accepted; `auto` amended by [0021](0021-auto-renderer-by-cost.md)
- Date: 2026-12-09

## Context

A full 4K grid at high refresh rates needs the GPU, but some machines,
drivers and virtual machines have broken or missing GPU support.

## Decision

- GPU renderer: wgpu (Vulkan, Metal, DX12, GL), a glyph atlas and one
  instanced quad per cell.
- CPU renderer: fontdue plus softbuffer or shm buffers.
- Setting `renderer = auto | gpu | cpu`. `auto` falls back to CPU on any GPU
  failure, logs why, and keeps running.

## Consequences

- The CPU renderer is also the reference for golden-image tests; the GPU
  renderer has a parity test against it.
