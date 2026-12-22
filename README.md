# asciimural

Live ASCII-art wallpapers for every desktop. Still pictures, frame
animations, or small programs that draw every frame, on every monitor,
reacting to your mouse. A manager app lets you browse your library, pick a
wallpaper per screen and change every setting live. A command line does the
same from the terminal.

**Status: early development.** The live wallpaper works on wlr-layer-shell
compositors (Hyprland, sway, niri, KDE Plasma, COSMIC) for still, animated,
script and shader wallpapers, with GPU rendering and a CPU fallback. The app and the CLI control a running daemon. The plan is in
[`docs/roadmap.md`](docs/roadmap.md).

## Platforms

| Desktop | Tier | Status |
|---|---|---|
| Hyprland, sway, niri, KDE Plasma (Wayland), COSMIC | 1 | works on Hyprland; others built, waiting for tests |
| X11 (EWMH window managers) | 1 | planned after the first version |
| Windows 10 (1809+) and 11 | 1 | [experimental static CPU desktop](docs/platforms.md#static-cpu-desktop-check-22), primary display; native verification pending |
| macOS 13+ | 1 | planned after the first version |
| GNOME 45+ | 2 | planned after the first version |

Tier 1: live animation and mouse effects. Tier 2: a static or slowly updated
image, because GNOME offers no way to draw a live wallpaper. Details and test
checklists: [`docs/platforms.md`](docs/platforms.md).

## Test artifacts

Unsigned Linux and macOS test archives are available from successful CI runs.
See [`docs/test-artifacts.md`](docs/test-artifacts.md) for downloads, checksum
verification and the distinction between packaging and desktop support.

## Build from source

You need [Rust](https://rustup.rs). The right compiler version is picked up
from `rust-toolchain.toml`.

```sh
git clone https://github.com/auuruum/asciimural
cd asciimural
cargo build --release
./target/release/asciimural --help
```

## Quick start

Install, then start the wallpaper:

```sh
cargo install --path crates/asciimural   # puts asciimural in ~/.cargo/bin
asciimural daemon
```

It shows the built-in `ouranos` on every monitor. Change what each screen shows
in `~/.config/asciimural/config.toml` (created on first run). Saved changes
apply at once. Every setting is in [`docs/config.md`](docs/config.md), and
starting at login is in [`docs/autostart.md`](docs/autostart.md). Stop any
other wallpaper tool first (hyprpaper, Noctalia's wallpaper and so on).
By default (`renderer = "auto"`), shaders start on the GPU. Other wallpapers
start on the CPU and switch
to the GPU if rendering that screen exceeds 2% of one CPU core. If the GPU
fails, the daemon stays on the CPU. Set `renderer = "cpu"` before the first
section of the config to disable GPU rendering, or `renderer = "gpu"` to
require it.

Open the app to browse the library, put a wallpaper on each screen,
customize it and change settings; every change applies at once:

```sh
asciimural          # no arguments opens the app
```

Drop `.asc` files onto the app window or import one from a terminal.
Neither command below needs a running daemon:

```sh
asciimural import test.asc
asciimural list
```

`import` checks the file, copies it into the library and prints the copy's
path. An open Library tab updates automatically. Importing identical content
again returns the existing path. If the name is taken by different content,
the new copy gets a suffix such as `test-2.asc`.

`import` doesn't change your wallpaper. Conversely, `set test.asc` displays
the file directly without adding it to the library.

On a supported desktop, opening the app connects first and starts the daemon
once if it is absent. A clean profile starts with Fire; reopening restores your
saved selections. Launching the same profile again activates its existing
manager. Failed startup leaves the library usable offline, with an explicit
Start retry; losing a running daemon never automatically respawns it.

Starting at login is opt-in. The daemon also shows a tray icon where your
desktop has a tray. Closing the app leaves the wallpaper running. Choose
**Quit asciimural** in the tray or run `asciimural quit` from the same copy to
close the app and stop its daemon without changing your login settings.

To run `asciimural` from any folder, turn on Settings → System → Terminal
command, or run `asciimural path add` once; `asciimural path remove` undoes
it ([details](docs/cli-path.md)).

Or, from a terminal, control the running daemon:

```sh
asciimural set moon                        # every screen
asciimural set examples/donut.asc --screen DP-1
asciimural next
asciimural pause
asciimural resume
asciimural status
asciimural quit                            # this profile only
asciimural resources --watch
asciimural set planet                     # live shader
```

Selections persist in `config.toml`. Pause lasts until resume or daemon
restart. Status reports the wallpaper actually shown on each screen, its
active renderer and measured fps (idle static wallpapers reach 0 fps). See
[settings and the wallpaper library](docs/config.md) and the [local IPC
protocol](docs/ipc.md). If upgrading from IPC v1 or earlier, stop the old daemon
before starting the new one.

Run `asciimural doctor` to check your profile and daemon connection without
starting the daemon or changing anything. Use `asciimural doctor --json`
for the [versioned diagnostics report](docs/doctor.md).

You can also render a frame of a wallpaper to a picture:

```sh
asciimural render examples/fire.asc --out fire.png --size 1920x1080 --time 1.5
asciimural render examples/donut.asc --out donut.png --effects glow,ripple --cursor 960,540 --ripple-age 0.3
```

## Writing a shader wallpaper

Write one WGSL function per cell. No Rust toolchain or running daemon is
needed to check the file once asciimural is installed.

```sh
asciimural new waves
cd waves
asciimural check waves.asc --watch
```

Edit the file, then look at the five PNGs in `waves-check/`. To use it
on the desktop, run `asciimural set waves.asc`. See the [authoring guide](docs/authoring.md),
[shader API](docs/shader-api.md) and [eight examples](examples/shaders/).

## Writing a script wallpaper

Script wallpapers are small Rust crates built against `asciimural-sdk` and
compiled to WebAssembly, a portable machine-code format (no browser, no
JavaScript). They run in a sandbox at native speed. `asciimural build` packs
one into a single `.asc` file that anyone can use without installing Rust.

Try one of the packaged [script examples](examples/README.md), or rebuild it
with the pinned Rust toolchain and the `wasm32-unknown-unknown` target:

```sh
asciimural build examples/scripts/planet --out planet.asc
asciimural render planet.asc --out planet.png --size 1280x720 --time 2 --character-size 12
```

Set `wallpaper` to the script's path in [`config.toml`](docs/config.md) to
run it on the desktop. On Linux, building the daemon requires libxkbcommon
development files (`libxkbcommon-dev` on Debian/Ubuntu).

For authors: see the [SDK examples](examples/scripts/), the [ABI and build
guide](docs/script-abi.md), and the [file format](docs/asc-format.md).

## Contributing

See [`CONTRIBUTING.md`](CONTRIBUTING.md). Platform reports from real machines
are especially welcome.

## License

MIT, see [`LICENSE`](LICENSE). The bundled fonts, Inter and JetBrains Mono,
are under the SIL Open Font License 1.1 (see [`assets/fonts/`](assets/fonts/)).
