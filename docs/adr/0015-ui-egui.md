# 15. UI: egui, following docs/design.md

- Status: accepted
- Date: 2026-12-09

## Context

We built the same prototype app in egui 0.38 and in iced and measured both
on the owner's machine (Hyprland, NVIDIA).
egui used about 4.4% CPU while animating and about 0% while hidden; iced used
about 8.7% and 11%. The owner wants a polished, non-generic, dark UI.

## Decision

- egui (eframe) for the app.
- It follows `docs/design.md` exactly ("design B": pure black, gallery first,
  accent from the selected wallpaper, Inter and JetBrains Mono bundled, dark
  only).
- The default egui look is never acceptable: widgets are styled or custom
  painted.

## Consequences

- Custom painting for tiles, switches, segmented controls, sliders and tabs.
- egui 0.38 API differs from older examples (`App::ui(&mut Ui)`,
  `Panel::left`, `corner_radius`, `Margin` takes `i8`); read the source.
- UI snapshot tests with `egui_kittest`.
