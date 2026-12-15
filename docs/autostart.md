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

## Windows and macOS

The HKCU Run key and a LaunchAgent arrive with those backends, after the
first version.
