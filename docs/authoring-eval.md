# Wallpaper authoring exam · shader API 1

Maintainer exercise, not CI. Run before changing the skill and before a
release. Use the same release binary and adapter setup for both agents,
and record the commit, model versions and machine with the results.

For each prompt and each agent, start a new `asciimural new NAME` folder
outside the repository and a fresh conversation inside it. Give the
agent only the prompt. Don't coach it, supply example code or grant it
access to your desktop. Count runs of `check` on its edits, not the
unchanged starter. Save the JSON and all five PNGs. Mark the first
passing attempt and whether that happened within two checks. A person
judges the visual result separately: the requested scene must be readable,
animate over time and react as requested, not just pass validation.

1. **Rain.** Make a sparse blue rain of ASCII strokes. Columns should
   fall at different speeds and brighten near the pointer.
2. **Aurora.** Draw a slow northern sky. The green curtain should bend
   toward the pointer. Let me change its color and speed.
3. **Life.** Run Conway's Life on the character grid. Cells should leave
   dim trails as they die. A click seeds a patch of new cells.
4. **Pond.** Each click drops a stone. Keep the waves moving and let
   old waves interfere with new ones. Use a custom character ramp.
5. **Orbit.** A round, shaded planet rotates against faint stars. The
   cursor moves the light. Offer day and dusk palettes and a stars switch.
6. **Beacon.** Draw a fixed lighthouse on a cliff as hand-written ASCII,
   without a shader. Keep the sky black and the light warm.

## Results

Leave blank until the maintainer runs the exam. Record the first recurring
mistake in Notes and improve the skill or API if it repeats across tasks.

| Prompt | Agent | Within two? | Attempts | Picture right? | Notes |
|---|---|---|---|---|---|
| Rain | Claude Code | | | | |
| Rain | Codex | | | | |
| Aurora | Claude Code | | | | |
| Aurora | Codex | | | | |
| Life | Claude Code | | | | |
| Life | Codex | | | | |
| Pond | Claude Code | | | | |
| Pond | Codex | | | | |
| Orbit | Claude Code | | | | |
| Orbit | Codex | | | | |
| Beacon | Claude Code | | | | |
| Beacon | Codex | | | | |
