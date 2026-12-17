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
| `shader` | core | generates and validates WGSL, runs compute on hardware or software, optionally reads cells back |
| `render-gpu` | core, shader, render-cpu (font) | grid → GPU texture with wgpu: glyph atlas + one instance per cell |
| `script` | core, sdk | loads a script's WASM module in wasmtime and calls it each frame |
| `sdk` | | the script author's API; builds for `wasm32-unknown-unknown` |
| `ipc` | | profile discovery, request/response/event types, line framing and local transport |
| `platform` | core, shader, sdk, render-cpu/gpu | draws and presents frames for each desktop backend, behind `cfg` |
| `daemon` | core, shader, render-cpu (font metrics), script, ipc, platform | the background process |
| `ui` | core, daemon (scenes, library), platform, render-cpu, script, shader, ipc | the egui app; previews run the daemon's scene code (ADR 0023) |
| `cli` | core, daemon, platform, ipc, ui, render-cpu, script, shader | argument parsing (clap) and commands |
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
   (fit), centered. Scripts and shaders get a grid that covers the screen at the user's
   character size and draw directly into it.
3. **Effects.** Glow, ripple and lens are pure functions
   `(grid, input state, time) → grid`, so they work on every kind and every
   platform.
4. **Render and present.** The backend draws the prepared grid onto the
   wallpaper surface. On Wayland, a shared GPU device renders straight to a
   swapchain per output. The CPU path draws into Wayland shared memory.

## Daemon and backends

A backend (`asciimural_platform::Desktop`) reserves the desktop and owns the
event loop and the screens. The reservation is independent of the app lock
and IPC listener, and is held until the daemon has stopped.
The daemon implements `asciimural_platform::Host`, and the backend calls it:

- `screen` / `screen_removed`: monitors come and go or change size.
- `pointer`: mouse events, in the screen's pixels.
- `covered`: a fullscreen app starts or stops covering a screen.
- `next_frame`: when a screen next needs drawing (`None` = not until
  something changes).
- `frame` / `shown`: prepare the grid, then report when it is on screen and
  whether the backend submitted a new frame.
- `renderer_changed`: report the selected CPU/GPU path or its release.
- `woken`: the control or power thread called the `Waker`; install prepared
  scenes or apply a runtime flag. IPC accept, reads, writes, library scans,
  and settings/scene preparation do not run on the compositor thread.

The backend follows the daemon's `renderer` setting, and `gpu_preference` for
which GPU that is; `gpu_changed` reports the one in use or why there is none
(ADR 0032). In `auto`, a shader starts on the GPU; other art
starts on the CPU and moves to the GPU only when CPU drawing gets expensive,
then back after 30 idle seconds (ADR 0021). A GPU surface failure switches
that output to the CPU; device failure switches every output using that
device. A screen with no frame due frees its shared-memory buffers. A config change to `renderer` replaces the presentation
path without restarting the daemon.

The backend draws a screen when `next_frame` says it is due **and** the
desktop is ready for a new frame (on Wayland, the previous frame callback
has arrived). The daemon keeps one `View` per screen (wallpaper prepared with
that screen's colors, mouse tracker, timing) in `crates/daemon/src/scene.rs`.

The app's previews use the daemon's own `scene::View` and the CPU renderer,
with one offscreen compute device and private shader memory for each preview
(ADR 0023).

## Frame scheduling and saving resources

Each screen is scheduled at the wallpaper's fps, limited by the global cap and
the battery limit. A screen covered by a fullscreen app, or a static wallpaper
with no active effect, draws nothing. Mouse effects raise the rate while the
mouse moves (up to the cap), and fade out 1.5 s after it stops, after which
the screen drops back to the wallpaper's own rate (`core::input::Tracker`).

## IPC

- Transport: a Unix socket (Linux, macOS) or a named pipe (Windows), via
  `interprocess`, scoped to the current user and profile.
- Framing: one JSON object per line, UTF-8.
- Every message carries the protocol version (`asciimural_ipc::PROTOCOL_VERSION`).
  A client with a different major version gets a clear error.
- Requests: set wallpaper, next, pause/resume, list, status, get/set settings.
  Status includes each screen's place in the desktop layout, for the app's
  screen diagram.
  Events (pushed to the app): screen, wallpaper, renderer, playback, settings,
  and fps changes. See the [version 2 wire contract](docs/ipc.md).

## Config

- App, CLI and daemon resolve the same profile before accessing settings,
  library or IPC. The installed profile uses OS directories; a portable
  copy keeps config and library beside the executable (ADR 0029).
- The daemon watches the file and applies changes live. The app and CLI
  change settings by asking the daemon, which writes the file.
- A broken file is reported and the last good config stays in use.

## Shader host

The format reader checks the container; `shader::Program` generates the
ABI 1 prelude and validates the whole module with naga. Each screen owns a
`Runner` and optionally two state buffers. A new program or grid clears
both. On hardware, a second compute pass finishes colors and mouse effects
and writes instances directly to the renderer. Software and PNG paths
read cells back and use the CPU renderer. See [shader API](docs/shader-api.md).

The control thread watches active files and prepares new views after a
200 ms debounce. A failed parse, compile or script start keeps the last good
view. Last good versions are kept for every wallpaper named in the settings,
so an unplugged screen can return with one; only connected screens' files are
watched, and the others are read again on return.
`Live` supplies IPC resource snapshots without drawing; the per-screen
meter drives warnings and fps reductions. See [performance](docs/performance.md).

## Script host

- Scripts are WASM modules built from Rust with `asciimural-sdk`.
- The daemon caches one compiled module per wallpaper setting and starts an
  independent instance per screen. It gives each only time, grid size, allowed
  input and a random seed. The [ABI](docs/script-abi.md) has no imports or WASI.
- A memory cap and epoch-based time limits bound each instance. A script that
  breaks a limit or traps is stopped on that screen and replaced by an error
  wallpaper; the daemon and the other screens keep running.
