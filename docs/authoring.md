# Writing an asciimural wallpaper

You need the installed `asciimural` binary, not a running daemon. A shader
is a single text file. Use a release build for representative cost numbers.

```sh
asciimural new horizon
cd horizon
asciimural check horizon.asc --watch
```

Open `horizon.asc` in your editor. Change the header and the WGSL below
`@wgsl`. Save, then open the PNGs in `horizon-check/`. Stop watching with
Ctrl+C. For example, change the speed range in `[params]` and the wave
formula in `cell`. No separate compilation step is needed. The
[shader reference](shader-api.md) lists all inputs and helpers.

Choose `static` for one drawing, `frames` for a prepared animation, or
[script](script-abi.md) for Rust/Wasm, especially when you need keyboard
input. Use a [memory shader](../examples/shaders/ripples.asc) for effects
like waves that evolve with each frame.

## Preview and measure

```sh
asciimural check horizon.asc --out frames --json
asciimural render horizon.asc --time 2 --cursor 640,360 --size 1280x720 --out still.png
```

- `check` renders at 1280×720. The five shots are `t0`, `t2`, `t5`,
  `mouse` (center at 2 s), and `click` (0.3 s after a centered press).
  A memory shader is replayed from the beginning, not sought directly.
  `render` refuses requests requiring more than 14,400 state transitions.
  The pointer is held at the requested position throughout a replay.
- Both commands take `--adapter software|gpu|any` and `--character-size`
  (6–24). For PNGs, `render` defaults to software and `check` to any
  (hardware preferred). `render` prints the adapter a shader ran on.
  An explicit choice never falls back to the other class and ignores the
  user's `gpu` setting; without one, `check` uses the GPU that setting
  chooses. For Mesa package names see [config](config.md).
- Cost is measured separately at 1920×1080 with 12 px characters, header
  defaults and the declared fps. Hardware: 2 ms/frame. Software and Wasm:
  5% of one core. Adapters that aren't available are reported as notes;
  a shader needs at least one. `--adapter software` opens no GPU, so only
  the software cost is measured; the others measure both. Static and
  frames have no compute test.
  Look at the images even when the numbers pass.
- Exit codes for a single check: **0** ok, **1** invalid or could not
  render/measure, **2** over budget. Watch mode reruns on changes, including
  after a failure. The daemon separately watches files already in use.

When ready, drag the file into the app to copy it to the library, or run
`asciimural set horizon.asc` to use the original path. Both check cost.
`set --force` skips the preflight, **not** shader validation or the runtime
guard. Only open trusted shaders: validation cannot bound execution time.

## JSON contract, version 1

`asciimural check FILE --json` writes one object to stdout. Fields may be
added in this version. Consumers should check `check` before decoding.

| Field | Meaning |
|---|---|
| `check` | integer 1 |
| `file`, `name`, `kind`, `fps` | path, title, kind and requested fps; unavailable metadata is null |
| `ok`, `verdict` | boolean and one of `ok`, `invalid`, `over budget` |
| `warnings`, `errors` | arrays of strings, with file locations where available |
| `frames` | completed shots: `path`, `time`, `cursor` (pixel pair or null), `click_age` (seconds or null), `about` |
| `cost` | null if not reached; otherwise `screen`, `character_size`, `grid`, `fps`, three measurements, `notes` and `over` (string lists) |

The measurements are `gpu_ms_per_frame`, `software_percent_of_core` and
`script_percent_of_core`. Each is null or an object with `on` (adapter or
runtime), numeric `value` and `budget`, and boolean `ok`.

## With a coding agent

`new` writes local instructions and the version-matched
[skill](../skills/asciimural-wallpaper/SKILL.md) under both
`.agents/skills/` and `.claude/skills/`. Open the new folder in your agent.
No network call, model or API key is part of asciimural.

For existing projects, `asciimural skill install` installs under the same
two directories in your home folder. `--dir PATH` targets a single skills
directory; `--print` prints SKILL.md without writing anything. Reinstall
after upgrading to keep the reference and gallery current.
