# Roadmap

Each milestone has one integration branch and one pull request (ADR 0026).
The owner tests and merges the pull request before the next milestone starts.

## Milestone 0: repository

- [x] Workspace with all crates, binary with help and subcommand stubs
- [x] Bundled fonts with licenses
- [x] Docs, ADRs, design, platform notes, `.asc` format spec
- [x] CI on Linux, Windows and macOS

## Milestone 1: `feat/core`

- [x] Grid and cells (character, foreground, background)
- [x] `.asc` reader and writer for `static` and `frames` (and `script`
      containers; running scripts is milestone 3)
- [x] Fill/fit layout
- [x] Effects as pure functions: glow, ripple, lens
- [x] CPU renderer
- [x] `asciimural render`
- [x] Golden-image tests
- [x] Example `static` and `frames` wallpapers in `examples/`

## Milestone 2: `feat/wayland`

- [x] `asciimural daemon` on layer-shell compositors, every output, hotplug
- [x] Frame scheduling at the wallpaper's fps
- [x] Mouse effects, including click-through mode
- [x] Config load and live reload
- [x] Fullscreen pause and battery saving
- [x] systemd user unit and autostart docs

## Milestone 3: `feat/scripts`

- [x] `sdk`, the wasmtime host and the sandbox
- [x] Input events and the keyboard permission flow
- [x] `asciimural build` and script rendering via `asciimural render`
- [x] `planet` and `fire` as script examples
- [x] Golden tests at fixed times
- [x] Crash/timeout test: the daemon survives a bad script

## Milestone 4: `feat/gpu`

- [x] wgpu renderer, auto fallback and the `renderer` setting
- [x] Parity test against the CPU renderer within a tolerance

## Milestone 5: `feat/ipc-cli`

- [x] [Local IPC protocol](ipc.md) with settings requests and pushed events
- [x] `set`, `next`, `pause`, `resume`, `list`, and `status`
- [x] `status`: each screen, its displayed wallpaper, active renderer and measured fps

## Milestone 6: `feat/ui`

- [x] The egui app per `docs/design.md`: Library, Screens, Customize, Settings
- [x] `.asc` import by drag and drop
- [x] Tray icon (in the daemon, ADR 0022)
- [x] `egui_kittest` snapshot tests for each screen
- [ ] Owner approves the look on their machine

**First working version**: runs on Hyprland, KDE and COSMIC. Update the README
quick start and this roadmap.

## Shader wallpapers and AI-first authoring

Decided in [ADR 0024](adr/0024-shader-wallpapers.md) and
[ADR 0025](adr/0025-ai-first-authoring.md). Runtime, gallery and authoring ship together on `feat/shader`:

- [x] `docs/shader-wallpapers`: the ADRs, [shader API](shader-api.md) and
      format spec
- [x] `feat/shader`: `kind = "shader"`: loader and validation, GPU and
      software-adapter paths, per-screen `renderer`, `[params]` in config
      and the app, memory, mouse effects on the GPU, heavy-screen warnings,
      the runtime budget guard, picture tests on lavapipe in CI
- [x] `fire-shader` and `planet` built-ins; keep the distinct `fire` animation
- [x] Live reload, Linux desktop notifications, `resources` CLI and Settings
- [x] `feat/authoring`: `asciimural new`, `check`, `skill install`, the skill
      in `skills/asciimural-wallpaper/` and the gallery in `examples/shaders/`
- [x] [Authoring exam](authoring-eval.md)
- [ ] Owner: run the exam and record the first results
- [x] Separate: `MemoryHints::MemoryUsage` for the GPU renderer (255 → 75 MiB
      video memory in the Planet experiment)

## After the first version

Same workflow, one prompt each:

- [ ] **Theme sync with Noctalia** (owner request, 2026-12-09). Noctalia
  builds its color scheme (bar, terminals, GTK, Qt, Hyprland...) from the
  wallpaper image. With asciimural drawing the wallpaper, Noctalia should take
  its colors from asciimural's wallpaper instead. Possible routes (to check
  against Noctalia's docs and IPC first): give Noctalia a rendered PNG of the
  current wallpaper whenever it changes, or hand it the wallpaper's palette
  directly. Then do the same for other shells and tools (matugen, pywal).
- [ ] GNOME fallback
- [ ] Windows 10/11, including desktop toasts and native resource reporting
- [ ] Windows wallpaper keyboard input (separate follow-up). First prove
      bare-desktop focus and non-collection of keys typed in other apps
      under [ADR 0010](adr/0010-input.md).
- [ ] macOS, including `UNUserNotificationCenter` and native resource reporting
      (GPU memory is already measured)
- [ ] X11
- [ ] Image/GIF import
- [ ] Playlists (design and approve in `docs/design.md` first)
- [ ] Automatic app updates for Linux, Windows and macOS once public releases
      are available. Keep updates manual in the Windows integration PR.

## v2 ideas (not planned)

- One wallpaper spanning all screens
- A built-in script editor with live preview
- Online sharing
