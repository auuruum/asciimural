# 27. Test packages in Actions, not releases

- Status: accepted; supersedes [0019](0019-not-now.md)
- Date: 2026-12-14

## Context

A successful build cannot verify desktop integration. The owner needs to
exercise the same revision on another computer without installing Rust.
Installation, upgrade and removal also need testing before a public release.

## Decision

Use GitHub Actions artifacts for pull requests, pushes to `main` and manual
runs. Retain them for 14 days and identify the tested commit. Provide Linux
x64 and macOS Intel and Apple Silicon archives, plus a Windows x64 portable
archive and per-user test installer. Include SHA-256 checksums.

These are unsigned test builds, not a release channel. No GitHub Releases,
version tags, crates.io publication, automatic updates or signing credentials
in CI. Keep all crates unpublished.

## Consequences

The Windows installer and portable archive use the same executable but
separate profiles. Test both. A checksum detects damaged files; it does not
make an untrusted pull request safe. Keep CI results separate from native
desktop testing and document which systems still need verification.
