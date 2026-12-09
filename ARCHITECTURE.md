# Architecture

How asciimural is put together. Decisions and their reasons are in
[`docs/adr/`](docs/adr/). This file describes the target design; parts that
are not built yet are marked in [`docs/roadmap.md`](docs/roadmap.md).

## Process model

```text
 ┌──────────────┐   JSON lines over       ┌──────────────────────────┐
 │ asciimural   │   Unix socket / named   │ asciimural daemon         │
 │ (egui app)   │ ◄─────────────────────► │  owns the wallpaper       │
 └──────────────┘        pipe             │  writes config.toml       │
 ┌──────────────┐                         │  one surface per screen   │
 │ asciimural   │ ◄─────────────────────► │                           │
 │ set/next/... │                         └──────────────────────────┘
 └──────────────┘
```

- One binary, three roles (`docs/adr/0004-one-binary.md`). With no arguments
  it opens the app; `daemon` runs the wallpaper; other subcommands are the CLI.
- The **daemon** is the only process that draws the wallpaper and the only one
  that writes the config. It keeps running when the app closes.
- The **app** and the **CLI** are clients. If the daemon isn't running they
  say so and can start it.

## Crates

| crate | depends on | role |
|---|---|---|
| `core` | | grid, cells, `.asc` reader/writer, fill/fit layout, effects. Pure functions, no I/O. |
| `render-cpu` | core | grid → RGBA pixels with fontdue and a glyph cache |
| `render-gpu` | core | grid → GPU texture with wgpu: glyph atlas + one instance per cell |
| `script` | core, sdk | loads a script's WASM module in wasmtime and calls it each frame |
| `sdk` | | the script author's API; builds for `wasm32-unknown-unknown` |
| `ipc` | | request/response/event types and the line framing |
| `platform` | core, sdk | one module per desktop backend (Wayland, X11, GNOME, Windows, macOS), behind `cfg` |
| `daemon` | core, renderers, script, ipc, platform | the background process |
| `ui` | core, render-cpu/gpu, ipc | the egui app |
| `cli` | core, daemon, ui, render-cpu, script | argument parsing (clap) and commands |
| `asciimural` | cli | `main()` |

## Data flow

```text
 .asc file ──► Wallpaper ──► Grid (per screen, per frame) ──► effects ──► renderer ──► surface
                 │            ▲                                   ▲
                 │            │ script: host calls the module     │ mouse position,
                 │            │ with time, size, input            │ clicks (per screen)
                 └ static / frames: pick frame by time × fps
```

1. **Load.** `core` parses the `.asc` file into a `Wallpaper`: header plus a
   list of frames, or a WASM module.
2. **Grid.** Static and frames art keeps its own grid; `core::layout`
   scales the character size so it covers the screen (fill) or fits on it
   (fit), centered. Scripts get a grid that covers the screen at the user's
   character size and draw directly into it.
3. **Effects.** Glow, ripple and lens are pure functions
   `(grid, input state, time) → grid`, so they work on every kind and every
   platform.
4. **Render.** The GPU renderer (or the CPU renderer as fallback) turns the
   grid into pixels.
5. **Present.** The platform backend puts the pixels on the screen's
   wallpaper surface.

## Daemon and backends

A backend (`asciimural_platform::run`) owns the event loop and the screens.
The daemon implements `asciimural_platform::Host`, and the backend calls it:

- `screen` / `screen_removed`: monitors come and go or change size.
- `pointer`: mouse events, in the screen's pixels.
- `covered`: a fullscreen app starts or stops covering a screen.
- `next_frame`: when a screen next needs drawing (`None` = not until
  something changes).
- `draw`: fill this screen's pixels (B, G, R, X bytes).
- `woken`: the config watcher or the power watcher (threads in the daemon)
  called the `Waker`; reload.

The backend draws a screen when `next_frame` says it is due **and** the
desktop is ready for a new frame (on Wayland, the previous frame callback
has arrived). The daemon keeps one `View` per screen (wallpaper prepared with
that screen's colors, mouse tracker, timing) in `crates/daemon/src/scene.rs`.

The app's previews use the same `core` code and a renderer, so a preview is
exactly what the wallpaper will look like.

## Frame scheduling and saving resources

Each screen is scheduled at the wallpaper's fps, limited by the global cap and
the battery limit. A screen covered by a fullscreen app, or a static wallpaper
with no active effect, draws nothing. Mouse effects raise the rate while the
mouse moves (up to the cap), and fade out 1.5 s after it stops, after which
the screen drops back to the wallpaper's own rate (`core::input::Tracker`).

## IPC

- Transport: a Unix socket (Linux, macOS) or a named pipe (Windows), via
  `interprocess`, at a per-user path.
- Framing: one JSON object per line, UTF-8.
- Every message carries the protocol version (`asciimural_ipc::PROTOCOL_VERSION`).
  A client with a different major version gets a clear error.
- Requests: set wallpaper, next, pause/resume, list, status, get/set settings.
  Events (pushed to the app): screen added/removed, wallpaper changed, fps.

## Config

- `config.toml` in the OS config folder (the `directories` crate), for example
  `~/.config/asciimural/config.toml`.
- The daemon watches the file and applies changes live. The app and CLI
  change settings by asking the daemon, which writes the file.
- A broken file is reported and the last good config stays in use.

## Script host

- Scripts are WASM modules built from Rust with `asciimural-sdk`.
- The daemon caches one compiled module per wallpaper setting and starts an
  independent instance per screen. It gives each only time, grid size, allowed
  input and a random seed. The [ABI](docs/script-abi.md) has no imports or WASI.
- A memory cap and epoch-based time limits bound each instance. A script that
  breaks a limit or traps is stopped on that screen and replaced by an error
  wallpaper; the daemon and the other screens keep running.
