# 4. One binary

- Status: accepted
- Date: 2026-12-09

## Context

The product has three faces: the background wallpaper, the manager app and a
command line. Shipping three programs complicates installing and autostart.

## Decision

One binary, `asciimural`:

- `asciimural` opens the app
- `asciimural daemon` runs the wallpaper
- `asciimural set <wallpaper> [--screen NAME]`, `next`, `pause`, `resume`,
  `list`, `status` control it
- `asciimural build <script.rs>` packs a script wallpaper
- `asciimural render <file.asc> --out x.png --size WxH --time T` renders one
  frame to PNG, for tests and debugging

## Consequences

- The binary links the UI toolkit even when it only runs the daemon. The
  daemon must not initialise UI code, so its memory use stays small.
- `render` makes the renderer testable without a desktop.
