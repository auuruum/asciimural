# 23. App previews run the daemon's scene code

- Status: accepted
- Date: 2026-12-10

## Context

`docs/design.md` says previews are rendered by the same code as the real
wallpaper. The code that prepares a wallpaper for a screen (colors, layout,
script instances, mouse effects, frame timing) is `scene.rs` in the daemon,
not in `core`, because it uses platform types and the script host.

## Decision

- `asciimural-ui` depends on `asciimural-daemon` and uses its public
  `scene` module (`Prepared`, `View`) for every preview, drawn by the CPU
  renderer into egui textures.
- The daemon also exports `load_wallpaper`, `library` and `library_dir`, so
  the app finds and loads the same wallpapers.

## Consequences

- A preview is exactly what the wallpaper draws, mouse effects included.
- The app binary already contained the daemon (ADR 0004), so its size
  doesn't change.
- Scene changes in the daemon now affect the app; the UI snapshot tests
  catch visual differences.
