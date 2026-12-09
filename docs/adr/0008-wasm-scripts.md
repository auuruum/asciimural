# 8. Scripts are Rust compiled to WebAssembly, run by wasmtime

- Status: accepted
- Date: 2026-12-09

## Context

Live wallpapers (a noise planet, fire) need real code running every frame, at
full screen size, without risking the daemon. We benchmarked a 4-octave noise
planet on a full 4K grid (548×180 cells): native 1.57 ms per frame, wasmtime
1.53 ms per frame.

## Decision

Script wallpapers are small Rust crates written against `asciimural-sdk`,
compiled to `wasm32-unknown-unknown` and run by wasmtime. WebAssembly here is
only a portable, sandboxable machine-code format; there is no browser and no
JavaScript.

## Consequences

- Authors need Rust and `asciimural build`. People who download a wallpaper
  need only asciimural.
- The same `.asc` script runs on every OS.
- `wasmtime::Error` does not convert into `anyhow::Error` with `?`; use
  `wasmtime::Result` at that boundary.
