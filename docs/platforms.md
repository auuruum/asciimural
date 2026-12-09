# Platforms

How asciimural puts a wallpaper on each desktop, what works where, and how to
test it. Tiers are decided in `docs/adr/0016-platform-tiers.md`.

## Support table

| Desktop | Tier | Backend | Status | Tested by |
|---|---|---|---|---|
| Hyprland | 1 | wlr-layer-shell | planned (milestone 2) | owner (NVIDIA, 3 monitors) |
| sway | 1 | wlr-layer-shell | planned (milestone 2) | needs community testers |
| niri | 1 | wlr-layer-shell | planned (milestone 2) | needs community testers |
| KDE Plasma (Wayland) | 1 | wlr-layer-shell | planned (milestone 2) | owner |
| COSMIC | 1 | wlr-layer-shell | planned (milestone 2) | owner |
| X11 (EWMH window managers) | 1 | desktop window per monitor | after the first version | needs community testers |
| Windows 10 (1809+) | 1 | WorkerW | after the first version | owner |
| Windows 11 | 1 | WorkerW (24H2 changes) | after the first version | needs community testers |
| macOS 13+ | 1 | desktop-level windows | after the first version | needs community testers |
| GNOME 45+ | 2 | image fallback (about 1 fps) | after the first version | owner |

**Tier 1** means live animation at the wallpaper's fps plus mouse effects.
**Tier 2** means a static or slowly updated image.

### Keyboard input by platform

Keyboard input is off by default and only ever reaches a wallpaper while the
bare desktop has focus (`docs/adr/0010-input.md`). Where we can't tell that the
desktop has focus, keyboard input is unavailable.

| Desktop | Keyboard input |
|---|---|
| wlr-layer-shell compositors | yes, `on_demand` focus while enabled |
| X11 | yes, while the desktop window has focus |
| Windows | yes, while the desktop is the foreground window |
| macOS | **no** (focus can't be detected) |
| GNOME | **no** (image fallback) |

## Implementation notes

Every note below is a plan written before any platform code. The **Verified**
column says when it was checked against current docs, source or a real system.
Whoever builds a backend verifies its notes, fixes this file, and records
surprises in an ADR.

### wlr-layer-shell (Hyprland, sway, niri, KDE, COSMIC)

| Note | Verified |
|---|---|
| One `background`-layer surface per output; outputs added and removed at runtime (hotplug) are handled. | not yet (milestone 2) |
| Keyboard interactivity `none`; `on_demand` only while keyboard input is enabled. | not yet (milestone 2) |
| Click-through mouse mode (so desktop widgets below, such as Noctalia, get clicks): set an empty input region. | not yet (milestone 2) |
| Other wallpaper tools also live on the background layer: hyprpaper (Hyprland), cosmic-bg (COSMIC), plasmashell's desktop (KDE). Find out how each compositor stacks surfaces on the same layer; document "stop your other wallpaper tool" or a better fix, and test it. | not yet (milestone 2) |
| Fullscreen detection: Hyprland IPC; elsewhere `wlr-foreign-toplevel-management` or `ext-foreign-toplevel-list`. | not yet (milestone 2) |
| Hyprland 0.57 uses a **Lua config**: `hyprctl dispatch` takes Lua expressions (`hl.exec_cmd(...)`), not the old `exec [rules] cmd` syntax. Check the current Hyprland docs before writing any snippet here. | owner-confirmed; snippets to be checked in milestone 2 |

The `exec-once` autostart instructions for Hyprland are added in milestone 2,
after checking the current Hyprland docs.

### X11

| Note | Verified |
|---|---|
| A `_NET_WM_WINDOW_TYPE_DESKTOP` window per monitor, kept below everything. | not yet |
| Fallback: draw to the root window and set `_XROOTPMAP_ID`. | not yet |
| Mouse (and keyboard, when allowed) via XInput2. | not yet |
| Fullscreen detection: `_NET_WM_STATE_FULLSCREEN` on the windows covering a monitor. | not yet |

### Windows 10 and 11

| Note | Verified |
|---|---|
| WorkerW technique: send message `0x052C` to `Progman`, then parent our window behind the desktop icons. | not yet |
| Windows 11 24H2 changed the desktop window hierarchy. Research how current open-source wallpaper engines handle both versions, and document it here. | not yet |
| Mouse via raw input or a low-level hook, forwarded only while the cursor is over the desktop. | not yet |
| Keyboard only while the desktop is the foreground window. | not yet |
| Fullscreen detection: the foreground window covers a monitor, or `SHQueryUserNotificationState`. | not yet |
| Autostart: the `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` key. Tray: `tray-icon`. | not yet |

### macOS 13+

| Note | Verified |
|---|---|
| One borderless window per screen at the desktop window level, joining all Spaces, ignoring mouse events. | not yet |
| Mouse via a global `NSEvent` monitor. | not yet |
| Keyboard input is unsupported. | not yet |
| Fullscreen detection: `NSWorkspace` and the window list. | not yet |
| Autostart: a LaunchAgent. Tray: `tray-icon`. | not yet |

### GNOME 45+ (tier 2)

| Note | Verified |
|---|---|
| GNOME has no layer-shell. Render frames to an image and set it through `org.gnome.desktop.background` at a low rate (static or about 1 fps). | not yet |
| Measure CPU cost and memory churn of the image fallback before calling it done, and record the numbers here. | not yet |
| A GNOME Shell extension for full live mode is a possible v2. | idea only |

## Test checklists

Copy the checklist for your desktop into a
[platform report](https://github.com/auuruum/asciimural/issues/new?template=platform-report.yml).

### All tier 1 desktops

- [ ] `asciimural daemon` shows the wallpaper on every monitor
- [ ] Unplugging and plugging a monitor adds/removes its wallpaper without a restart
- [ ] The animation runs at the wallpaper's fps (`asciimural status`)
- [ ] Glow follows the mouse over the bare desktop; ripple on click
- [ ] Click-through mode: desktop widgets below still get clicks
- [ ] A fullscreen app pauses drawing on its monitor (CPU drops)
- [ ] On battery, the frame rate drops
- [ ] Editing `config.toml` applies live
- [ ] Autostart works after a re-login
- [ ] Keyboard input: stays off by default; when enabled, works only after clicking the bare desktop, and stops as soon as an app is focused
- [ ] CPU use with a `frames` wallpaper at 30 fps (write the number down)

### Extra for wlr-layer-shell compositors

- [ ] Behavior with the usual wallpaper tool running (hyprpaper, cosmic-bg, plasmashell) matches the docs above
- [ ] Mixed scales and rotated (portrait) monitors look right

### GNOME (tier 2)

- [ ] The image updates at about 1 fps
- [ ] CPU and memory stay flat over 10 minutes (write the numbers down)
