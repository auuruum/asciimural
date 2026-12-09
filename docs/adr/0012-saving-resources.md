# 12. Saving resources

- Status: accepted
- Date: 2026-12-09

## Context

A wallpaper runs all day. It must not drain batteries or steal GPU time from
games.

## Decision

All on by default, all configurable:

- pause drawing when a fullscreen app covers a screen
- lower the frame rate on battery
- a global frame rate cap
- draw only on outputs that need it

## Consequences

- Each backend needs fullscreen detection (see `docs/platforms.md`).
- `asciimural status` shows the real fps per screen, so savings are visible.
