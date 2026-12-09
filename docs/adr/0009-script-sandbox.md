# 9. Script sandbox

- Status: accepted
- Date: 2026-12-09

## Context

Wallpapers are downloaded from strangers and run all day. A script must not
read files, use the network or freeze the desktop.

## Decision

- No WASI, and no imports beyond the host API: time, screen size, input
  events, a random seed. Modules with any other import are refused before
  they run.
- A memory cap and a per-frame time limit (epoch interruption or fuel).
- A script that traps, runs out of time or memory is stopped and replaced by a
  visible error wallpaper. The daemon never crashes.

## Consequences

- A test proves the daemon survives a crashing and a looping script.
- Scripts can't load assets at runtime; they embed what they need.
