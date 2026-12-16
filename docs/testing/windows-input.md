# Windows mouse and keyboard verification (#27)

Windows observes mouse buttons and wheel on a separate low-level mouse hook
thread. It always passes the original event onward. The hook rejects ordinary
app windows before decoding button or wheel data. The sampler uses the verified
Explorer desktop HWNDs and UI Automation control type/handle only: a desktop
`SysListView32` background is not a desktop icon, taskbar, popup or another
Explorer view. Accessibility calls are off both the hook and frame threads.

Actions require a recent bare hit at the exact physical point before the event
and a fresh check after it. A click used to switch focus, a click before the
point has been verified, or an ambiguous or delayed hit can be dropped;
Explorer still gets the original action. Paint and pointer coordinates both
use signed physical monitor bounds. Focus, mouse mode, shell, WTS session and
display changes invalidate stale observations. `off` disarms the bridge and
unregisters the hook; Windows never acquires wallpaper keyboard input in any
mode. System-wide display-off playback policy is tracked separately in #28.

## Automated and native evidence

- Windows Host tests cover physical mapping across scaled outputs and negative
  origins, mode routing, button pairs, stale releases, topology/focus/session
  invalidation and queue overflow. Daemon tests enable both imported keyboard
  permissions and the script's keyboard declaration, then check that the
  script still receives no key events. Offscreen UI tests verify the controls
  are disabled and applying or resetting a wallpaper preserves permissions.
- Windows 10 Pro 22H2, build 19045, classic Explorer: a read-only native
  probe distinguished an exposed icon from bare desktop space. A short-lived
  portable scratch daemon registered the mouse hook, reported three 1920×1080
  CPU screens at 0 fps at rest and quit over IPC. Neither test sends input.
  These checks do **not** establish end-to-end mouse delivery, Explorer
  interactivity, mixed-DPI accuracy or Windows 11 support.
- Linux workspace tests and Clippy passed in WSL, including all 23 offscreen
  UI tests on lavapipe. Windows workspace Clippy and the focused unit suites
  passed. The full Windows run failed in the same five test targets on the
  pre-change branch and this change (`authoring`, `script_goldens`, `shells`,
  platform `console`, UI `screens`). The platform crate cross-linted for
  Apple Silicon; full Darwin cross-lint was blocked by the Wasmtime C build
  toolchain. A cross-lint or a headless snapshot is not a native desktop test.

Rerun the read-only Win32 probe from a normal terminal in an unlocked
Explorer session with at least one visible icon and some visible bare space:

```powershell
cargo test -p asciimural-platform --lib native_explorer_distinguishes -- --ignored
```

## Client desktop checklist (manual; still pending)

Repeat on Windows 10 (1809+) and Windows 11, including a raised Explorer
layout. Use the short-lived [scratch setup](../platforms.md#static-cpu-desktop-check-22)
with `effects = ["glow", "ripple"]`. Record OS build, layout, display scale
and observations, not screenshots. For button release and wheel, use an
opted-in test script with separate on-wallpaper counters for `MouseDown`,
`MouseUp`, and `Scroll`. Do not log raw input.

- [ ] **Desktop:** after showing the desktop, move over bare space, click,
  release and scroll there. Check hover, ripple and counters. Check both wheel
  axes where supported. Icons, an open context menu, taskbar and app windows
  must not get wallpaper reactions. Check negative origins, differing scales
  (e.g. 100% and 150%), portrait rotation and crossing the display seam.
- [ ] **Everywhere:** hover over an app on each display, then click and scroll
  there. Only cursor motion reaches the wallpaper; the app handles the clicks
  and scroll. Repeat when Windows is set to scroll the focused window rather
  than the hovered window. In **Off**, even wallpaper hover stops.
- [ ] In each mode: select, drag, double-click and context-click desktop icons;
  drag a selection rectangle and toggle Show Desktop. Try a bare click and
  wheel again after switching back. Explorer and other apps remain interactive.
- [ ] Hold a button and change focus/mode, then release after moving off and
  back to the desktop. No inherited release should trigger wallpaper input.
  Repeat across lock/unlock, sleep/resume, Explorer restart, and a monitor
  unplug/reconnect or scaling change. Only fresh gestures should react.
- [ ] Build `examples/scripts/planet`, which changes its palette on Space.
  Set its exact wallpaper spec in the scratch keyboard allowlist and set
  `enabled = true`. Open Settings and Customize, confirm the controls are
  unavailable, and Apply after Reset. The imported permissions remain in TOML;
  typing Space on the desktop, in another app, and during a focus switch
  never changes the wallpaper through keyboard input.
- [ ] On Linux, recheck Wayland click-through in Off and the existing opt-in
  keyboard focus gate (click bare desktop, then focus an app). On macOS,
  recheck build and offline manager behavior; live playback is not implemented.
