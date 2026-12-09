# 20. Fullscreen detection on layer-shell compositors

- Status: accepted
- Date: 2026-12-09

## Context

ADR 0012 pauses drawing while a fullscreen app covers a screen. The plan in
`docs/platforms.md` named Hyprland's IPC, and elsewhere
`wlr-foreign-toplevel-management` **or** `ext-foreign-toplevel-list`.
Building it showed:

- `ext-foreign-toplevel-list-v1` lists windows (title, app id) but carries no
  state: it can't say a window is fullscreen. It can't be used for this.
- `wlr-foreign-toplevel-management` says a window is fullscreen and which
  outputs it is on, but not whether its workspace is the one being shown. A
  fullscreen window on a hidden workspace would wrongly pause a screen that
  is in plain view.
- KDE Plasma and COSMIC don't offer `wlr-foreign-toplevel-management`; their
  window-state protocols are their own.

## Decision

- Hyprland: IPC (`j/monitors`, `j/clients`, events on `.socket2.sock`),
  which knows the shown workspaces.
- Compositors with `wlr-foreign-toplevel-management`: a screen counts as
  covered only by a fullscreen window that is also **activated** (focused).
  A fullscreen window on another monitor without focus doesn't pause its
  screen. We lose some savings, but we never freeze a screen you can see.
- Everywhere: drawing also waits for the compositor's frame callbacks. A
  compositor that stops sending them for hidden surfaces stops our drawing
  without any detection. KDE and COSMIC rely on this until tested.

## Consequences

- KDE and COSMIC savings depend on their frame-callback behavior. The owner's
  tests decide whether their own protocols are worth adding.
- The rule is visible in the log ("DP-1: covered by a fullscreen app").
