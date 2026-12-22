# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project will adhere to [Semantic Versioning](https://semver.org/spec/v2.0.0.html)
once it has releases.

## [Unreleased]

### Fixed

- The Screens tab and "Use on all screens" now follow the wallpaper you
  just picked, even when playback is paused or a fullscreen app covers
  the desktop.
- A screen already covered by a fullscreen app when the daemon starts is
  now paused; it used to keep drawing behind the app.
- Windows: a rotated (portrait) monitor now gets a portrait wallpaper and is
  drawn upright in the Screens tab. It was treated as landscape.

### Changed

- New installs show `ouranos` instead of `fire`. Settings that already name a
  wallpaper keep it.
- Much lighter daemon. The CPU renderer repaints and sends to the
  compositor only the cells that changed (pixel-identical to a full
  redraw), frames that change nothing are not sent at all, and full draws
  are 3–4× faster. Mouse effects only compute cells near the cursor and
  ripples. On three 1080p screens, `fire.asc` went from 5.5% to 1.5% of a
  core and the planet script from 21% to 10% (CPU renderer).
- `asciimural build` compiles scripts with LTO and one codegen unit (up to
  26% faster frames); the SDK's `ramp` no longer decodes UTF-8 for ASCII
  ramps.
- Scripts compile on the daemon's thread, so no idle compiler threads stay
  behind (21 threads down to 5).

### Added

- `earth`, a new built-in shader wallpaper: the real Earth with its
  continents, deserts and polar ice under thin clouds, turning east on a
  tilted axis. `planet` is unchanged.
- `ouranos`: a built-in shader wallpaper of a ringed ice giant in letters,
  or in dithered dots. Its look, colors, spin and caption can be changed.
- Braille patterns are drawn as a 2×4 grid of solid dots by both renderers;
  the bundled font has no glyphs for them.
- `asciimural-bench`: benchmarks for every hot path
  (`cargo run --release -p asciimural-bench [filter]`), and
  `crates/bench/live.sh` to measure the real daemon.

- Wayland GPU rendering with wgpu: one glyph atlas and direct presentation
  to each output, with live `renderer = "auto" | "gpu" | "cpu"` selection and
  automatic CPU fallback by default.

- `asciimural daemon`: the live wallpaper on wlr-layer-shell compositors
  (Hyprland, sway, niri, KDE Plasma, COSMIC). It covers every monitor and
  follows monitors being plugged in and out. Frames are timed to the
  wallpaper's fps under a global cap, and drawing waits for the compositor.
  - Mouse effects: `desktop` and `everywhere` (Hyprland) modes, plus
    click-through `off`.
  - Drawing pauses behind fullscreen apps (Hyprland IPC, or
    `wlr-foreign-toplevel-management`) and drops to 10 fps on battery.
- `config.toml`: playback, mouse and per-screen settings, applied live when
  saved; a commented starter file on first run (`docs/config.md`).
- Built-in wallpapers inside the binary (`fire`, `moon`, `donut`), and an
  error wallpaper when the configured one can't load.
- Autostart: a systemd user unit, an XDG autostart entry, and Hyprland Lua
  instructions (`docs/autostart.md`).

- `asciimural-core`: grid and cells, the `.asc` reader and canonical writer
  (all three kinds; scripts are stored but not run yet), fill/fit layout,
  and the glow, ripple and lens effects.
- `asciimural-render-cpu`: CPU renderer with the bundled JetBrains Mono,
  PNG output.
- `asciimural render`: render one frame of a wallpaper to PNG, with optional
  simulated cursor, click and effects.
- Example wallpapers: `moon` (static), `fire` and `donut` (frames).
- Golden-image tests for the CPU renderer.

- Repository skeleton: workspace with all crates, CLI with subcommand stubs,
  bundled fonts, CI on Linux, Windows and macOS, and the project docs
  (architecture, `.asc` format, platforms, design, ADRs, roadmap).
