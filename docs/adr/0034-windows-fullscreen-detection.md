# 34. Fullscreen detection on Windows

- Status: accepted
- Date: 2026-12-17
- Extends: [0012](0012-saving-resources.md),
  [0020](0020-fullscreen-detection.md)

## Context

ADR 0012 pauses a screen while a fullscreen app covers it. Windows has no
per-monitor "fullscreen" state. `SHQueryUserNotificationState` names no
monitor and also reports presentation settings. The foreground window misses
a game left running on another screen. A window's size alone doesn't prove
the wallpaper is hidden: layered, click-through, DirectComposition and
shaped windows can be transparent, and a maximized window can leave the
desktop visible.

## Decision

- Pause only on proof. A screen is covered when one visible top-level window
  spans all of its physical pixels (DWM's extended frame bounds against the
  display's source rectangle) and that window is not minimized, maximized,
  cloaked (which includes other virtual desktops), Explorer's desktop or
  ours, and has no window region and none of `WS_EX_LAYERED`,
  `WS_EX_TRANSPARENT`, `WS_EX_NOREDIRECTIONBITMAP` or `WS_EX_TOOLWINDOW`.
  Anything that can't be read counts as not covering. The wallpaper is below
  every window, so their order doesn't matter.
- Look again 100 ms after foreground, minimize, move/size end, show, hide,
  destroy and cloak events from any process, and on every 1-second desktop
  check. Moves aren't watched: Windows reports them for every pointer move.
  Only window state is read; no message is sent to another process.
- Changes are reported per screen through `Host::covered`; the daemon applies
  `pause_behind_fullscreen` and keeps coverage apart from manual pause and
  session suspension.

## Consequences

- Fullscreen apps that compose with DirectComposition or are layered are
  never paused, even when opaque. Native tests decide whether a narrower rule
  is safe for them.
- Leaving fullscreen without a focus change can take up to a second to resume.
- The regular check enumerates top-level windows once a second while
  wallpapers are attached; see `docs/platforms.md` for the idle measurement.
