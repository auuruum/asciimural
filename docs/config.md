# Settings: `config.toml`

The daemon reads one TOML file and applies every change as soon as you save
it. It never restarts. (Decision: `docs/adr/0013-config.md`.)

- **Where:** the OS config folder. On Linux that's
  `~/.config/asciimural/config.toml`. `asciimural daemon --config FILE` uses
  another file.
- **First run:** if the file doesn't exist, the daemon writes a commented
  starter file (`crates/core/src/config-starter.toml`) with the defaults.
- **Mistakes:** a broken file is reported in the daemon's log with the file
  and line ("config.toml: line 3: `fps_cap` must be a whole number from 1 to
  240"), and the last good settings stay in use. Unknown settings are warned
  about and ignored, so a file written by a newer version still loads.
- From milestones 5 and 6 the app and the CLI change settings by asking the
  daemon, which writes this file. Hand edits keep working.

## Example

```toml
[playback]
pause_behind_fullscreen = true
save_battery = true
fps_cap = 60

[mouse]
mode = "desktop"

[screens.default]
wallpaper = "fire"
fit = "fill"
color = "wallpaper"
background = "wallpaper"
effects = ["glow", "ripple"]

[screens."HDMI-A-1"]
wallpaper = "~/art/tower.asc"
fit = "fit"
```

## `[playback]`

| Setting | Default | Meaning |
|---|---|---|
| `pause_behind_fullscreen` | `true` | Stop drawing a screen while a fullscreen app covers it. |
| `save_battery` | `true` | Drop to 10 fps while running on battery. |
| `fps_cap` | `60` | No screen draws faster than this (1–240). It also caps how fast mouse effects redraw. |

## `[mouse]`

| Setting | Default | Meaning |
|---|---|---|
| `mode` | `"desktop"` | `desktop`: effects react while the cursor is over the bare desktop. `everywhere`: also over windows, where the platform allows it (Hyprland; elsewhere it acts like `desktop`). `off`: ignore the mouse; clicks pass through to desktop widgets below. |

## `[screens.default]` and `[screens."NAME"]`

`[screens.default]` says what every screen shows. A table named after a
screen's connector (`[screens."DP-1"]`) overrides any of these settings for
that screen; anything it leaves out comes from `[screens.default]`. The
daemon logs each screen's name when it starts ("DP-1: 1920 × 1080").

| Setting | Default | Meaning |
|---|---|---|
| `wallpaper` | `"fire"` | A built-in wallpaper (`fire`, `moon`, `donut`) or the path to an `.asc` file. `~/` means your home folder. |
| `fit` | `"fill"` | `fill`: cover the whole screen, cropping the edges. `fit`: show the whole picture, with borders. |
| `fps` | the wallpaper's | Playback speed of a `frames` wallpaper, in frames per second (above 0, up to 240). |
| `color` | `"wallpaper"` | `"wallpaper"` keeps the wallpaper's colors; a color such as `"#ededed"` draws every character in it. |
| `background` | `"wallpaper"` | `"wallpaper"` or a color such as `"#0b0d14"`. |
| `effects` | `["glow", "ripple"]` | Any of `"glow"`, `"ripple"` and `"lens"`; `[]` for none. |

A wallpaper that can't be loaded (a missing file, a typo in the name) is
replaced by an error wallpaper that says what went wrong. Saving the config
file also re-reads every wallpaper file, so after editing an `.asc` file,
save `config.toml` to see the change.

Script wallpapers run from milestone 3; until then they show the error
wallpaper.

## Logs

The daemon logs to standard error (the journal under systemd:
`journalctl --user -u asciimural`). `RUST_LOG=asciimural_daemon=debug` adds
the measured frame rate of each screen every 10 seconds.
