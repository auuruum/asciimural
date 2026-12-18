# Starting asciimural at login

Run **one** of these, not several. A second daemon cannot take over the
same desktop.

## The app's switch

Settings → System → "Start at login" does this for you on Linux:

- When your session runs `graphical-session.target` (KDE Plasma, COSMIC,
  uwsm), it writes the systemd user unit below with the path of the running
  binary, then runs `systemctl --user enable asciimural.service`.
- Otherwise it writes the XDG autostart entry below.
- Turning it off disables the unit and removes the entry. It doesn't stop a
  running daemon.

Hyprland without uwsm reads neither; the switch says so. Use the Lua snippet
below instead. The app's "Start" button starts the daemon from
the same executable, with the same profile and runtime override as the app.
This does not change login settings. A portable copy cannot enable Start at
login.

The examples assume `cargo install --path crates/asciimural`, which puts the
binary in `~/.cargo/bin`.

## Hyprland

Hyprland 0.57 reads only the Lua config, `~/.config/hypr/hyprland.lua`.
Autostart goes in the `hyprland.start` event, which runs once per session,
not on every config reload
([Hyprland wiki: Autostart](https://wiki.hypr.land/configuring/core/autostart/)):

```lua
hl.on("hyprland.start", function()
    hl.exec_cmd("~/.cargo/bin/asciimural daemon")
end)
```

If you already have a `hyprland.start` handler, add the `hl.exec_cmd` line to
it. Check the file with `Hyprland --verify-config`.

If you start Hyprland through uwsm, the systemd unit below works too, since
uwsm starts `graphical-session.target`.

## systemd user unit (KDE Plasma, COSMIC, uwsm sessions)

```sh
mkdir -p ~/.config/systemd/user
cp dist/linux/asciimural.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now asciimural.service
```

The unit starts with `graphical-session.target`, restarts the daemon if it
fails (except when another profile owns the desktop), and logs to the
journal (`journalctl --user -u asciimural`). It needs a session that starts `graphical-session.target` and passes
`WAYLAND_DISPLAY` to systemd; KDE Plasma, COSMIC and uwsm do both. Edit
`ExecStart` if your binary isn't in `~/.cargo/bin`.

## XDG autostart (any desktop that follows the spec)

```sh
mkdir -p ~/.config/autostart
cp dist/linux/asciimural.desktop ~/.config/autostart/
```

This runs `asciimural daemon` from your `PATH` at login, so `~/.cargo/bin`
must be on the `PATH` of your session.

## Other wallpaper tools

Turn off the other wallpaper tool first; see "Other wallpaper tools" in
`docs/platforms.md`.

## Windows

Settings → System → "Start at login" is opt-in and per-user; it needs no
administrator rights. The shared login integration uses only the `asciimural`
REG_SZ value in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`:

```text
"C:\Users\Zoë\My Apps\asciimural.exe" daemon --login
```

This starts only this installed copy's daemon, never the manager. `--login`
releases a console allocated only for this process on older Windows, without
hiding a shell's console. Windows 11 24H2+ honors the executable's detached
console manifest; older Windows may briefly flash a console before detaching.
Ordinary `daemon` from a terminal retains its console and synchronous behavior.
The existing profile endpoint and desktop reservation prevent a second daemon
from taking over. Changing the switch never starts or stops playback.

Settings reads the system entry, not a preference in `config.toml`. Repeated
enable does not add another registration. Disable removes only the exact owned
daemon command for this executable. A foreign, malformed or stale entry is left
untouched with an explanation: use that copy to disable it, or inspect the
single Run value manually before removing a stale registration. Portable copies
cannot read or change the installed login entry.

Windows limits Run commands to 260 UTF-16 code units; an overlong command is
rejected rather than truncated. Windows may delay startup and does not run
these entries in Safe Mode. Windows Startup Apps/Task Manager can disable the
entry. The adapter reads (never rewrites) the matching `StartupApproved\Run`
value and reports disabled or unrecognized approval data instead of claiming
startup is on. This Explorer data format is not a guaranteed Win32 contract;
unknown values fail closed and need native verification on each Windows version.
Enable the app in Windows Settings → Apps → Startup if Windows has disabled it.
System policy may also prevent execution; registration is not proof of a
successful sign-in launch. See `docs/testing/windows-login.md`.

The platform login API owns the command format and value name for Settings,
the tray's **Start with Windows** item and the
[per-user installer](testing/windows-installer.md). Changing one changes the
state shown by the others; quitting from the tray leaves startup alone.
Setup leaves login off by default. Uninstall preserves pre-existing entries
and never removes another copy's command or the whole Run key.

## macOS

The LaunchAgent remains not supported yet, as before this Windows ticket.
