# 6. Workspace crates

- Status: accepted
- Date: 2026-12-09

## Context

Several parts must be reusable on their own: the format and effects (tests,
`render`, the app previews), the renderers, the script host and the SDK, which
compiles to wasm32.

## Decision

A Cargo workspace under `crates/`:

| crate | role |
|---|---|
| `core` | grid, cells, `.asc` format, layout, effects |
| `render-cpu` | CPU renderer |
| `render-gpu` | GPU renderer |
| `script` | wasmtime host |
| `sdk` | what script authors depend on; compiles to wasm32 |
| `ipc` | daemon ↔ app/CLI messages |
| `platform` | one module per backend, behind `cfg` |
| `daemon` | the background process |
| `ui` | the egui app |
| `cli` | commands |
| `asciimural` | the binary that ties them together |

Every crate compiles on Linux, Windows and macOS. Platform code that isn't
written yet is a stub returning a clear "not supported yet" error.

## Consequences

- CI checks all three OSes on every pull request.
- `core` stays free of I/O and platform code, so it is easy to test.
