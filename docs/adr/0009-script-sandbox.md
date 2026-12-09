# 9. Script sandbox

- Status: accepted
- Date: 2026-12-09

## Context

Wallpapers are downloaded from strangers and run all day. A script must not
read files, use the network or freeze the desktop.

## Decision

- ABI 1 accepts no imports, including WASI. Time, grid size, input events,
  and a seed are passed as arguments to exports.
- Each instance has a 128 MiB linear-memory cap. Epoch interruption enforces
  a 100 ms timeout for draw and input calls and a 1 s timeout for each setup
  call. A watchdog sleeps while no script is running.
- A script that traps, runs out of time or memory is stopped and replaced by a
  visible error wallpaper. The daemon never crashes.

## Consequences

- A test proves the daemon survives a crashing and a looping script.
- Scripts can't load assets at runtime; they embed what they need.
