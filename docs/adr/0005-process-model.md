# 5. Process model: daemon plus clients over local IPC

- Status: accepted
- Date: 2026-12-09

## Context

The wallpaper has to run all the time, but the app is opened only now and
then. Closing the app must never stop the wallpaper.

## Decision

- The daemon owns the wallpaper. The app and the CLI are clients.
- They talk over local IPC: a Unix socket on Linux and macOS, a named pipe on
  Windows (the `interprocess` crate fits).
- Messages are JSON, one object per line, and carry a protocol version.

## Consequences

- The app and CLI must handle "daemon not running" gracefully (and offer to
  start it).
- JSON lines are easy to debug with `socat` and stable across versions.
- The protocol lives in its own crate, `ipc`, shared by all three.
