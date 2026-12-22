# 36. Windows tray: a native notification icon owned by the daemon

- Status: accepted
- Amends: [0014](0014-autostart-tray.md) and [0022](0022-tray-in-daemon.md), Windows only

## Context

The Windows tray must outlive the manager and recover after Explorer restarts.
It must also keep working independently of the wallpaper windows, which can
be lost and recreated by desktop recovery.

## Decision

Use `Shell_NotifyIconW` and a hidden top-level window on a dedicated message
thread. A message-only window would not receive Explorer's `TaskbarCreated`
broadcast. Re-register on that broadcast, with bounded retries when Explorer
is not ready. Follow `[system] tray` without restarting the daemon.

Use the owning profile's manager activation, playback IPC and Quit signal.
Read the shared Windows login state when opening the menu and use the same
owned login entry as Settings. Quit does not write that entry. Portable mode
never registers login startup.

## Consequences

We own the Win32 menu and must check shell behavior on Windows clients. The
icon does not depend on a manager event loop, the wallpaper host, or a new
tray dependency. Linux StatusNotifier behavior and deferred macOS tray support
are unchanged.
