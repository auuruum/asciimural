# 3. Language: Rust stable, edition 2024

- Status: accepted
- Date: 2026-12-09

## Context

Performance comes first, and the proof of concept was already Rust. Every
library we need (Wayland, wgpu, wasmtime, egui) is available in Rust.

## Decision

Rust stable, edition 2024. The exact version is pinned in
`rust-toolchain.toml`, so local builds and CI use the same compiler.

## Consequences

- Updating Rust is its own pull request that bumps `rust-toolchain.toml`.
- `rust-version` in `Cargo.toml` follows the pinned toolchain.
