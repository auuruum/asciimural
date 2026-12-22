# AGENTS.md

Rules for every agent (and human) working in this repo. `CLAUDE.md` is a
symlink to this file. Keep it true: if you learn something every future agent
needs, add it here in the same pull request.

## Mission

asciimural draws live ASCII-art wallpapers (static, frame animations, WGSL
shaders or Rust scripts compiled to WASM) on every monitor, reacting to the mouse. One binary,
`asciimural`, is three things: the background daemon that owns the wallpaper,
a polished egui app that manages it, and a CLI. Performance comes first.

## Platforms

- Tier 1 (live animation + mouse): Hyprland, sway, niri, KDE Plasma (Wayland),
  COSMIC (all via `wlr-layer-shell`), X11 (EWMH), Windows 10 (1809+) and 11,
  macOS 13+.
- Tier 2: GNOME 45+ (image fallback, about 1 fps).
- Details and test checklists: `docs/platforms.md`.
- **Design, implement and test each new feature for Linux, Windows and
  macOS in the same change.** Keep all three building. Share behavior in
  portable code and isolate native APIs behind platform interfaces.
- Consider native Wayland and X11 separately. For rendering and performance
  changes, account for Vulkan, DirectX 12, Metal and the CPU fallback.
- Existing unfinished backends are tracked in `docs/roadmap.md`. Design
  shared features for them now; keep their entry points returning a clear
  "not supported yet" error. Ask the owner before introducing any new gap.
- "Unsupported" means the OS or compositor offers no way to do it, not
  that the implementation is difficult or untested. Explain limitations,
  permissions and required setup in the UI and documentation.
- Run shared tests on all three OSes in CI and native tests on the relevant
  OS. Report build, automated test and real desktop results separately.
  List remaining checks per unverified target; never claim desktop support
  from compilation alone. Add regression tests for reproducible crashes.
- Check other targets locally with
  `cargo clippy --all-targets --target x86_64-pc-windows-msvc` and
  `--target aarch64-apple-darwin` (needs `rustup target add`).

## Crates (`crates/`)

