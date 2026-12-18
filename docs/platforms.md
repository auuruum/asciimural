# Platforms

How asciimural puts a wallpaper on each desktop, what works where, and how to
test it. Tiers are decided in `docs/adr/0016-platform-tiers.md`.

## Support table

| Desktop | Tier | Backend | Status | Tested by |
|---|---|---|---|---|
| Hyprland | 1 | wlr-layer-shell | works (milestone 2) | owner (NVIDIA, 3 monitors) |
| sway | 1 | wlr-layer-shell | built, untested (milestone 2) | needs community testers |
| niri | 1 | wlr-layer-shell | built, untested (milestone 2) | needs community testers |
| KDE Plasma (Wayland) | 1 | wlr-layer-shell | built, untested (milestone 2) | owner |
| COSMIC | 1 | wlr-layer-shell | built, untested (milestone 2) | owner |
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
| Windows | **deferred**: no keyboard input to wallpapers in the initial Windows backend |
| macOS | **no** (focus can't be detected) |
| GNOME | **no** (image fallback) |

## Implementation notes

Every note below is a plan written before any platform code. The **Verified**
column says when it was checked against current docs, source or a real system.
Whoever builds a backend verifies its notes, fixes this file, and records
surprises in an ADR.

### wlr-layer-shell (Hyprland, sway, niri, KDE, COSMIC)

Code: `crates/platform/src/wayland.rs` and `hyprland.rs`.

| Note | Verified |
|---|---|
| One `background`-layer surface per output (namespace `asciimural`), anchored to all edges, exclusive zone −1. Outputs added and removed at runtime get or lose a surface. | 2026-12-09: Hyprland 0.57.2, 3 monitors incl. a rotated one (`hyprctl layers`). Hotplug: owner to test. |
| Drawing waits for the compositor's frame callback, so a compositor that stops sending callbacks for hidden surfaces also stops our drawing there. | 2026-12-09: code; frame rates measured per screen in the debug log. |
| Keyboard interactivity `none`. `on_demand` only while keyboard input is enabled (milestone 3). | 2026-12-09: `none` set; `on_demand` comes with milestone 3. |
| Click-through mouse mode (`mouse.mode = "off"`, so desktop widgets below, such as Noctalia, get clicks): an empty input region. | 2026-12-09: code; owner to test with Noctalia. |
| `mouse.mode = "everywhere"` (react over windows) needs the global cursor position. Wayland has no protocol for it; Hyprland's IPC `cursorpos` gives it (polled every 16 ms while moving, 100 ms at rest). Other compositors fall back to `desktop`, with a log line. | 2026-12-09: Hyprland 0.57.2 `cursorpos` replies `x, y`. |
| Stacking with other wallpaper tools: surfaces on the same layer stack in the order they were created, newest on top. asciimural started after the other tool covers it; if the other tool restarts later, it covers asciimural. The reliable fix is to turn the other tool's wallpaper off (see below). | 2026-12-09: Hyprland 0.57.2 with Noctalia's `noctalia-wallpaper` (`hyprctl layers` lists ours above it). KDE (plasmashell) and COSMIC (cosmic-bg): owner to test. |
| Fullscreen detection, Hyprland: IPC. `j/monitors` + `j/clients`, re-read after `fullscreen`, `workspace`, `openwindow`, `closewindow`, `movewindow`, `activespecial`, `monitoradded`/`removed` and related events on `.socket2.sock`. A monitor is covered when a mapped, visible client on its shown workspace (or shown special workspace) has bit 2 (fullscreen) in `fullscreen`; maximized (bit 1) alone doesn't count. | 2026-12-09: Hyprland 0.57.2, live (a fullscreen app on DP-1 paused it and un-fullscreening resumed it). |
| Fullscreen detection, other compositors: `wlr-foreign-toplevel-management` where offered (sway, niri). It has no "which workspace is visible", so only the **activated** fullscreen window counts, so we never pause a screen you can see. `ext-foreign-toplevel-list` carries no window state, so it can't be used; KDE and COSMIC rely on frame callbacks stopping. See `docs/adr/0020-fullscreen-detection.md`. | 2026-12-09: protocol docs. Compositors: needs testers. |
| Scale: integer `wl_output` scale via `set_buffer_scale`. Fractional scales (1.25, 1.5) get the next integer scale and are downscaled by the compositor: sharp, at some CPU cost. `wp_fractional_scale_v1` is a later improvement. | 2026-12-09: owner runs scale 1. |

#### Other wallpaper tools

Run one wallpaper tool at a time:

- **Hyprland + hyprpaper:** stop hyprpaper (remove it from your autostart).
- **Hyprland + Noctalia:** turn off Noctalia's wallpaper in its settings, or
  make sure asciimural starts after Noctalia.
- **KDE Plasma** and **COSMIC:** to be documented after the owner's test.

#### Autostart

See `docs/autostart.md`.

#### Terminal command

A link in the user's bin folder, plus marked bash, zsh or fish startup
lines when that folder isn't on PATH. Linux and macOS share the code. See
[cli-path](cli-path.md); native checks are [pending](testing/cli-path.md).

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
| Classic: a top-level WorkerW below the icon host contains our child. Raised: Progman contains DefView → our layered child → WorkerW, front to back. | [Source audit](research/windows/desktop.md) and offscreen layout tests. Neither desktop verified. |
| Mouse: motion, buttons and wheel over bare desktop; `everywhere` adds motion over apps only. Explorer keeps all input. | [Input verification and remaining native checks](testing/windows-input.md). |
| No wallpaper keyboard acquisition, even with an enabled config from another OS. Preserve the settings for supported backends. | Opted-in script and Settings/Customize tests. Native keyboard support is [deferred](roadmap.md). |
| GPU: `renderer = "gpu"` presents through DirectX 12, then Vulkan, on a fresh child window per API; never WARP. `auto` moves busy screens there and idle ones back. See [ADR 0030](adr/0030-windows-gpu-windows.md). | Offscreen Host tests with a fake device, hidden-window native test; neither desktop verified. See [checklist](#hardware-rendering-36-native-verification-pending). |
| Fullscreen detection: one opaque, visible, uncloaked, non-maximized top-level window spans the whole display. See [ADR 0034](adr/0034-windows-fullscreen-detection.md). | Rule and Host tests offscreen; native checks [pending](#fullscreen-pause-29-native-verification-pending). |
| Opt-in login startup: owned per-user `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` entry, daemon only. | Policy and offscreen Settings tests; native sign-in pending. See [checklist](testing/windows-login.md). |
| Opt-in terminal command: this copy's folder at the end of the per-user `Path`, type and other entries kept, recorded ownership. See [cli-path](cli-path.md). | Policy tests on every OS; registry adapter tests run on Windows CI only. Native checks [pending](testing/cli-path.md). |
| Tray: daemon-owned Windows notification-area icon, restored on Explorer restart. See [ADR 0036](adr/0036-windows-tray.md). | Menu and recovery policy tested offscreen; [native checklist pending](testing/windows-tray.md). |

For release measurements on Windows 10 and 11, use the
[performance and power checklist](testing/windows-performance.md). It
separates native observations from Linux and simulated Host results.

#### One executable: Explorer and terminals (#21)

The executable keeps the console subsystem so cmd and PowerShell wait for CLI
completion and preserve exit status. Windows 11 24H2 (build 26100) and newer
honor its embedded detached console allocation policy. On older Windows a
direct Explorer launch may briefly flash a console; the manager releases only
its private console, never an existing terminal. Manager-spawned daemon
processes request no console on every supported Windows version.

Offline commands do not start playback. Shell and native verification steps,
including the remaining client-desktop checks, are in
[windows-console.md](testing/windows-console.md). Cross-compilation does not
verify console visibility.

#### Opt-in login startup (#31)

Settings → System reads the actual per-user login registration; it does not
store an autostart preference in TOML. It enables only the current installed
copy's daemon (`daemon --login`), without elevation, and never claims or removes
a foreign/stale entry. Portable copies cannot register or read installed startup.
The internal login invocation releases only a newly allocated console on older
Windows; ordinary terminal commands retain #21's synchronous console behavior.
Windows-disabled registrations have an explicit hint, and native failures remain
visible independently of daemon/config errors. See [autostart](autostart.md) for
the contract and [windows-login](testing/windows-login.md) for test evidence and
the unverified Windows 10/11 native checklist.

#### Static CPU desktop check (#22)

This targets one child per Windows desktop view using the normal Explorer
shell, not a particular Windows build number. The daemon asks Explorer for
its wallpaper host (`0x052C`, one-second timeout), validates the shell process
and hierarchy, and creates a hidden, disabled, click-through child. It checks
the order before and after showing it and periodically while idle. It never
sets the system wallpaper. A failed check removes the unsafe surface; see
`asciimural status` and the recovery checklist below. For wallpaper mouse
input, see [the input checklist](testing/windows-input.md).

Run this checklist **separately on Windows 10 (1809+) and 11** as a normal
user. Record the build, revision, display scale and logged layout (classic or
raised). No screenshots. Stop any running daemon first; a scratch config
doesn't isolate IPC. From PowerShell beside the test executable:

```powershell
$config = Join-Path $env:TEMP "asciimural-$PID.toml"
@'
renderer = "cpu"
[screens.default]
wallpaper = "moon"
effects = []
'@ | Set-Content -Encoding ascii $config
.\asciimural.exe daemon --config $config
```

- [ ] The moon appears behind icons. The terminal keeps focus; no wallpaper
  taskbar button or Alt+Tab entry appears. From another terminal check
  `.\asciimural.exe status`: primary first, CPU, then 0 fps at rest.
- [ ] Select an icon and drag a selection rectangle. Drag a disposable file
  onto a desktop folder, double-click to open it and right-click both an
  icon and empty space. Explorer alone handles each action.
- [ ] Press Win+D twice. Icons, stacking, window restoration and input still
  work. Change `background` under `[screens.default]` to `"#102030"`, save,
  check for a redraw and a return to 0 fps. Check pause/resume via the CLI.
- [ ] Stop with Ctrl+C. Repeat with forced termination of **only the test
  daemon**. The original background returns without changing Personalization.
  Repeat with tray Quit when available. Remove the scratch file.
- [ ] If the host is unsupported, verify no overlay appears and status gives
  a recovery hint. Pause, resume and status must still respond.

#### Independent monitors (#24; native verification pending)

With the scratch setup above, repeat on each client OS and Explorer layout.
Use two displays in Extend mode, different scales (100% and 150%) and, if
possible, identical model names. Record display settings, CLI output and
observations, not screenshots.

- [ ] In Screens select Moon for one, then run
  `asciimural set donut --screen W-…` with the other's actual name.
  Check status and the app agree. Compare full display dimensions, not
  the work area or scaled UI size; check all four edges behind icons.
- [ ] Move a screen left of and above the primary, rotate it, change
  resolution, refresh and scaling. Check the diagram and displayed Hz,
  then switch primary. Library → Customize should target the new primary;
  each screen still shows its own assignment.
- [ ] Unplug, change the remaining screen alone, dock again, restart the
  daemon and reboot. Check the [output keys](config.md#screensdefault-and-screensname)
  and restored settings. In Duplicate mode check one shared view; switch
  back to Extend and repeat. Count one wallpaper child per view (Spy++
  or equivalent), never stale or duplicate surfaces. Return to the static
  Moon on both and check 0 fps when idle.
- [ ] For missing/ambiguous identities check the warning and defaults in
  the app and CLI. Confirm that targeting a temporary label is refused.

#### Explorer recovery (#25; native verification pending)

The hidden daemon listener is independent of the wallpaper children and
tray. The daemon revalidates the Explorer layout on shell, session and
display changes. It stops submitting to invalid windows and retries on a
separate thread. If the retry burst is exhausted, `asciimural status` reports
why attachment failed and the listener waits for another shell, session or
display change. Restore the standard Explorer shell if another shell is in
use. The daemon and its local control endpoint stay running. One failed burst
gets an initial attempt and four retries, delayed by 200, 400, 800 and
1600 ms. A window that attaches but fails its first presentation does not
reset that budget. A fresh desktop change can start another burst.

Automated recovery checks use the owner-approved Host/daemon and local IPC
boundaries. Simulated native events cover repeated loss, changed monitor
sets, idle repaint, retained healthy views, stale in-flight canvases and
bounded backoff. The real local IPC test checks status, pause, assignments
and recovery on the same connection. These tests do **not** establish Win32
broadcast/hook delivery, private Explorer ordering, real display timing or
native performance; the desktop checks below remain required. No UI or
rendered pixels intentionally change, so no snapshot/golden update is needed.

Use the scratch setup above on both Windows 10 and 11. Where available,
repeat on classic WorkerW and raised desktops. Log daemon output and use
`status --json` or `resources --watch`; don't capture the screen.

- [ ] In Extend mode, set distinct wallpapers on two screens and record the
  `W-…` keys, the daemon PID and the number of wallpaper children. Leave
  one screen on a static scene such as Moon until it reports 0 FPS.
- [ ] From Task Manager, restart **Windows Explorer**, not the test daemon.
  Repeat at least three times. The wallpapers should return behind the
  icons with their assignments unchanged. The static screen must repaint
  and go idle again. Check that the daemon PID is unchanged, there is one
  child per live view and no new Alt+Tab or taskbar entry, and Explorer still
  owns icon interaction. The wallpaper must not take foreground focus.
- [ ] End Explorer from Task Manager, check `status` while it is absent,
  and run `pause`. Wait for the retry burst to exhaust: there should be an
  actionable diagnostic and no continuing retry storm. Unplug one display
  while Explorer is absent, then use Task Manager's **Run new task** to
  start `explorer.exe`. Verify the surviving output's key and assignment,
  no stale view for the disconnected display, and that status still says
  paused. New presentation waits for `resume`; the system wallpaper may
  show in the meantime. After `resume`, reconnect the other screen and
  check its assignment returns without a daemon restart or a burst of
  overdue frames.
- [ ] Test WorkerW-only loss where reproducible (for example during an
  Explorer desktop layout change). Check that unsafe views disappear and
  recover while valid views are retained. Try unlock and resume from sleep
  as further revalidation triggers; this check does not verify power-based
  suspension.
- [ ] On a release build, use `resources --watch` during stable animation,
  static idle and a held Explorer outage. Record actual FPS, CPU and
  memory. Confirm idle scenes and exhausted retries do not spin, pacing is
  unchanged on healthy views, and repeated restarts don't accumulate windows.

#### CPU playback (#26; native verification pending)

Windows CPU and Auto play static, frame and Wasm `.asc` wallpapers through
the same scenes and CPU renderer as Linux. Each view wakes for its next
frame, limited by scene timing, the configured cap and the display refresh
rate (when known). This is timer pacing, not vblank synchronization; the
reported FPS is for actual submissions, not timer ticks.

Repeat the scratch-config check on Windows 10 and 11. Use two displays with
different refresh rates if possible. Record `asciimural resources --watch`
and desktop observations, not screenshots.

- [ ] Put the built-in `fire` on one display and the packed
  `examples/scripts/fire.asc` on the other. Check that they move independently.
  Set `fps = 6` on one and `fps = 30` on the other in the per-screen tables
  (use the actual output keys from `status`). Lower `[playback]`'s `fps_cap`
  to `10`; the 6 FPS view must not speed up and neither view should exceed
  its limit.
- [ ] Run `pause`, wait for `status` to show zero FPS, then run `resume`.
  Check that both views resume without a burst of missed frames. Set Moon
  on one screen and leave the other moving. Moon must return to zero FPS
  and repaint after display damage.
- [ ] Set a packed script with a trapping or timing-out frame on one screen.
  Only that screen should show an error wallpaper; the other should keep
  playing, and `status` and `pause` should still work.

The automated Host tests simulate coverage; native fullscreen, session and
power events are verified separately. The offscreen checks do not measure
Windows timer jitter or GDI/Explorer performance.

#### Fullscreen pause (#29; native verification pending)

With `pause_behind_fullscreen` on, a display stops drawing while one opaque
window spans all of it ([ADR 0034](adr/0034-windows-fullscreen-detection.md)).
Other displays keep playing. Maximized, minimized, cloaked, layered,
click-through, DirectComposition, tool and shaped windows never count, nor
does a window that can't be read. Coverage is checked 100 ms after window
events and once a second; it is independent of manual pause and session
suspension. The log says `screen N: covered by a fullscreen app` and
`screen N: no longer covered`; `status` shows `(covered)`.

Offscreen tests cover the rule, hotplug, the event burst, the Host loop and
the daemon switch. Check on Windows 10 and 11 with two displays, an animated
wallpaper on each, `RUST_LOG=asciimural_platform=info` and
`asciimural resources --watch`. Record OS build, GPU and display layout.

- [ ] A borderless game and an exclusive-fullscreen game on one display:
  that display drops to 0 FPS, the other keeps its rate. Alt-Tab, minimize
  and quit each resume it within about 100 ms; leaving fullscreen in place
  resumes within a second.
- [ ] Fullscreen video in the Films & TV app, Edge and Chrome (F11 and the
  player's button). Record which pause: DirectComposition windows are
  expected not to, and the owner decides whether a narrower rule is safe.
- [ ] Must not pause: a maximized window, a window one pixel short of the
  display, the Xbox Game Bar and NVIDIA or Steam overlays over the desktop,
  a fullscreen app on another virtual desktop, Task View and Start.
- [ ] A window spanning both displays pauses both.
- [ ] With the switch off in Settings, a game covers a display and it keeps
  drawing; turning it on pauses it without a restart.
- [ ] Pause manually behind a game, quit the game: still paused. Resume:
  only the uncovered display draws again. Lock while covered, unlock after
  closing the game: it draws again.
- [ ] Unplug the covered display and plug it back while the game runs, and
  change the arrangement so the game no longer spans it: no false pause,
  no stuck display.
- [ ] Idle overhead: with no fullscreen app, compare the daemon's CPU and
  wake-ups (Process Explorer, `resources --watch`) against the previous
  build for 60 s, desktop idle and while moving the mouse and opening menus.

#### Hardware rendering (#36; native verification pending)

With `renderer = "gpu"`, each screen asks the shell for a window for
DirectX 12 (a flip-model child with no redirection surface) or, if DirectX
12 can't present there, Vulkan (a layered child). A changed renderer setting
always gets a fresh window; GDI is never used on a window that had a
swapchain. One device per adapter serves every screen it can present to,
low-power hardware first unless the [`gpu` setting](#gpu-preference-40-native-verification-pending)
says otherwise. Frames keep the CPU path's per-screen timer
pacing with a mailbox swapchain when available; a static wallpaper presents
once and then submits nothing, even after Explorer damage. If no hardware
API can present, the screen shows an error wallpaper with the reason and
keeps running on GDI; other screens are unaffected. `cpu` keeps the GDI
path; for `auto` see [below](#automatic-renderer-38-native-verification-pending).

Evidence so far, kept apart:

- **Automated, every OS:** Host-loop tests drive the GPU path with a fake
  device: window kinds, DirectX 12 → Vulkan fallback, missing hardware,
  device failure, Explorer loss, mixed-DPI resize, idle submissions and
  independent pacing.
- **Offscreen parity:** `hardware_matches_cpu_pixels` and
  `software_matches_cpu_pixels` in `asciimural-render-gpu` run on every
  Vulkan, Metal or DirectX 12 adapter and print which one ran (`--
  --nocapture`). A software run (WARP, lavapipe) is not hardware evidence;
  a skip passes unless `ASCIIMURAL_REQUIRE_GPU_TEST` is `software`,
  `hardware` or `1` (any adapter). CI requires software parity on Linux
  (lavapipe) and Windows (WARP through DirectX 12).
- **Native, unverified on a desktop:** on a Windows machine with a GPU,
  `ASCIIMURAL_REQUIRE_GPU_TEST=hardware cargo test -p asciimural-platform
  hardware_presentation` presents on hidden, short-lived windows and names
  the adapter. It proves device and swapchain creation, not Explorer
  stacking.

Repeat on Windows 10 and 11, once on the **classic** and once on the
**raised** desktop (the daemon logs `Explorer: classic desktop` or
`raised desktop`). Use the scratch config from the static check with
`renderer = "gpu"` and `RUST_LOG=asciimural_platform=info,asciimural_daemon=debug`.
Record the build, GPU and driver, layout, scale and observations; no
screenshots.

- [ ] Static Moon and animated `fire` on separate screens. Both appear
  behind the icons; icons, selection, drag, context menus and Win+D behave
  as with the CPU path. Logs show `presenting with DirectX 12` and
  `GPU device: …`; `asciimural status` shows `gpu` and the adapter.
- [ ] Moon reports zero FPS once drawn and stays visible after display
  damage (open and close a window over it, Win+D twice).
- [ ] Switch one screen to `cpu`, then back to `gpu`, while the other keeps
  animating. Each switch draws on a fresh window with no black or stale
  frame, and no hidden windows accumulate (count `asciimural.Wallpaper`
  windows in Spy++ or a similar window inspector).
- [ ] Force Vulkan with `WGPU_BACKEND=vulkan`. Repeat the first two checks;
  note any blank first frame before the first present.
- [ ] Hide the GPU with `WGPU_BACKEND=gl`: each screen shows an error
  wallpaper naming the missing hardware API, `status` and IPC keep working
  and choosing `cpu` restores playback.
- [ ] Mixed DPI: change one screen's scale and resolution, rotate it and
  hot-plug a third display. Wallpapers fill each screen, pointer effects
  line up and the 60 Hz screen keeps its pace when another runs at a
  different refresh rate.
- [ ] Restart Explorer and lock/unlock: the wallpaper returns on the GPU
  without duplicate windows; a static scene repaints once.
- [ ] On a hybrid laptop, confirm the low-power GPU is used (Task Manager's
  GPU column) and record CPU, RAM and VRAM from `resources --watch`
  against the CPU path.

#### GPU memory and adapters in `resources` (#41; native verification pending)

Windows measures with DXGI in the daemon and in the app
([limits](performance.md#what-the-gpu-memory-numbers-mean)). Automated tests
cover the portable rules (shared adapters, missing counters, zero, removal)
with fixed data and, where a GPU exists, that a 64 MiB buffer of this process
appears in its own counter. They don't show that the numbers match Task
Manager. On Windows 10 and 11, with one and with two GPUs:

- [ ] Two screens on one GPU: the daemon lists that GPU once. Compare with
  Task Manager, Details, "Dedicated GPU memory" (local on a discrete GPU) and
  "Shared GPU memory" for the daemon's PID. Record both, and the budgets.
- [ ] Screens on different GPUs: two adapters, and each screen names its own
  with its API. Repeat with `WGPU_BACKEND=vulkan`: memory is still counted.
- [ ] An integrated GPU: system memory shows as local, non-local is about 0.
- [ ] All screens on `cpu` with Moon: 0 MiB, not "n/a". A shader on WARP
  names `Microsoft Basic Render Driver` on its screen and adds no VRAM.
- [ ] `asciimural resources --json` with the app open: `app[0].video.state`
  is `unsupported`, while the app's Settings show its own numbers.
- [ ] Disable the GPU in Device Manager, unplug a screen and an external GPU:
  their adapter, memory and fps disappear within a few seconds.
- [ ] On a hybrid laptop, keep `resources --watch` open with only the
  integrated GPU in use. The discrete GPU must stay asleep.

#### Shader wallpapers and WARP (#37; native verification pending)

A shader in `auto` or `gpu` runs on the DirectX 12 or Vulkan hardware that
presents it. In `cpu`, or in `auto` after hardware failed, it runs on WARP;
the cells are read back and drawn with GDI like any CPU frame, so WARP never
presents. `gpu` never uses WARP and `cpu` never uses hardware: when the
allowed class or `WGPU_BACKEND` leaves no adapter with compute shaders, that
screen shows an error wallpaper with the reason. WARP is closed when no
screen runs a shader on it.

The budget guard is the same as on Linux: GPU time on hardware, and on WARP
the process CPU time of the frame, worker threads included. A canvas that
waits for the shell while another screen draws isn't charged for that screen.

Evidence so far, kept apart:

- **Automated, every OS:** Host-loop tests with fake devices cover the
  policy of each mode, missing compute, rejected shaders, per-screen
  isolation, parameters and CPU accounting. A daemon test drives the guard
  from over budget to slowed to stopped on one of two screens.
- **Software adapter (WARP on Windows CI, lavapipe on Linux CI):** with
  `WGPU_BACKEND=dx12 ASCIIMURAL_REQUIRE_GPU_TEST=software`, CI requires the
  shader goldens, shader/CPU parity, the software path through the Host loop
  and the refusal of an over-budget shader. Each prints the adapter that
  ran. A Windows Server runner is not a client desktop.
- **Hardware, unverified on Windows:** `hardware_presentation` (see above)
  now also presents a shader frame. For hardware goldens run
  `ASCIIMURAL_SHADER_ADAPTER=gpu cargo test -p asciimural --test
  script_goldens -- --nocapture` with `WGPU_BACKEND=dx12`, then `vulkan`.

Repeat on Windows 10 and 11 with the scratch config, `renderer = "auto"` and
`RUST_LOG=asciimural_platform=info,asciimural_daemon=debug`. Record GPU,
driver, build and `asciimural resources --json`; no screenshots.

- [ ] `planet` on one screen, `fire-shader` on another. Both animate behind
  the icons at their fps; `resources` shows `gpu`, the adapter and a GPU
  time per frame. Change a parameter and the character size in the app:
  the shader follows without a restart.
- [ ] Set one screen to `cpu`. Only that screen moves to
  `Microsoft Basic Render Driver (Dx12, software)`; note its CPU share and
  compare it with Task Manager. Pick Moon there: WARP closes.
- [ ] `WGPU_BACKEND=gl`: `auto`, `gpu` and `cpu` each show an error
  wallpaper naming what is missing. `WGPU_BACKEND=vulkan`: hardware works,
  `cpu` says the filter excludes WARP.
- [ ] On a PC or VM without a GPU, `auto` plays the shader on WARP and the
  app marks the screen heavy ("software adapter: no GPU").
- [ ] `asciimural set --force` an over-budget shader on one screen with
  `cpu`: within seconds its fps is halved, then it stops with an error
  wallpaper; the other screen and `status` keep working.

#### Automatic renderer (#38; native verification pending)

With `renderer = "auto"`, a wallpaper that isn't a shader starts with GDI on
every screen. A screen moves to the GPU once rasterizing and copying its
frames takes more than 2% of one core over 3 seconds, and back after 30
seconds without a presented frame. Each move uses a fresh window. Screens on
one adapter share a device, which closes with the last of them. If the GPU
can't take a screen, it plays on with GDI; there is no error wallpaper and
no second attempt until the setting changes or a shader is picked. A paused
or covered screen keeps its picture through a move. See
[ADR 0030](adr/0030-windows-gpu-windows.md).

Evidence so far, kept apart:

- **Automated, every OS:** Host-loop tests with a fake device and a clock
  the test sets: exactly 2% stays, just above moves after 3 seconds, each
  screen on its own; idle release and return; explicit changes; failed
  promotion and device; kept pictures while paused; no adapter lookup for
  light, static or `cpu` screens.
- **Native, unverified:** `hardware_presentation_shares_a_device` opens two
  hidden windows on one hardware device (run it as `hardware_presentation`
  above). Linux runs the same thresholds on a real GPU, which says nothing
  about GDI or DirectX.

Repeat on Windows 10 and 11 with the scratch config, `renderer = "auto"`,
`effects = []`, `fps_cap = 60` and
`RUST_LOG=asciimural_platform=info,asciimural_daemon=debug`. No screenshots.

- [ ] Moon on one screen, the packed `examples/scripts/planet.asc` with a
  small character size on the other. Only the second logs `moving to the
  GPU`, after about 3 seconds. Record the percentage it logs, CPU, memory
  and video memory before and after (`resources --watch`).
- [ ] Pause for 35 seconds: the log says `idle on the GPU`, then `closing
  it`; the paused picture stays visible throughout. Resume: it moves back to
  the GPU after about 3 seconds. Repeat behind a fullscreen app.
- [ ] With both screens on the GPU, set one to Moon. After 30 seconds only
  that screen moves back; the other doesn't stutter or change window.
- [ ] Switch the busy screen to `cpu`, `gpu` and `auto`, also while paused.
  No empty desktop remains and no hidden windows accumulate.
- [ ] `WGPU_BACKEND=gl`: the busy screen logs one failure, keeps playing
  with GDI and doesn't try again.
- [ ] On a hybrid laptop on battery, watch the discrete GPU's power state
  (for example `nvidia-smi` or Task Manager). Moon and light wallpapers must
  never wake it. A move to the GPU may wake it for a moment while adapters
  are listed; it must then sleep again while the integrated GPU presents.
- [ ] Note how long the other screen freezes while the first GPU device
  opens, and whether the fullscreen app notices a release.

#### Graphics recovery (#39; native verification pending)

A lost window is replaced without touching the device or other screens. A
lost device closes everything that used it and opens again after 0.5 s, then
3 s. After a third loss within a minute, a shader in `auto` moves to WARP
and `gpu` shows an error wallpaper with the reason. Other wallpapers in
`auto` go on with GDI at once. See [ADR 0031](adr/0031-graphics-recovery.md).

Evidence so far, kept apart:

- **Automated, every OS:** Host-loop tests with a fake device that inject
  losses during playback, a renderer switch, a paused still, a locked
  session and software shaders, and check the windows requested, attempts,
  reports and the frames of unaffected screens (`tests::recovery`). Tests of
  the shared software and preview device do the same with a fake adapter.
- **Native, unverified:** `hardware_survives_a_window_that_is_destroyed`
  destroys a window under its swapchain, and
  `a_removed_dx12_device_is_noticed_and_reopened` has the driver remove a
  DirectX 12 device. Both need hardware and only compile so far:
  `cargo test -p asciimural-platform -- hardware removed_dx12 --nocapture`
- **Real desktop, Linux only:** on Hyprland with an NVIDIA GPU, a temporary
  patch destroyed the Vulkan device and failed surfaces under three playing
  screens. It recovered, gave up after the third loss and moved to lavapipe
  (`auto`) or exited with the reason (`gpu`). This says nothing about
  DirectX or Explorer.

Repeat on Windows 10 and 11 with a scratch config and
`RUST_LOG=asciimural_platform=info,asciimural_daemon=debug`. Use two
screens if possible. No screenshots. Save your work first: these steps reset
the graphics driver for every app.

- [ ] Play a shader with `gpu`, then press Win+Ctrl+Shift+B, or run
  `dxcap -forcetdr` as administrator (Graphics Tools feature). The log names
  the loss once per screen, then the same adapter again. Both screens play;
  `resources` shows the adapter and its memory again.
- [ ] The same with Moon on `gpu`, which draws nothing by itself: it returns
  within about 6 seconds. With Moon in `auto` nothing happens.
- [ ] Reset again within a minute, twice. `auto` ends on WARP, `gpu` with an
  error wallpaper that names the reason. Setting `renderer` again recovers.
- [ ] One screen on `cpu` with a grid keeps its pace through a reset.
- [ ] Disable and enable the display adapter in Device Manager, and update
  the driver, while a shader plays. Note which device is used in between.
- [ ] Restart Explorer during playback on both screens. Windows return, and
  the log has no `device lost`. If it does, note how often.
- [ ] Cover both screens with a fullscreen app, with `pause_behind_fullscreen
  = false`, for a minute: no rising CPU use, no fresh windows.
- [ ] Reset while the session is locked; it recovers after unlock.
- [ ] Reset with shader previews visible in the app: they freeze for a
  moment, then play on.

#### GPU preference (#40; native verification pending)

The `gpu` setting chooses among hardware GPUs on every OS with the same code.
Windows asks per screen and may use two GPUs; Wayland uses one device for
all screens. macOS and X11 have no live GPU backend yet: there it applies to
previews and `check`. See [ADR 0032](adr/0032-gpu-preference.md).

Evidence so far, kept apart:

- **Automated, every OS:** the policy on made-up hybrid, single and missing
  adapters, adapters that can't present or compute, and APIs that see
  different GPUs (`asciimural-shader`). Host-loop tests with a fake device:
  a changed setting during playback and while paused, a GPU that disappears,
  one screen that can't use it, and no lookup for screens on the CPU
  (`tests::preference`). Settings states are offscreen snapshots.
- **Native, unverified:** `hardware_is_shared_by_name_and_a_missing_one_is_explained`
  needs Windows with a GPU and only compiles so far.
- **Real desktop, Linux only:** on Hyprland with one NVIDIA GPU and three
  screens, every kind of value was applied while a shader played. A name that
  doesn't exist moved `auto` to lavapipe and showed the error wallpaper with
  `gpu`; the daemon kept running and the next valid choice recovered.
- **Not covered by any run:** a real computer with two GPUs, on any OS.

On a hybrid computer, with a shader playing and
`RUST_LOG=asciimural_platform=info`. No screenshots.

- [ ] Windows 10, Windows 11 and Linux (Wayland): choose each entry of
  Settings → Rendering → GPU. `asciimural status` names the expected GPU for
  each screen, and playback goes on within a second.
- [ ] Power saving on battery: the discrete GPU sleeps again after the
  switch and stays asleep while the shader plays. Light wallpapers never
  wake it with any choice.
- [ ] A screen wired to the discrete GPU next to the laptop's own: both play
  with every choice, or say why not.
- [ ] External GPU: choose it by name and unplug it. With `auto` the shader
  goes on in software and Settings gives the reason; with `gpu` the screen
  shows it. The daemon keeps running. Plug it in and choose it again.
- [ ] macOS with two GPUs (Intel): previews and `check` run on the chosen
  one. On Apple silicon every power choice uses the only GPU.
- [ ] With the app open, the previews move to the chosen GPU.

#### Lock, sleep and display power (#28; native verification pending)

The Windows listener checks the current session at startup and after wake
or reconnect. A lock, disconnect, suspend or confirmed display-off stops
drawing and wallpaper input independently of manual pause and fullscreen
coverage. If session state can't be confirmed, playback waits and retries.
Windows reports display power for the **session**, not individual panels.
Dim is not off. After the last reason clears, the daemon reconciles displays
before repainting retained scenes. IPC stays available.

Check Windows 10 and 11 separately, with an animation and an idle Moon on
different screens when possible. Use logs and `asciimural resources --watch`,
not screenshots. Record OS build, display arrangement and power source.

- [ ] Lock, unlock, disconnect and reconnect a remote session. Also start a
  daemon while locked. Verify zero presentations while unavailable and one
  repaint of Moon on return. Check mouse input is ignored during suspension.
- [ ] Let displays dim, then turn off. Wake with the session still locked;
  automatic resume must not override lock. Unlock and check playback resumes
  without catching up missed frames. Turning off one panel alone is not
  proof the entire desktop is dark.
- [ ] Pause manually, sleep, unplug one screen and wake. Check the surviving
  assignment and paused status. Resume, reconnect and check for duplicate
  windows. Repeat with a fullscreen application when coverage is enabled.
- [ ] Unplug AC during animation. With `save_battery` on, allow one polling
  interval (10 s); check at most 10 FPS, then at most 5 with `fps_cap = 5`.
  Reconnect AC and check the configured limit returns.

### macOS 13+

| Note | Verified |
|---|---|
| One borderless window per screen at the desktop window level, joining all Spaces, ignoring mouse events. | not yet |
| Mouse via a global `NSEvent` monitor. | not yet |
| Keyboard input is unsupported. | not yet |
| Fullscreen detection: `NSWorkspace` and the window list. | not yet |
| Autostart: a LaunchAgent. Tray: `tray-icon`. | not yet |
| Terminal command: as on Linux, `.bash_profile` for bash. See [cli-path](cli-path.md). | Unix tests run on macOS CI; no Mac checked by hand. |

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
- [ ] The animation runs at the wallpaper's fps (`asciimural status` reports actual submissions, excluding identical frames)
- [ ] Glow follows the mouse over the bare desktop; ripple on click
- [ ] Click-through mode: desktop widgets below still get clicks
- [ ] A fullscreen app pauses drawing on its monitor (CPU drops)
- [ ] On battery, the frame rate drops
- [ ] Editing `config.toml` applies live
- [ ] Autostart works after a re-login
- [ ] On Windows, verify no keyboard input reaches wallpapers even with an opted-in script and config. On backends supporting keyboard input, verify it defaults off, requires a bare-desktop click when enabled and stops as soon as an app is focused.
- [ ] CPU use with a `frames` wallpaper at 30 fps (write the number down)

### Extra for wlr-layer-shell compositors

- [ ] Behavior with the usual wallpaper tool running (hyprpaper, cosmic-bg, plasmashell) matches the docs above
- [ ] Mixed scales and rotated (portrait) monitors look right

### GNOME (tier 2)

- [ ] The image updates at about 1 fps
- [ ] CPU and memory stay flat over 10 minutes (write the numbers down)
