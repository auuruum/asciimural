# 19. Not now: publishing and releases

- Status: superseded by [0027](0027-test-artifacts.md)
- Date: 2026-12-09

## Context

The project is in early development. Release machinery would cost time and
promise stability we don't have.

## Decision

No crates.io publishing, no release workflow, no installers and no version
tags for now. CI only checks (format, lint, tests, wasm build).

## Consequences

- All crates have `publish = false`.
- Users build from source until a later decision changes this.
