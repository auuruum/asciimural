# The `.asc` wallpaper format, version 1

Every asciimural wallpaper is one `.asc` file: a plain-text file holding a
small header and a body. There are four kinds:

- `static`: one picture.
- `frames`: an animation made of pictures played in a loop.
- `script`: a program (Rust compiled to WebAssembly) that computes every frame.
- `shader`: a WGSL function that computes each cell, on the GPU or the CPU.
  See the [API](shader-api.md).

This document is the specification. The reader and writer in
`asciimural-core` follow it exactly; if they disagree, one of them is a bug.

## 1. Overall layout

```text
asciimural 1            ← magic line
kind = "static"         ← header: TOML
name = "Moon"
---                     ← end of header
...body...
```

1. **Encoding**: UTF-8. A leading byte-order mark is ignored. Line endings may
   be LF or CRLF; a CR right before an LF is removed everywhere, including in
   the body. A missing newline at the end of the file is allowed.
2. **Magic line**: the first line is exactly `asciimural 1` (trailing spaces
   and tabs allowed). `1` is the format version. A reader that sees any other
   version number refuses the file with "format version N is not supported".
   Anything else on the first line means "not an asciimural wallpaper".
3. **Header**: every line after the magic line up to the first line that is
   exactly `---` (trailing spaces and tabs allowed) is a
   [TOML](https://toml.io) document. Readers accept TOML 1.1 (which
   includes every TOML 1.0 document); the writer only emits TOML 1.0. A file
   without a `---` line is invalid.
4. **Body**: everything after the `---` line. What it contains depends on
   `kind` (sections 4 to 7).

## 2. Header

