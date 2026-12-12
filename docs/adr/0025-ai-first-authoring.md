# 25. Wallpaper authoring is AI-first

- Status: accepted (not implemented yet)
- Date: 2026-12-12

## Context

Few people will write `.asc` wallpapers by hand. Most will ask a coding
agent (Claude Code, Codex, pi) for "rain that reacts to the mouse". The agent
can't see the screen and doesn't know the format, so it needs instructions,
working examples and a way to check its own result. The same material must
work for people who do write by hand. asciimural itself contains no AI,
needs no API keys and sends nothing anywhere.

## Decision

### Tools in the CLI

- `asciimural new NAME` creates a folder `NAME/` with a working shader
  wallpaper `NAME.asc`, an `AGENTS.md` with the rules for working in that
  folder, a `CLAUDE.md` that imports it (`@AGENTS.md`), and the skill in
  `.agents/skills/` and `.claude/skills/`, so an agent opened in the folder
  finds it without a global install.
- `asciimural check FILE.asc [--out DIR] [--json]` is the agent's eyes and
  scale. It:
  1. validates the file and compiles the shader or script;
  2. renders a few PNG frames to `DIR`: different times, no mouse, the mouse
     in the center, a click; for `memory` shaders it steps through the frames
     in order;
  3. measures the cost of a frame at 1920×1080, 12 px and the wallpaper's
     fps: GPU time on the hardware GPU when there is one, CPU share on the
     software adapter, CPU share for scripts;
  4. prints a verdict against the [budget in ADR 0024](0024-shader-wallpapers.md#safety)
     and exits non-zero when over it. `--json` gives the same for agents.
- `asciimural skill install` writes the skill `asciimural-wallpaper` to
  `~/.agents/skills/` (pi, Codex and other Agent Skills tools) and
  `~/.claude/skills/` (Claude Code). The skill is compiled into the binary,
  so it always describes the format and API of the installed version.
  `--print` shows it, `--dir PATH` writes it elsewhere.
- `set` and the app's import run the same budget check (`--force` skips it
  in `set`).

### The skill

Source in `skills/asciimural-wallpaper/` in this repository, in the Agent
Skills format (`SKILL.md` plus reference files). It contains:

1. How to pick the kind: a picture → `static`; a finished animation →
   `frames`; a per-cell formula, with or without memory → `shader` (the
   default); game logic, keyboard or text → `script`.
2. The shader reference ([`docs/shader-api.md`](../shader-api.md)) and the
   script reference ([`docs/script-abi.md`](../script-abi.md)).
3. A gallery of 6–8 working shader wallpapers, each showing a different
   technique (Plasma, Rain, Stars, Fire, Planet, Tunnel, a memory example,
   mouse waves). They live in `examples/shaders/`; CI runs `check` on every
   one, so the skill never teaches broken code.
4. Performance rules: what costs (noise octaves, loops, many `prev` reads),
   what is cheap, how to read `check`'s numbers and fix an over-budget
   shader.
5. The loop: `new` → write → `check` → look at the PNGs → fix → `set`.
6. Taste defaults, used only when the user asked for nothing specific: a
   dark background, slow calm motion, no flashing, a quiet center where
   windows and icons sit, soft mouse reactions. What the user asks for
   always wins.

### Exam

`docs/authoring-eval.md` lists 5–6 requests ("rain", "an aurora that
follows the mouse", "Conway's life with memory", ...). Before changing the
skill and before a release, maintainers give each request to Claude Code and
Codex in a fresh `asciimural new` folder and record: did `check` pass within
two attempts, how many tries, and does the picture look right (judged by a
person from the PNGs). Repeated failures in one place mean the skill or the
API changes. This is a maintainer test, not something users run, and not in
CI: it needs paid model access.

## Consequences

- Every format or API change updates the skill, the gallery and the exam in
  the same pull request.
- `check` becomes part of the public CLI surface and its `--json` output a
  stable interface for agents; changes to it are versioned like the IPC.
- Nothing in the product calls a model.