| crate | role |
|---|---|
| `core` | grid, cells, `.asc` format, layout, effects (pure: no I/O, no clocks) |
| `render-cpu` | CPU renderer (fontdue) |
| `render-gpu` | GPU renderer (wgpu) |
| `shader` | WGSL prelude, naga validation, compute kernels and readback |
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
cargo run -p asciimural-core --example gen-examples -- --check
```

Run the first three before every push. The toolchain is pinned in
`rust-toolchain.toml`; don't change it in an unrelated pull request.

## Git workflow

- Never commit to `main`. Branch from up-to-date `main`: `feat/…`, `fix/…`,
  `docs/…`, `ci/…`, then open a pull request.
- **Only the owner merges into `main`.** Agents may merge only between a
  milestone integration branch and its own ticket branches (ADR 0026).
  Never merge PRs, force-push `main` or change repository settings.
- Conventional commits: `feat(wayland): …`, `fix(core): …`, `docs: …`,
  `ci: …`. The changelog will be generated from them.
- After opening a milestone's pull request, stop and tell the owner what to
  test and how. Start the next milestone only after they say it's merged.

## Agent skills

### Issue tracker

For specs, tickets and dependencies, use GitHub Issues and native sub-issues.
See `docs/agents/issue-tracker.md`.

### Triage labels

For triage and ticket readiness, use the standard labels in
`docs/agents/triage-labels.md`.

### Domain docs

Before exploring a feature, read `docs/agents/domain.md` for the shared
vocabulary and ADR conventions.

## Picture tests

- Golden-image tests render fixed frames of built-in wallpapers with the CPU
  renderer and compare them with committed PNGs.
- Each UI screen has an `egui_kittest` snapshot test at 1280×800.
- Intentional visual changes update the goldens in the same pull request, and
  the description says why. Never update goldens just to make a test pass.
- Regenerate wallpaper goldens with
  `ASCIIMURAL_UPDATE_GOLDENS=1 cargo test -p asciimural-render-cpu --test golden`.
  Look at the images you render (`asciimural render`, the goldens), never at
  the user's screen.
- UI snapshots live in `crates/ui/tests/snapshots/`. Regenerate them with
  `UPDATE_SNAPSHOTS=1 cargo test -p asciimural-ui --test screens`, then
  look at every changed PNG. They run the app through `eframe::App` with a
  fixed daemon state (`Remote::fixed`) and frozen previews (`Clock::Frozen`).
- `examples/*.asc` are generated by
  `cargo run -p asciimural-core --example gen-examples`; edit the generator,
  not the files.

## Rules

- **Follow `docs/design.md`. Never ship default egui looks.** If the design
  is wrong or missing something, change `docs/design.md` first in the same
  pull request and say why.
- **Keyboard input stays off by default and focus-gated**: only when the
  wallpaper declares `keyboard`, the user enabled it globally and for that
  wallpaper, and the bare desktop has focus. Keys typed in other apps are
  never read. Windows does not acquire wallpaper keystrokes at all. Its mouse
  hook must always call the next hook; keep cross-process accessibility and
  renderer work off the hook thread. See `docs/testing/windows-input.md`.
- Scripts run sandboxed (no WASI, host API only, memory and time limits). A bad
  script is replaced by an error wallpaper; the daemon never crashes.
- **Never take screenshots of the user's screen.** Render offscreen instead
  (`asciimural render`, `egui_kittest`). Keep test windows and test
  wallpapers short-lived.
- **Look up current APIs, don't trust memory.** egui, wgpu, wasmtime and
  smithay-client-toolkit change often: read docs.rs or the crate source in
  `~/.cargo/registry`. Same for protocols and OS behavior. Hyprland 0.57 uses
  a Lua config; check its docs before writing any Hyprland snippet.
- smithay-client-toolkit 0.21 replaced the `delegate_*!` macros with one
  `delegate_dispatch2!`; protocols it doesn't wrap get user-data types that
  implement `Dispatch2` (see the foreign-toplevel code in
  `crates/platform/src/wayland.rs`).
- Try the daemon on a real desktop only briefly, with a scratch config:
  `timeout 10 ./target/release/asciimural daemon --config /path/to/test.toml`.
  Check it with logs (`RUST_LOG=asciimural_daemon=debug` prints fps per
  screen) and `hyprctl layers`, never screenshots. To measure its CPU use,
  find it with `pgrep -x asciimural`; `pgrep -f` also matches `timeout`.
- egui 0.38: `Ui::id` is deprecated, use `Ui::scope_id`; dropped files
  expose `path()`, not a field. Read `~/.cargo/registry` before guessing.
- `wasmtime::Error` does not convert into `anyhow::Error` with `?`; use
  `wasmtime::Result` at that boundary.
- When something can't be done as specified, stop and ask the owner. Never
  quietly ship a smaller version.
- No web technology in the product (no browser engine, no JS).

## Where things are

- Decisions: `docs/adr/` (one ADR per decision; add one when a decision
  changes).
- Architecture: `ARCHITECTURE.md`. Wallpaper format: `docs/asc-format.md`.
  Shader wallpapers: `docs/shader-api.md` (ADR 0024; authoring tools for
  agents: ADR 0025). A format or shader API change updates the skill,
  the gallery and the exam in the same pull request. Refresh embedded copies
  with `ASCIIMURAL_UPDATE_SKILL=1 cargo test -p asciimural-cli skill`.
  Shader picture tests use Mesa lavapipe on Linux; require it with
  `ASCIIMURAL_REQUIRE_GPU_TEST=1 cargo test -p asciimural --test script_goldens`.
- Design: `docs/design.md` and `docs/design/mockups/`.
- Performance: `docs/performance.md` (numbers and how to measure:
  `asciimural-bench`, `crates/bench/live.sh`). Re-measure when you touch a
  hot path, and keep optimizations pixel-identical unless the owner agrees.
- Platforms: `docs/platforms.md`. Settings: `docs/config.md`. Autostart:
  `docs/autostart.md` and `dist/`. Plan: `docs/roadmap.md`.