| key | type | required | default | meaning |
|---|---|---|---|---|
| `kind` | string | yes | | `"static"`, `"frames"`, `"script"` or `"shader"` |
| `name` | string | yes | | display name, 1 to 64 characters |
| `author` | string | no | none | who made it |
| `description` | string | no | none | one or two sentences for the app |
| `accent` | color | no | dominant foreground color | the app's accent color while this wallpaper is selected |
| `fps` | number | no | `static`: none, `frames`: 10, `script` and `shader`: 30 | frames per second, greater than 0 and at most 240 |
| `input` | array of strings | no | `[]` | what it reacts to: `"mouse"`, `"keyboard"` |
| `fg` | color | no | `"#d8d8d8"` | default foreground (character) color |
| `bg` | color | no | `"#000000"` | default background color, also used outside the art |
| `size` | `[cols, rows]` | no | inferred from the art | `static`/`frames` only: the grid size, at least the art's size (section 9) |
| `abi` | integer | `script` and `shader` | | host API version the script or shader was written for, currently `1` for both ([scripts](script-abi.md), [shaders](shader-api.md)) |
| `ramps` | table | no | `{}` | `shader` only: named character ramps, see [shader API](shader-api.md#helpers) |
| `memory` | boolean | no | `false` | `shader` only: keep four numbers per cell between frames |
| `palette` | table | no | `{}` | color keys for per-cell colors, see section 3 |
| `params` | table | no | `{}` | `shader` only: settings the user can change, see [shader API](shader-api.md#params-settings-the-user-can-change) |

Rules:

- A **color** is a string `"#rrggbb"` (six hex digits, any case).
- `fps` for `static` is ignored: a static wallpaper is drawn once and redrawn
  only when an effect or a resize needs it.
- `input` declares what the wallpaper wants. It does not grant anything:
  - `"mouse"` lets a `script` receive mouse events. Built-in effects (glow,
    ripple, lens) work on every kind without it.
  - `"keyboard"` is a request. Keys reach the wallpaper only if the user
    enabled keyboard input globally **and** for this wallpaper, **and** the
    bare desktop has focus (see `docs/adr/0010-input.md`). Static and frames
    wallpapers cannot use the keyboard, so `"keyboard"` is invalid for them.
    Shaders cannot either (API 1).
  - Unknown values are an error.
- Keys that don't apply to the kind (`fps` for static, `size` for scripts
  and shaders, `abi` for static and frames, `ramps`, `memory` and `params`
  for anything but shaders) are ignored with a warning.
- Unknown top-level keys are ignored with a warning, so newer files still open
  in older versions when the change is harmless. Incompatible changes bump the
  version on the magic line instead.
- The app only shows `name`, `author` and `description` as plain text, never
  as markup.

## 3. Cells and colors

A wallpaper is a grid of **cells**. Each cell has a character, a foreground
color and a background color.

- **One Unicode scalar value is one cell.** Use characters that are one
  column wide in a monospace font. Wide characters (most CJK, emoji) and
  combining marks are not supported in version 1. The reader rejects
  combining marks and characters with East Asian width "W" or "F".
- **Tabs** in art are expanded to spaces, with tab stops every 8 columns.
  Writers never emit tabs. Other control characters are an error.
- **Braille patterns** (`U+2800`–`U+28FF`) are drawn as a 2×4 grid of square
  dots that fill the cell, so neighbouring cells join without gaps.
- A space is an empty cell: only its background is drawn.
- **Palette**: `palette` maps a one-character key to a color:

  ```toml
  [palette]
  r = "#ff4400"
  y = "#ffd000"
  1 = "#202020"
  ```

  Keys are a single character that is allowed in a cell (section 3) and is
  not a space or `.`. Anything else is an error. Keys that need it are
  quoted, as TOML requires: `"#" = "#ff0000"`. At most 4,096 entries.
- **Color layers**: a frame may be followed by an `@fg` block and/or an `@bg`
  block (in that order). Each is a grid of palette keys laid over the frame's
  art, row by row and column by column:
  - a space or `.` means "default" (`fg` or `bg` from the header)
  - any other character must be a palette key; an unknown key is an error
  - missing cells are default. A layer may also be longer or wider than the
    art (for example a colored background behind spaces); the frame then
    grows to fit it (section 9).

## 4. Body of a `static` wallpaper

The art, then optional color layers:

```text
...art rows...
@fg
...palette keys...
@bg
...palette keys...
```

- The art starts on the first line of the body. Rows are taken verbatim,
  including leading and trailing spaces.
- Trailing empty lines at the end of the art (before `@fg`, `@bg` or the end
  of the file) are removed. To keep empty rows at the bottom, put a single
  space on the last one.
- `@frame` is not allowed in a static body.

## 5. Body of a `frames` wallpaper

Each frame starts with a line that is exactly `@frame`, followed by its art
and optional `@fg` / `@bg` layers, exactly like a static body:

```text
@frame
...art...
@fg
...palette keys...
@frame
...art...
```

- Lines before the first `@frame` must be empty.
- At least 1 frame, at most 10,000.
- A frames wallpaper may not use `"keyboard"` input (only scripts can).
- Frames are played in order and loop, each shown for `1 / fps` seconds.

## 6. Body of a `script` wallpaper

```text
@wasm
AGFzbQEAAAAB...           ← base64
...
@source Cargo.toml
[package]
...
@source src/lib.rs
use asciimural_sdk::*;
...
```

- `@wasm` must come first. Its content is the compiled WebAssembly module in
  standard base64 (RFC 4648 alphabet, `=` padding). Line breaks and spaces
  inside it are ignored. Writers wrap it at 76 characters.
- After it, zero or more `@source <path>` sections carry the script's source,
  so people can read or modify it. `<path>` is a relative path with `/`
  separators, no `.` or `..` parts, no `\` and no leading `/`. Each path
  appears at most once. The text runs until the next `@source` line or the
  end of the file and is kept verbatim, every line ending with a newline
  (a missing final newline is added). The player never compiles or runs the
  source; it is for people. `asciimural build` writes it unless told not to.
- `abi` is required in the header for scripts.
- The module must be valid WebAssembly and may import only the host API for
  its [ABI version](script-abi.md) (ABI 1 has no imports). The loader
  checks this before running anything; see `docs/adr/0009-script-sandbox.md`.

## 7. Body of a `shader` wallpaper

```text
@wgsl
fn cell(c: Cell) -> Out {
    ...
}
```

- `@wgsl` must be the first non-empty line of the body. Everything after it
  is WGSL source, kept verbatim, to the end of the file. There are no other
  sections: the source is both what runs and what people read.
- `abi` is required in the header. The source must follow the
  [shader API](shader-api.md) of that version; the loader validates it
  before any GPU or CPU runs it. At most 256 KiB of source.
- A source line that reads as a marker (section 8) is escaped like art. WGSL
  attributes such as `@compute` are not marker words, so in practice this
  never happens.

## 8. Markers and escaping

A body line is a **marker** if it is exactly one of:

`@frame` · `@fg` · `@bg` · `@wasm` · `@source <path>` · `@wgsl`

(trailing spaces and tabs allowed). Markers are only valid where the sections
above allow them; a marker in the wrong place is an error.

To write an art or source line that would otherwise be read as a marker, add
one more `@` in front: a line made of two or more `@` followed by a marker
word (for example `@@frame` or `@@@source x`) is a normal line with its first
`@` removed. Nothing else is escaped, so art like `@@@@%%##` is read as is.

## 9. Size and layout

- A frame's **width** is its longest row in cells, counting its color
  layers; its **height** is its number of rows, again counting the layers.
  All frames of a wallpaper are padded with empty cells (on the right and
  bottom) to the largest width and height among them.
- If the header has `size = [cols, rows]`, every frame is padded to that size
  instead. Art larger than `size` is an error. `size` keeps trailing empty
  rows and columns that the writer leaves out of the text.
- An empty picture is one empty cell.
- Limits: width and height at most 4,096 cells each; a WebAssembly module at
  most 16 MiB after decoding; the whole file at most 64 MiB.
- How the grid is placed on a screen is a user setting, not part of the
  file. For `static` and `frames`, the character size is scaled so the art
  either covers the screen (**fill**, the edges may be cropped) or is fully
  visible (**fit**). The art is always centered, and space outside it is
  painted with the header's `bg`.
- Scripts and shaders have no fixed size: they draw a grid that covers the
  screen at the user's character size.

## 10. Writing

`asciimural-core` writes files in one canonical form, so a file read and
written again is unchanged:

- LF line endings, a final newline.
- Header keys in the order of the table in section 2; `palette` and then
  `params` last as `[palette]` and `[params]` tables, each after an empty
  line, with one `params` entry per line as an inline table. Optional keys are written only when
  set.
- `size` is always written for `static` and `frames`.
- Art rows with trailing spaces removed (`size` keeps the grid size), and
  trailing empty rows left out.
- Color layers only when they contain a non-default cell, using spaces for
  default cells, with trailing spaces removed. Spaces in the art always get
  a default foreground.
- The palette holds exactly the colors used, sorted by key. Keys from the
  file that was read are kept; new colors get the first free key from
  `a`–`z`, `A`–`Z`, `0`–`9`, then punctuation, then other letters.
- Lines that would read as markers are escaped (section 8).

## 11. Errors

The reader reports the line number and a plain-English reason, for example
`fire.asc: line 14: palette key "q" is not defined`. A broken file never stops the
daemon: it shows the error wallpaper instead.

## 12. Examples

### A static wallpaper

```text
asciimural 1
kind = "static"
name = "Moon"
author = "auuruum"
accent = "#e8d9a8"

[palette]
m = "#e8d9a8"
---
    _..._
  .:::::::.
 :::::::::::
 :::::::::::
 `:::::::::'
   `':::''
@fg
    mmmmm
  mmmmmmmmm
 mmmmmmmmmmm
 mmmmmmmmmmm
 mmmmmmmmmmm
   mmmmmmm
```

### A frames wallpaper

```text
asciimural 1
kind = "frames"
name = "Blink"
fps = 2
input = ["mouse"]
---
@frame
 (o) (o)
@frame
 (-) (-)
```

### A script wallpaper

```text
asciimural 1
kind = "script"
name = "Planet"
author = "auuruum"
accent = "#4fa3ff"
fps = 30
input = ["mouse"]
abi = 1
---
@wasm
AGFzbQEAAAAB...
@source Cargo.toml
[package]
name = "planet"
...
@source src/lib.rs
...
```

### A shader wallpaper

```text
asciimural 1
kind = "shader"
name = "Rain"
fps = 30
abi = 1
ramps = { rain = " .:|" }

[params]
density = { type = "number", default = 0.3, min = 0.05, max = 1.0, label = "Density" }
---
@wgsl
fn cell(c: Cell) -> Out {
    let speed = 8.0 + 10.0 * hash(i32(c.col), 0, c.seed);
    let y = fract((c.pos.y - c.time * speed) / c.size.y + hash(i32(c.col), 1, c.seed));
    let v = (1.0 - smoothstep(0.0, params.density, y)) * step(0.5, hash(i32(c.col), 2, c.seed));
    return draw(ramp_rain(v), mix(rgb(0x0d1a2b), rgb(0x8fb8ff), v), rgb(0x04060b));
}
```
