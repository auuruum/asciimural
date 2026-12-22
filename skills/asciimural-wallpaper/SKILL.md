---
name: asciimural-wallpaper
description: Writes asciimural wallpapers, live ASCII-art desktop backgrounds in `.asc` files. Use when asked for an asciimural wallpaper, an `.asc` file, or a WGSL shader or Rust script for asciimural.
---

# Writing asciimural wallpapers

An asciimural wallpaper is one `.asc` file: a TOML header and a body. It
draws a grid of character cells covering the screen and reacts to the
mouse. You can't see the screen; `asciimural check` is your eyes and your
scale.

## The loop

1. **Start.** In an empty place run `asciimural new NAME`: it makes
   `NAME/NAME.asc`, a working shader to edit, and this skill. Work in that
   folder. Skip this when the user gave you a file to change.
2. **Pick the kind** (below) and write the wallpaper. For a shader read
   [`references/shader-api.md`](references/shader-api.md) first, then the
   closest example in [`gallery/`](gallery/).
3. **Check.** Run `asciimural check NAME.asc --json`. Exit 0 is ok, 1 is
   invalid (the `errors` say file line and column), 2 is over budget.
4. **Look.** Open every PNG in `frames` (`t0`, `t2`, `t5`, `mouse`,
   `click`) and compare them with what the user asked for: motion between
   `t0`, `t2` and `t5`, the mouse reaction in `mouse` and `click`. A
   black or noisy picture is a bug even when the check passes.
5. **Fix** and go back to 3. Over budget: apply
   [`references/performance.md`](references/performance.md).
6. **Done** when the check exits 0 and the frames show the request. Tell
   the user how to use it: `asciimural set NAME.asc`. Run it yourself only
   when they asked you to.

## Pick the kind

- `shader` (the default): each cell is a formula of position, time, mouse
  and params, optionally with **memory** (four numbers per cell kept
  between frames: trails, waves, cellular automata, fluids). Runs on the
  GPU.
- `static`: one fixed picture. `frames`: a finished animation, played in
  a loop. Both are art written by hand; see
  [`references/asc-format.md`](references/asc-format.md).
- `script`: Rust compiled to WebAssembly, for game logic, keyboard input,
  text or data structures; see
  [`references/script-abi.md`](references/script-abi.md) and build with
  `asciimural build`.

## Taste

Use these when the user asked for nothing specific; what they ask for
always wins.

- A dark background, and color only where something happens.
- Slow, calm motion. Nothing flashes or strobes.
- A quiet middle: windows and icons sit there, so the busiest part goes
  to the edges or stays faint.
- Soft mouse reactions that fade in with `mouse.presence`.
- `[params]` for what a person would want to change: speed, density,
  colors. Two to four of them, with good defaults.
- A `name`, a one-sentence `description` and an `accent` color.

## Gallery

Working shaders, each showing one technique. `asciimural check` passes on
every one.

| File | Technique |
|---|---|
| [`plasma.asc`](gallery/plasma.asc) | sums of waves, a color param, the mouse brightens |
| [`rain.asc`](gallery/rain.asc) | per-column random motion with `hash`, a custom ramp |
| [`stars.asc`](gallery/stars.asc) | layers of random points, parallax, a toggle param |
| [`tunnel.asc`](gallery/tunnel.asc) | polar coordinates, `noise` with a period, a dark middle |
| [`fire.asc`](gallery/fire.asc) | `fbm` flames, a bounded per-cell loop, colors mixed like the Rust SDK |
| [`planet.asc`](gallery/planet.asc) | a lit sphere, a choice param, stars from `hash` |
| [`ouranos.asc`](gallery/ouranos.asc) | a dense character ramp, rings and shadow, live text; also braille dots with ordered dithering |
| [`earth.asc`](gallery/earth.asc) | a map packed in a small `const` array, copied to a `var` once per cell |
| [`life.asc`](gallery/life.asc) | memory: Conway's Life stepping at its own rate, clicks sow cells |
| [`ripples.asc`](gallery/ripples.asc) | memory: the wave equation, the mouse stirs, clicks drop stones |
