# AGENTS.md

Rules for every agent (and human) working in this repo. `CLAUDE.md` is a
symlink to this file. Keep it true: if you learn something every future agent
needs, add it here in the same pull request.

## Mission

asciimural draws live ASCII-art wallpapers (static, frame animations, or Rust
scripts compiled to WASM) on every monitor, reacting to the mouse. One binary,
`asciimural`, is three things: the background daemon that owns the wallpaper,
a polished egui app that manages it, and a CLI. Performance comes first.

## Platforms

- Tier 1 (live animation + mouse): Hyprland, sway, niri, KDE Plasma (Wayland),
  COSMIC (all via `wlr-layer-shell`), X11 (EWMH), Windows 10 (1809+) and 11,
  macOS 13+.
- Tier 2: GNOME 45+ (image fallback, about 1 fps).
- Details and test checklists: `docs/platforms.md`.
- **Every change must keep Linux, Windows and macOS building.** Platform code
  that does not exist yet is a stub that returns a clear "not supported yet"
  error, never a panic and never a missing module.
- Check other targets locally with
  `cargo clippy --all-targets --target x86_64-pc-windows-msvc` and
  `--target aarch64-apple-darwin` (needs `rustup target add`).

## Crates (`crates/`)

| crate | role |
|---|---|
| `core` | grid, cells, `.asc` format, layout, effects (pure, no I/O) |
| `render-cpu` | CPU renderer (fontdue) |
| `render-gpu` | GPU renderer (wgpu) |
| `script` | wasmtime host and sandbox |
| `sdk` | what script authors depend on; must build for `wasm32-unknown-unknown` |
| `ipc` | daemon ↔ app/CLI messages (versioned JSON lines) |
| `platform` | one module per desktop backend, behind `cfg` |
| `daemon` | the background process |
| `ui` | the egui app |
| `cli` | argument parsing and commands |
| `asciimural` | the binary; only calls `asciimural_cli::main()` |

Package names are `asciimural-<dir>`. Shared dependency versions live in the
root `Cargo.toml` under `[workspace.dependencies]`.

## Build and test

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build -p asciimural-sdk --target wasm32-unknown-unknown
```

Run the first three before every push. The toolchain is pinned in
`rust-toolchain.toml`; don't change it in an unrelated pull request.

## Git workflow

- Never commit to `main`. Branch from up-to-date `main`: `feat/…`, `fix/…`,
  `docs/…`, `ci/…`, then open a pull request.
- **Only the owner merges. Agents never merge**, never force-push `main`, and
  never change repository settings.
- Conventional commits: `feat(wayland): …`, `fix(core): …`, `docs: …`,
  `ci: …`. The changelog will be generated from them.
- After opening a milestone's pull request, stop and tell the owner what to
  test and how. Start the next milestone only after they say it's merged.

## Picture tests

- Golden-image tests render fixed frames of built-in wallpapers with the CPU
  renderer and compare them with committed PNGs.
- Each UI screen has an `egui_kittest` snapshot test at 1280×800.
- Intentional visual changes update the goldens in the same pull request, and
  the description says why. Never update goldens just to make a test pass.

## Rules

- **Follow `docs/design.md`. Never ship default egui looks.** If the design
  is wrong or missing something, change `docs/design.md` first in the same
  pull request and say why.
- **Keyboard input stays off by default and focus-gated**: only when the
  wallpaper declares `keyboard`, the user enabled it globally and for that
  wallpaper, and the bare desktop has focus. Keys typed in other apps are
  never read.
- Scripts run sandboxed (no WASI, host API only, memory and time limits). A bad
  script is replaced by an error wallpaper; the daemon never crashes.
- **Never take screenshots of the user's screen.** Render offscreen instead
  (`asciimural render`, `egui_kittest`). Keep test windows and test
  wallpapers short-lived.
- **Look up current APIs, don't trust memory.** egui, wgpu, wasmtime and
  smithay-client-toolkit change often: read docs.rs or the crate source in
  `~/.cargo/registry`. Same for protocols and OS behavior. Hyprland 0.57 uses
  a Lua config; check its docs before writing any Hyprland snippet.
- `wasmtime::Error` does not convert into `anyhow::Error` with `?`; use
  `wasmtime::Result` at that boundary.
- When something can't be done as specified, stop and ask the owner. Never
  quietly ship a smaller version.
- No web technology in the product (no browser engine, no JS).

## Where things are

- Decisions: `docs/adr/` (one ADR per decision; add one when a decision
  changes).
- Architecture: `ARCHITECTURE.md`. Wallpaper format: `docs/asc-format.md`.
- Design: `docs/design.md` and `docs/design/mockups/`.
- Platforms: `docs/platforms.md`. Plan: `docs/roadmap.md`.
