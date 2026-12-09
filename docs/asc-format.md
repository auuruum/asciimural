# The `.asc` wallpaper format, version 1

Every asciimural wallpaper is one `.asc` file: a plain-text file holding a
small header and a body. There are three kinds:

- `static`: one picture.
- `frames`: an animation made of pictures played in a loop.
- `script`: a program (Rust compiled to WebAssembly) that computes every frame.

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
   [TOML 1.0](https://toml.io/en/v1.0.0) document. A file without a `---`
   line is invalid.
4. **Body**: everything after the `---` line. What it contains depends on
   `kind` (sections 4 to 6).

## 2. Header

| key | type | required | default | meaning |
|---|---|---|---|---|
| `kind` | string | yes | | `"static"`, `"frames"` or `"script"` |
| `name` | string | yes | | display name, 1 to 64 characters |
| `author` | string | no | none | who made it |
| `description` | string | no | none | one or two sentences for the app |
| `accent` | color | no | dominant foreground color | the app's accent color while this wallpaper is selected |
| `fps` | number | no | `static`: none, `frames`: 10, `script`: 30 | frames per second, greater than 0 and at most 240 |
| `input` | array of strings | no | `[]` | what it reacts to: `"mouse"`, `"keyboard"` |
| `fg` | color | no | `"#d8d8d8"` | default foreground (character) color |
| `bg` | color | no | `"#000000"` | default background color, also used outside the art |
| `palette` | table | no | `{}` | color keys for per-cell colors, see section 3 |
| `abi` | integer | `script` only | | host API version the script was built for, currently `1` |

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
  - Unknown values are an error.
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
- A space is an empty cell: only its background is drawn.
- **Palette**: `palette` maps a one-character key to a color:

  ```toml
  [palette]
  r = "#ff4400"
  y = "#ffd000"
  1 = "#202020"
  ```

  Keys are a single character other than a space or `.`. A key that is
  longer, or one of those two, is an error.
- **Color layers**: a frame may be followed by an `@fg` block and/or an `@bg`
  block (in that order). Each is a grid of palette keys laid over the frame's
  art, row by row and column by column:
  - a space or `.` means "default" (`fg` or `bg` from the header)
  - any other character must be a palette key; an unknown key is an error
  - a layer may have fewer rows or shorter rows than the art; missing cells
    are default. More rows, or a row longer than the frame's width, is an
    error.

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
  separators, no `..` and no leading `/`. The text runs until the next
  `@source` line or the end of the file and is kept verbatim (minus the
  final newline). The player never compiles or runs the source; it is for
  people. `asciimural build` writes it unless told not to.
- `abi` is required in the header for scripts.
- The module must be valid WebAssembly and may import only the host API for
  its `abi` version (documented with the sdk in milestone 3). The loader
  checks this before running anything; see `docs/adr/0009-script-sandbox.md`.

## 7. Markers and escaping

A body line is a **marker** if it is exactly one of:

`@frame` · `@fg` · `@bg` · `@wasm` · `@source <path>`

(trailing spaces and tabs allowed). Markers are only valid where the sections
above allow them; a marker in the wrong place is an error.

To write an art or source line that would otherwise be read as a marker, add
one more `@` in front: a line made of two or more `@` followed by a marker
word (for example `@@frame` or `@@@source x`) is a normal line with its first
`@` removed. Nothing else is escaped, so art like `@@@@%%##` is read as is.

## 8. Size and layout

- A frame's **width** is its longest row in cells; its **height** is its
  number of rows. All frames of a `frames` wallpaper are padded with empty
  cells (on the right and bottom) to the largest width and height among them.
- Limits: width and height at most 4,096 cells each; a WebAssembly module at
  most 16 MiB after decoding; the whole file at most 64 MiB.
- How the grid is placed on a screen (fill or fit, character size, centering)
  is a user setting, not part of the file. Space outside the art is painted
  with the header's `bg`.
- Scripts have no fixed size: they draw a grid as big as the screen.

## 9. Writing

`asciimural-core` writes files in one canonical form, so a file read and
written again is unchanged:

- LF line endings, a final newline.
- Header keys in the order of the table in section 2; `palette` last as a
  `[palette]` table; keys with default values left out.
- Art rows with trailing spaces removed (they are implied).
- Color layers only when they contain a non-default cell, with trailing
  spaces and `.` removed.

## 10. Errors

The reader reports the line number and a plain-English reason, for example
`fire.asc:14: palette key "q" is not defined`. A broken file never stops the
daemon: it shows the error wallpaper instead.

## 11. Examples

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
