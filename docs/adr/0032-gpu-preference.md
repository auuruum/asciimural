# 32. Which GPU draws: one preference, apart from the renderer

- Status: accepted
- Date: 2026-12-17
- Extends: [0021](0021-auto-renderer-by-cost.md),
  [0024](0024-shader-wallpapers.md), [0030](0030-windows-gpu-windows.md),
  [0031](0031-graphics-recovery.md)

## Context

`renderer` says whether a screen draws on the GPU or the CPU. On a computer
with several GPUs it says nothing about which one. The backends each had a
fixed order, previews and the cost check had others, and a user could not
change or see the choice. A laptop's discrete GPU costs battery just by
waking up, and wgpu wakes every GPU to list them.

## Decision

- A new top-level setting `gpu` is independent of `renderer`: `auto`,
  `power-saving`, `high-performance` or a GPU's name. It is global: a screen
  can opt out with its own `renderer`, and one device can serve all screens.
- One policy in `asciimural-shader` (`gpus.rs`) picks the GPU for Windows,
  Wayland, previews, imports, `set` and `check`. It is plain data in and out,
  so every combination is tested on every OS.
- `auto` may use any hardware GPU, low-power first. The other values are
  **never** replaced by a GPU they exclude. `power-saving` refuses a discrete
  GPU if there is an integrated one, `high-performance` the reverse; with a
  single GPU both use it. A name matches a GPU's full name, ignoring case, or
  its name without what the driver adds in parentheses or after a slash.
- Compatibility is checked per screen: a candidate must present to that
  screen's window and, for a shader, run compute. Windows may therefore use
  different GPUs on different screens. On Wayland the compositor takes the
  pictures, so one device serves every screen; each surface is still checked.
- Kinds seen through one graphics API count for the next one. Otherwise
  `power-saving` would accept a discrete GPU from an API that can't see the
  integrated one.
- If the chosen GPU can't be used, `renderer = "auto"` draws on the CPU (a
  shader on the software adapter), and `renderer = "gpu"` shows an error
  wallpaper with the reason. This now also holds on Wayland when `gpu` isn't
  `auto`: exiting, as it does otherwise, would leave no daemon for Settings
  to choose another GPU with.
- Status reports per screen what really runs (`gpu`) or why it can't
  (`gpu_problem`). Both are optional additions to IPC version 3.
- Listing GPUs is what wakes them, so only a screen that needs one does it.
  Changing the setting opens nothing for screens on the CPU. The app offers
  the names its own window already found instead of looking again.
- `--adapter` on the command line is authoritative: with it, `check` and
  `render` ignore the setting, and `--adapter software` opens no GPU, not
  even to measure. Without it `check` follows the setting. `render` keeps its
  reproducible software default.
- The limits on retries from 0031 stay. A changed `gpu` starts them over,
  like a changed `renderer`. After a loss only the chosen GPU is tried again.

## Consequences

- Two identical GPUs have the same name and can't be told apart. Neither
  wgpu nor the graphics APIs offer an identifier that is stable across APIs
  and restarts.
- A GPU that is unplugged stays chosen. Its screens fall back or explain, and
  use it again once the setting changes, the daemon restarts or another
  shader asks for it; nothing polls for its return.
- `high-performance` can keep a discrete GPU awake. That is what it asks for.
- The app's own window still uses eframe's GPU choice, which prefers the
  fast one, so opening the app can wake a discrete GPU. The setting governs
  wallpapers and previews.
- macOS and X11 have no live GPU backend yet. Setting, previews, `check` and
  the policy work there; future backends must take the same request.
