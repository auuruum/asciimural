# 14. Autostart and tray

- Status: accepted; tray amendments: [0022](0022-tray-in-daemon.md),
  [0036](0036-windows-tray.md) (Windows)
- Date: 2026-12-09

## Context

The wallpaper should come back after login, and users like quick controls
without opening the app.

## Decision

- Autostart at login:
  - Linux: a systemd user unit plus an XDG autostart entry; document
    `exec-once` for Hyprland (Lua config in 0.57, check current docs)
  - Windows: the HKCU Run key
  - macOS: a LaunchAgent
- An optional tray icon with Pause, Next and Open settings:
  - Linux: StatusNotifierItem via `ksni`, no GTK
  - Windows and macOS: `tray-icon`

## Consequences

- No GTK dependency on Linux.
- Desktops without a StatusNotifier host simply show no tray icon.
