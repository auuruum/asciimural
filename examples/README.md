# Examples

Example wallpapers in the [`.asc` format](../docs/asc-format.md). They also
serve as the built-in wallpapers and as inputs to the golden-image tests.

What will be here:

- **Milestone 1:** `static` and `frames` examples, for example a still
  picture and the fire and donut animations.
- **Milestone 3:** script wallpapers (`planet`, `fire`) as small Rust crates,
  each with its packed `.asc` file built by `asciimural build`.

Try one with `asciimural render examples/<name>.asc --out frame.png --size 1920x1080`
once rendering lands.
