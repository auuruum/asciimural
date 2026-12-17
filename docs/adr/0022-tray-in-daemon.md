# 22. The tray icon lives in the daemon

- Status: accepted; Windows backend amended by [0036](0036-windows-tray.md)
- Date: 2026-12-10
- Amends: [0014](0014-autostart-tray.md)

## Context

ADR 0014 asks for an optional tray icon with Pause, Next and Open settings,
but not which process shows it. The app is opened now and then; the daemon
runs all the time.

## Decision

- The daemon shows the tray icon, so it stays while the app is closed.
- The setting is `[system] tray` in `config.toml` (default `true`), so it
  changes live like every other setting.
- Linux: StatusNotifierItem via `ksni` on its own thread. Pause, Resume and
  Next go through the daemon's own IPC socket, the same path as the CLI.
  "Open asciimural" starts the app.
- Windows and macOS log "not supported yet" until those backends arrive.

## Consequences

- The daemon gains a D-Bus connection on Linux while the tray is on. Turning
  it off closes the connection.
- Desktops without a StatusNotifier host still show nothing.
