# 17. Picture tests

- Status: accepted
- Date: 2026-12-09

## Context

Rendering and UI bugs are visual. Unit tests on numbers miss them.

## Decision

- Golden-image tests render fixed frames of built-in wallpapers with the CPU
  renderer and compare them with committed PNGs.
- Each UI screen has an `egui_kittest` snapshot test.
- Intentional visual changes update the goldens in the same pull request.

## Consequences

- Visual changes show up as image diffs in review.
- Tests never need a real screen, and nobody screenshots the user's desktop.
