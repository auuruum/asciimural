# asciimural

Live ASCII-art wallpapers for every desktop. Still pictures, frame
animations, or small programs that draw every frame, on every monitor,
reacting to your mouse. A manager app lets you browse your library, pick a
wallpaper per screen and change every setting live. A command line does the
same from the terminal.

**Status: early development.** It can't set your wallpaper yet: today it
reads wallpapers and renders frames to PNG. The plan is in
[`docs/roadmap.md`](docs/roadmap.md).

## Platforms

| Desktop | Tier | Status |
|---|---|---|
| Hyprland, sway, niri, KDE Plasma (Wayland), COSMIC | 1 | planned for the first version |
| X11 (EWMH window managers) | 1 | planned after the first version |
| Windows 10 (1809+) and 11 | 1 | planned after the first version |
| macOS 13+ | 1 | planned after the first version |
| GNOME 45+ | 2 | planned after the first version |

Tier 1: live animation and mouse effects. Tier 2: a static or slowly updated
image, because GNOME offers no way to draw a live wallpaper. Details and test
checklists: [`docs/platforms.md`](docs/platforms.md).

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

Today you can render a frame of a wallpaper to a picture:

```sh
asciimural render examples/fire.asc --out fire.png --size 1920x1080 --time 1.5
asciimural render examples/donut.asc --out donut.png --effects glow,ripple --cursor 960,540 --ripple-age 0.3
```

Setting the wallpaper comes with the first working version. It will look like this:

```sh
asciimural daemon &          # start the wallpaper (autostart is set up later)
asciimural set fire          # show a wallpaper on every screen
asciimural                   # open the app
```

## Writing a script wallpaper

Script wallpapers are small Rust crates built against `asciimural-sdk` and
compiled to WebAssembly, a portable machine-code format (no browser, no
JavaScript). They run in a sandbox at native speed. `asciimural build` packs
one into a single `.asc` file that anyone can use without installing Rust.

A guide will be here once the SDK lands (milestone 3). The file format is
specified in [`docs/asc-format.md`](docs/asc-format.md).

## Contributing

See [`CONTRIBUTING.md`](CONTRIBUTING.md). Platform reports from real machines
are especially welcome.

## License

MIT, see [`LICENSE`](LICENSE). The bundled fonts, Inter and JetBrains Mono,
are under the SIL Open Font License 1.1 (see [`assets/fonts/`](assets/fonts/)).
