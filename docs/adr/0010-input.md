# 10. Input for scripts and effects; keyboard off by default

- Status: accepted
- Date: 2026-12-09

## Context

Mouse reactions make the wallpaper feel alive. Keyboard input is useful for
playful wallpapers but reading keys is a privacy risk: a wallpaper must never
see what the user types into other apps.

## Decision

- Scripts receive mouse move, click and scroll.
- Built-in effects (glow, ripple, lens) work on every wallpaper kind and every
  platform.
- **Keyboard input is off by default.** It works only when all of these hold:
  - the wallpaper declares `keyboard` in its header
  - the user enabled it globally and for that wallpaper
  - the bare desktop has focus (clicked, and no app focused since)
- Keys typed in other apps are never read. Where desktop focus can't be
  detected (macOS, GNOME), keyboard input is unavailable, and the docs say so.
  The initial Windows backend does not acquire wallpaper keyboard input at
  all. Its manager explains this without editing saved permissions.

## Consequences

- On layer-shell v4, keyboard interactivity is `none` unless enabled, then
  `on_demand`. A script needs both a click on its surface and compositor
  keyboard focus for that surface. The host does not forward keys already
  held when the wallpaper receives focus.
- The app shows the focus-only hint next to the keyboard switch.
