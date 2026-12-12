# Shader performance

`asciimural check` runs a shader at 1920 × 1080 with 12 px characters
(about 30,000 cells) at its `fps`. The budget is **2 ms of GPU time per
frame** and **5% of one core on the software adapter** (the CPU, for
people without a working GPU). Over budget, `check` exits 2 and
`asciimural set` refuses the file. On the desktop a shader that stays over
budget is slowed down, then replaced by an error wallpaper.

## What costs

Everything in `cell` runs once per cell per frame, so cost is per-cell
work × 30,000 × fps.

- `fbm(x, y, seed, octaves)`: each octave is one `noise`, and each `noise`
  is four `hash`es. Four octaves of `fbm` is sixteen hashes.
- Loops in `cell`: a 24-step loop is 24 times the work of its body.
- `prev` reads: each is a memory read. The 4 or 8 neighbours are fine; a
  whole row per cell is not.
- High `fps`: 60 costs twice 30. Most wallpapers look right at 24–30.

## What is cheap

- Arithmetic, `sin`, `cos`, `exp`, `sqrt`, `mix`, `smoothstep`, one `hash`.
- Returning early: cells that show nothing should `return` before any
  noise. Check the cheap condition (inside the shape, near the cursor)
  first.
- Constants: work that doesn't depend on the cell (a palette, a radius)
  costs almost nothing.

## Fixing an over-budget shader

In this order, checking after each:

1. Return early for empty cells, before any noise or loop.
2. Fewer `fbm` octaves (3 usually looks like 5 at character size).
3. Lower noise frequencies instead of more octaves.
4. Shorter loops, or compute the loop's result once per row from fewer
   samples.
5. Lower `fps` (24 is smooth for slow motion).

Read the numbers in `check --json`: `cost.gpu_ms_per_frame.value` against
`budget`, and `cost.software_percent_of_core.value` against `budget`. When
only the software number is over, the shader is fine on GPUs but heavy for
people without one; still bring it under.

## Rounding

GPUs and the software adapter may round differently. Don't compare
computed floats with `==`, and hash integers (`i32(c.col)`), not floats.
