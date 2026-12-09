# 7. One wallpaper format: .asc

- Status: accepted
- Date: 2026-12-09

## Context

Wallpapers come in three kinds (static, frame animations, scripts). Several
file formats would split the library, the importer and the tooling.

## Decision

One text file per wallpaper, `.asc`: a magic line `asciimural 1`, a TOML
header up to `---` (`kind`, `name`, `author`, `accent`, `fps`, `input`,
palette), then a body per kind: one frame, frames separated by marker lines,
or a base64 WASM module plus optional source. The full specification is
`docs/asc-format.md`, written before the parser.

## Consequences

- Sharing a wallpaper is sharing one file. Scripts can carry their source.
- The UI takes its accent color from the header.
- Format changes bump the version on the magic line.
