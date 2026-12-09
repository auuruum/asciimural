## What and why

<!-- What does this change, and why? Link the issue or roadmap item. -->

## How to test

<!-- Exact commands or steps. Say which desktops you tried it on. -->

## Checklist

- [ ] Branch from up-to-date `main`; title is a conventional commit (`feat(wayland): …`)
- [ ] `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass
- [ ] Linux, Windows and macOS still build (CI is green on all three)
- [ ] UI changes follow `docs/design.md` (no default egui looks)
- [ ] Intentional visual changes update the golden images / snapshots in this PR
- [ ] Docs updated (`AGENTS.md`, `docs/`, ADR if a decision changed)
- [ ] `CHANGELOG.md` updated under "Unreleased" if users would notice
