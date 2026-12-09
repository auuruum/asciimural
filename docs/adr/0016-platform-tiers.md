# 16. Platforms and tiers

- Status: accepted
- Date: 2026-12-09

## Context

Every desktop puts wallpapers somewhere different, and some offer no way to
draw a live one.

## Decision

- **Tier 1** (live animation + mouse): Hyprland, sway, niri, KDE Plasma
  (Wayland) and COSMIC via `wlr-layer-shell`; X11 (EWMH); Windows 10 (1809+)
  and 11; macOS 13+.
- **Tier 2**: GNOME 45+, which has no layer-shell: frames are rendered to an
  image and set through `org.gnome.desktop.background` at a low rate. A GNOME
  Shell extension for live mode is a possible v2.
- The owner tests Hyprland (NVIDIA, 3 monitors), KDE, GNOME, COSMIC and
  Windows 10. macOS, X11 and Windows 11 need community testers.

## Consequences

- `docs/platforms.md` holds the details, the verification status and the test
  checklists.
- Layer-shell compositors come first; the rest follow after the first version.
