# Contributing

Thanks for helping. Please read [`AGENTS.md`](AGENTS.md) too: its rules apply
to humans as well.

## Setup

1. Install Rust with [rustup](https://rustup.rs). The pinned version in
   `rust-toolchain.toml` is installed automatically the first time you run
   `cargo`.
2. Clone and build:

   ```sh
   git clone https://github.com/auuruum/asciimural
   cd asciimural
   cargo build
   ```

## Before you push

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build -p asciimural-sdk --target wasm32-unknown-unknown
```

Every change must keep Linux, Windows and macOS building. CI checks all three.

## Workflow

1. Branch from an up-to-date `main`: `feat/…`, `fix/…`, `docs/…` or `ci/…`.
2. Commit with [conventional commits](https://www.conventionalcommits.org):
   `feat(wayland): handle output hotplug`, `fix(core): …`, `docs: …`.
3. Open a pull request and fill in the template.
4. The owner reviews and merges. Nobody else merges.

## Golden images and UI snapshots

Rendering is tested by comparing pictures:

- Wallpaper goldens: fixed frames of built-in wallpapers rendered with the CPU
  renderer, stored as PNG files next to the tests.
- UI snapshots: each app screen rendered with `egui_kittest` at 1280×800.

If you change how something looks **on purpose**, regenerate the pictures in
the same pull request and say why in the description:

```sh
ASCIIMURAL_UPDATE_GOLDENS=1 cargo test -p asciimural-render-cpu --test golden
```

Wallpaper goldens live in `crates/render-cpu/tests/golden/`. When a golden
test fails, it prints the path of the actual image and of a diff image
(changed pixels in magenta) so you can look before deciding. Never update
goldens just to make a failing test pass.

## Example wallpapers

`examples/moon.asc`, `fire.asc` and `donut.asc` are generated:

```sh
cargo run -p asciimural-core --example gen-examples            # regenerate
cargo run -p asciimural-core --example gen-examples -- --check # CI check
```

Change the generator (`crates/core/examples/gen-examples.rs`), not the files,
then regenerate the goldens too.

## Reporting platform results

Run the checklist for your desktop in [`docs/platforms.md`](docs/platforms.md)
and open a **Platform report** issue. Reports of things that work are as
useful as reports of things that don't, especially for macOS, X11 and
Windows 11.

## Design

UI work follows [`docs/design.md`](docs/design.md). If you think the design
is wrong, change that file in your pull request and explain why.
