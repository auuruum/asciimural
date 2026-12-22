# Settings: `config.toml`

The daemon reads one TOML file and applies changes as soon as you save it,
without a restart. (Decision: `docs/adr/0013-config.md`.)

- **Where:** the OS config folder. On Linux that's
  `~/.config/asciimural/config.toml`. `asciimural daemon --config FILE` uses
  another file, without changing the library or IPC endpoint.
- **Portable:** create an empty file named `portable.flag` beside the binary
  (or keep the one supplied in a portable package). All three roles use
  `data/config.toml` and `data/wallpapers/` beside that binary, regardless of
  the working directory. App and daemon control stay separate from the
  installed profile and from other portable copies. No Start at login or
  system registration is set by portable mode. Stop the copy before adding
  or removing the marker, moving the directory, or replacing the binary.
  See the [native profile checklist](testing/portable-profiles.md).
- **Read-only media:** move the portable copy to a writable folder to start
  wallpaper playback or add library files. Offline reads still use the
  portable library. An unwritable directory is never a reason to use the
  installed profile.
- **First run:** if the file doesn't exist, the daemon writes a commented
  starter file (`crates/core/src/config-starter.toml`) with the defaults.
- **Mistakes:** a broken file is reported in the daemon's log with the file
  and line ("config.toml: line 3: `fps_cap` must be a whole number from 1 to
  240"), and the last good settings stay in use. Unknown settings are warned
  about and ignored, so a file written by a newer version still loads.
- The CLI and the app change settings by asking the daemon, which
  validates and atomically replaces this file. Hand edits keep working. If
  the disk file is broken, correct it before issuing persistent commands;
  the daemon won't overwrite an invalid hand edit.

## Example

```toml
renderer = "auto"
gpu = "auto"

[playback]
pause_behind_fullscreen = true
save_battery = true
fps_cap = 60

[mouse]
mode = "desktop"

[keyboard]
enabled = false
allow = []

[system]
tray = true

[screens.default]
wallpaper = "ouranos"
fit = "fill"
character_size = 12
color = "wallpaper"
background = "wallpaper"
effects = ["glow", "ripple"]

[screens."HDMI-A-1"]
wallpaper = "~/art/tower.asc"
fit = "fit"
```

## `renderer`

Set this at the top of the file, before any `[table]` headers. It applies to
all screens unless overridden under `[screens.default]` or `[screens."NAME"]`.
It can be changed while the daemon is running.

| Value | Meaning |
|---|---|
| `"auto"` (default) | Start shaders on hardware, other wallpapers on the CPU. A screen moves to the GPU once drawing it on the CPU takes more than 2% of one core (dense, fast wallpapers), and back to the CPU after 30 seconds without drawing; the GPU device closes when no screen needs it. If the GPU fails, log why and stay on the CPU; shaders first try it again (see below). |
| `"gpu"` | Require hardware GPU rendering. If it keeps failing, the daemon exits with an error instead of falling back (Windows, or with a [`gpu`](#gpu) other than `auto`: an error wallpaper, see below). |
| `"cpu"` | Use shared-memory buffers. Shaders run on a software adapter; other kinds need no GPU API. |

On Windows, `gpu` presents wallpapers through DirectX 12, or Vulkan when
DirectX 12 can't present on that display, on the hardware [`gpu`](#gpu) allows and
never WARP. A screen whose GPU can't present shows an error wallpaper saying
why and the daemon keeps running; choose `cpu` or `auto` to clear it. `auto`
plays shaders the same way and moves a screen to WARP if its hardware fails;
it tries hardware again when the setting changes or after another kind of
wallpaper. Other wallpapers in `auto` follow the table above on each screen
separately. If the GPU can't take one over, it plays on with the CPU and the
GPU isn't tried again until the setting changes or you pick a shader. `cpu`
never opens a hardware GPU. If no
allowed adapter can run a shader, only that screen shows an error wallpaper
with the reason. `status` and `resources` show the renderer and adapter that
actually run.

When a driver resets or is updated, shaders and screens set to `gpu` keep
their last picture where the desktop allows it and open the GPU again after
half a second, then after three more. If it fails a third time within a
minute, `auto` runs the shader on the software adapter and `gpu` gives the
reason. The software adapter is reopened the same way. Other screens keep
playing. Change `renderer` or `gpu` to start over. See
[ADR 0031](adr/0031-graphics-recovery.md).

`WGPU_BACKEND` (for example `dx12` or `vulkan`) limits which graphics APIs
are tried, for diagnosis. WARP needs `dx12`.

Shaders in `auto` fall back to the same software adapter as `cpu`. Install
Mesa lavapipe on Linux (`vulkan-swrast` on Arch/CachyOS,
`mesa-vulkan-drivers` on Debian/Ubuntu/Fedora, `libvulkan_lvp` on openSUSE).
Windows uses WARP. macOS needs a hardware GPU. `asciimural render` defaults
to software for shaders; use `--adapter gpu` or `--adapter any` to override.

## `gpu`

Which GPU draws when a screen uses one. Set it at the top of the file, or in
the app under Settings → Rendering. It applies to all screens, changes while
the daemon runs, and never decides whether a screen uses a GPU: that is
`renderer`.

| Value | Meaning |
|---|---|
| `"auto"` (default) | Any GPU that works, low-power ones first. |
| `"power-saving"` | Never a discrete GPU while the computer has an integrated one. |
| `"high-performance"` | Never an integrated GPU while the computer has a discrete one. |
| a GPU's name | Only this GPU, for example `"NVIDIA GeForce RTX 4060"`. Case doesn't matter, and what the driver adds in parentheses or after a slash can be left out. |

With a single GPU, the first three all use it. The GPU must be able to
present on the screen and, for shaders, run compute. On Windows two screens
can therefore end up on different GPUs.

A value other than `auto` is never quietly replaced by another GPU. If the
chosen one is missing or can't serve a screen, `renderer = "auto"` draws
there on the CPU (shaders on the software adapter) and `renderer = "gpu"`
shows an error wallpaper. `asciimural status` and Settings give the reason
and name the GPU that each screen really uses. A GPU that comes back is used
again after you change either setting or restart the daemon.

Two identical GPUs have the same name and can't be told apart. Looking for
GPUs can wake a sleeping one for a moment, so it happens only when a screen
needs a GPU.

Previews in the app, imports, `set` and `check` use the same setting.
`--adapter` on the command line overrules it, and `render` ignores it. See
[ADR 0032](adr/0032-gpu-preference.md).

## Shader parameters

```toml
[screens."DP-1"]
wallpaper = "planet"
renderer = "auto"

[params."planet"]
spin = 0.4
palette = "dusk"
```

The key is the exact wallpaper setting, including the path for files.
All screens using that setting share its values. Use the declared number,
boolean, hex color string, or choice string, not the option index. Missing
or invalid values use the header defaults. Customize previews edits before
Apply; Reset to defaults removes overrides for the declared parameters.

## `[playback]`

| Setting | Default | Meaning |
|---|---|---|
| `pause_behind_fullscreen` | `true` | Stop drawing a screen while a fullscreen app covers it. |
| `save_battery` | `true` | Cap playback at 10 fps on battery without raising a lower cap. Windows samples system power every 10 seconds, retaining the last known source on a failed reading. |
| `fps_cap` | `60` | No screen draws faster than this (1–240). It also caps how fast mouse effects redraw. |

## `[mouse]`

| Setting | Default | Meaning |
|---|---|---|
| `mode` | `"desktop"` | `desktop`: react on bare desktop space. `everywhere`: add cursor motion, not clicks or wheel, over apps on Windows and Hyprland; elsewhere it falls back to `desktop`. `off`: no wallpaper mouse input. |

Windows never intercepts Explorer clicks in any mode. Buttons and wheel
require a confirmed bare hit with the desktop in the foreground; uncertain
hits and gestures during focus or display transitions are dropped.

## `[keyboard]`

Keyboard input is off by default. Windows never sends wallpaper keystrokes;
its app leaves these settings unchanged so they can be used on systems that
support them. On supported backends, set `enabled = true` and add
the exact `wallpaper` setting (a path or built-in name, not the name in the
wallpaper's header) to `allow`. The script must declare `"keyboard"` in
its header too:

```toml
[keyboard]
enabled = true
allow = ["~/art/planet.asc"]
```

On Wayland, click the wallpaper itself to give it keyboard focus. Keys stop
going to it as soon as the compositor focuses another app. This requires
layer-shell v4 and a compositor that supports on-demand focus for background
surfaces. It is unavailable when mouse mode is `off`, or on platforms without
a backend that can track wallpaper keyboard focus. Only allow wallpapers you
trust, and remove the entry when you no longer want it to receive keys.

## `[system]`

| Setting | Default | Meaning |
|---|---|---|
| `tray` | `true` | Show a tray icon with Pause/Resume, Next wallpaper, Open asciimural and Quit asciimural (closes the app and stops the daemon). Available on Windows and on Linux desktops with a StatusNotifier tray. On Windows this also enables best-effort wallpaper warnings via the tray; the Screens tab shows the warning even when the tray or Windows notifications are off. |

The daemon owns the icon, so closing the manager leaves it in the tray. On
Windows, primary activation opens or raises the manager. The menu also offers
**Start with Windows**, which reads and changes the same login entry as
Settings, and is unavailable for portable copies. Turning off `tray` removes
the icon without stopping playback. Quit does not change login startup.

On Linux, the tray trusts callers allowed to activate its menu on the session D-Bus.
`ksni` does not restrict menu actions to a particular tray host. If you
don't trust other clients on that bus to choose Quit, turn off `tray`.

"Start at login" is not a setting in this file: the app's switch installs or
removes the autostart entry (see [autostart](autostart.md)).

## `[screens.default]` and `[screens."NAME"]`

`[screens.default]` says what every screen shows. A table named after a
screen's connector (`[screens."DP-1"]`) overrides any of these settings for
that screen; anything it leaves out comes from `[screens.default]`. The
daemon logs each screen's name when it starts ("DP-1: 1920 × 1080").

On Windows, copy the `W-…` name from Screens or `asciimural status` into
`--screen` or the table header. It identifies the Windows monitor device
path, not the current display number, primary role, resolution or model.
Reconnecting through the same port/dock restores the assignment if Windows
reports the same path. A different port, driver or dock can give a monitor
a new path. No attempt is made to guess a match by model. Mirroring uses
one separate key for that combination of monitors. Extending again restores
their individual settings. Disconnecting a screen doesn't erase its table.

A missing or non-unique device path gives a temporary `Unknown-…` label
and a warning. Only defaults apply; per-screen changes are unavailable
until the display can be identified. Reconnect it and check Windows
Display settings.

| Setting | Default | Meaning |
|---|---|---|
| `renderer` | inherited | `auto`, `gpu` or `cpu`, just for this screen. |
| `wallpaper` | `"ouranos"` | A built-in wallpaper (`fire`, `moon`, `donut`, `fire-shader`, `planet`, `earth`, `ouranos`) or the path to an `.asc` file. `~/` means your home folder. |
| `fit` | `"fill"` | Static and frames only: `fill` covers the screen, cropping the edges; `fit` shows the whole picture. |
| `character_size` | `12` | Font size (6–24 px) for a script or shader grid. The grid covers the whole screen; `fit` does not apply. |
| `fps` | the wallpaper's | Playback speed of a frames, script or shader wallpaper (above 0, up to 240). |
| `color` | `"wallpaper"` | `"wallpaper"` keeps the wallpaper's colors; a color such as `"#ededed"` draws every character in it. |
| `background` | `"wallpaper"` | `"wallpaper"` or a color such as `"#0b0d14"`. |
| `effects` | `["glow", "ripple"]` | Any of `"glow"`, `"ripple"` and `"lens"`; `[]` for none. |

A wallpaper that can't be loaded (a missing file, a typo in the name) is
replaced by an error wallpaper that says what went wrong. The daemon watches active `.asc` files. About 200 ms after a save it
loads the replacement and resets shader memory. A parse or compilation
error, or a script that fails as it starts, keeps the last working version;
`status` and Screens explain why. The next valid save shows again. This also
holds when the file's folder is replaced, when a symlink to the file is
pointed elsewhere, and for a file edited while its screen was unplugged: the
screen returns with the current version, or the last working one.

`set` with a path shows that file, so saving it changes the screen. `import`
makes a separate copy: later edits to the original don't change the copy.

A script that crashes while playing, runs too long, or exceeds its memory budget is stopped
on that screen and replaced by an error wallpaper. The other screens keep
drawing. Saving the config starts a new instance.

## Wallpaper library and live commands

`asciimural list` asks the daemon for the built-ins listed above
followed by valid `.asc` files directly inside the OS data directory's
`asciimural/wallpapers` folder (on Linux, `~/.local/share/asciimural/wallpapers`
by default). If the daemon isn't running, `list` reads the same folder
directly. Portable mode instead uses the folder described above. Files are listed by path order, with their wallpaper titles and
paths. Invalid and non-UTF-8 files are skipped with a log warning. The
library scan is limited to 512 `.asc` files.

`asciimural import FILE.asc` and dropping a file onto the app both validate
and copy it into this folder without changing settings. Identical files are
reused; name conflicts get a numbered suffix (`-2`, `-3`, …). The CLI prints
the resulting path. Neither import method needs a daemon.

`asciimural set NAME` accepts a built-in name, a unique library title, or a
path to an `.asc` file anywhere. Use the path to disambiguate a title; built-in
names take precedence. CLI paths are resolved relative to the calling terminal,
not the daemon. If the file can't be loaded, the command fails without changing
settings. The CLI and app import also [check cost](authoring.md) for
shaders and scripts; `set --force` skips the preflight, not the live guard.
`--screen DP-1` changes just one connected screen. Without it, `set`
changes `screens.default.wallpaper` and clears wallpaper overrides but keeps
other screen settings. Disconnected Windows `W-…` assignments are preserved
(including the individual outputs while mirrored). Connector-name overrides
are cleared even when disconnected, as before. `next` uses the
current default wallpaper's selection to cycle through `list` in order, wraps
at the end, and changes all screens. A selection outside the list starts at
the first entry. Files that parse but can't be shown, such as a shader that
doesn't compile, are skipped with a log warning.

`pause` stops drawing on all screens until `resume` or a daemon restart. It
leaves the last shown frame in place and does not change `config.toml`.
The [IPC protocol](ipc.md) also supports reading and replacing settings and
subscribing to updates.

If another profile owns the desktop, the daemon exits with status **3** and
explains the conflict. The app can still browse or import into its own library.
Quit the owner and then start the other profile; there is no takeover.

## Logs

The daemon logs the chosen renderer for each screen and the GPU's name and
backend. Logs go to standard error (the journal under systemd:
`journalctl --user -u asciimural`). `RUST_LOG=asciimural_daemon=debug` adds
the measured frame rate of each screen every 10 seconds.
