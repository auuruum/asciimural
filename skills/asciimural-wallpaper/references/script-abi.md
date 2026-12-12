# Script wallpapers: build and ABI 1

## Build and run

Implement `asciimural_sdk::Wallpaper`, then use `wallpaper!(YourType)` once.
`new(seed)` creates a wallpaper; `resize(size)` tells it the grid dimensions
and cell aspect ratio; `event(event)` is optional; `draw(canvas, t)` writes
characters and colors at `t` seconds. See the [Planet and Fire examples](../examples/README.md).

```sh
rustup target add wasm32-unknown-unknown
asciimural build examples/scripts/fire --out fire.asc
asciimural render fire.asc --out still.png --size 1280x720 --time 2
```

A crate needs `[lib] crate-type = ["cdylib"]` and a dependency on
`asciimural-sdk` (the examples use the SDK from this checkout). Add optional
`name`, `author`, `description`, `accent`, `fps`, `input`, `fg`, or `bg` under
`[package.metadata.asciimural]`; they use the [.asc header rules](asc-format.md).
Without a `name`, the build uses the package name. Alternatively, pass a
single `.rs` file using the SDK; `asciimural build` wraps it in a crate with the
SDK bundled in the binary. The file stem supplies the wallpaper name.

The output is one `.asc` file with a release-build Wasm module. It normally
includes `Cargo.toml` and the Rust files under `src/` for readers; pass
`--no-source` to omit them. Source sections aren't compiled by the player and
aren't a bundle of the crate's dependencies or assets. **Only run `build` on
source you trust:** Cargo may execute ordinary build scripts and proc macros
on your machine. Playing a packed `.asc` doesn't run Cargo and needs no Rust
installation.

One compiled module can be shared by multiple screens, but each has its own
instance and seed. In the daemon, time starts at the instance's first frame;
time is monotonic and may jump when a screen is paused or doesn't draw a
frame. `asciimural render` uses seed 0, and draws one frame at the requested
time without replaying intermediate frames. Scripts that want a reproducible
still should base that frame on elapsed time and seed, not the number of
previous calls. `--cursor` sends a synthetic move only if the script declares
mouse input. The renderer never synthesizes keyboard input.

## Wasm interface

The `.asc` header says `abi = 1`. A Wasm module must import **nothing** (no
WASI or other host calls), export its linear memory as `memory`, and provide:

| Export | Signature | Called when |
|---|---|---|
| `am_init` | `(i64) -> ()` | Once, with the seed. |
| `am_resize` | `(i32, i32, f32) -> i32` | Before input or the first frame and when dimensions change. Arguments are columns, rows, and cell width divided by cell height. The result is a byte offset to the row-major cells. |
| `am_event` | `(i32, f32, f32, i32) -> ()` | For an allowed input event; arguments are `kind`, `a`, `b`, `code`. |
| `am_frame` | `(f64) -> ()` | Draw the current frame at the elapsed time in seconds. |
| `am_panic_message` | `() -> i32` | Optional. After a trap: return 0 for no message, otherwise the offset of a little-endian `u32` byte length followed by UTF-8. At most 1000 bytes are shown. |

Calls are sequential, not re-entrant. Integers holding offsets, dimensions or
codes are unsigned. The cells returned by resize remain readable at that
offset until the next resize. Each cell takes 12 bytes: a little-endian `u32`
Unicode scalar, red/green/blue/padding foreground bytes, and then
red/green/blue/padding background bytes. An unwritten scalar `0` is a space;
characters the host can't show as one cell become `?`. Drawing a space shows
only the background. The SDK keeps the canvas across draws until resize.

## Events

Coordinates are fractional cells, with `(0, 0)` at the top-left of the grid.
Unused fields are zero. Positive `dy` scrolls down.

| `kind` | Event | `a`, `b` | `code` |
|---|---|---|---|
| 1 | Mouse move | Column, row | — |
| 2 | Mouse leave | — | — |
| 3 / 4 | Mouse button down / up | Column, row | 0 = left, 1 = right, 2 = middle |
| 5 | Scroll | Horizontal, vertical (lines) | — |
| 6 / 7 | Key down / up | — | Key code |
| 8 | Text | — | Unicode scalar interpreted with the keyboard layout and modifiers |
| 9 | Keyboard leave | — | — |

Key codes below `0x110000` are Unicode scalars (lowercase, without shift).
From `0x110000` the named keys are Other, Escape, Enter, Tab, Backspace,
Delete, Insert, Left, Right, Up, Down, Home, End, PageUp, PageDown, in that
order. `0x110100 + n` represents F1 through F12 for `n` from 1 to 12. On keyboard leave,
treat all keys as released.

Mouse events require `input = ["mouse"]` (or `"mouse"` alongside `"keyboard"`)
and a mouse mode other than `off`. With Hyprland's `everywhere` mode only
movement is observed over other windows, not clicks or scroll. Keyboard
requires the declaration, both [permission settings](config.md#keyboard),
and compositor keyboard focus on the wallpaper after a desktop click.

## Limits and failure

Linear memory is capped at 128 MiB per instance. Setup calls (instantiation,
init, resize) may each take up to 1 s; frame and input calls may each take up
to 100 ms. A trap, time or memory limit, or unreadable grid stops the
instance. The daemon draws an error wallpaper on that screen without
stopping the others. Saving `config.toml` reloads the file and starts a fresh
instance.
