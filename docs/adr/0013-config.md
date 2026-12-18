# 13. Config: one TOML file, applied live

- Status: accepted; amended by [0029](0029-portable-profiles.md)
- Date: 2026-12-09

## Context

Settings must survive restarts, be editable by hand and never require
restarting the daemon.

## Decision

- A TOML file in the OS's config folder (via the `directories` crate), for
  example `~/.config/asciimural/config.toml`.
- The daemon watches it and applies changes live.
- The app and CLI change settings through the daemon, which writes the file.

## Consequences

- One writer (the daemon) avoids races between the app, the CLI and the file.
- A broken hand edit is reported and the last good config stays active.
