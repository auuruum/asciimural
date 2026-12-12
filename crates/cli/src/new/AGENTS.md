# {{name}}: an asciimural wallpaper

This folder holds one asciimural wallpaper, `{{file}}`: a live ASCII-art
desktop background. Use the `asciimural-wallpaper` skill (in
`.agents/skills/` and `.claude/skills/`) for everything about writing it.

- Edit `{{file}}`. Keep it one file; asciimural reads nothing else.
- After every change run `asciimural check {{file_arg}} --json`, then look at
  the PNGs it lists. Done means exit code 0 and frames that show what was
  asked for.
- `asciimural set {{file_arg}}` puts it on the desktop. Do that only when the
  person asks.
- `{{stem}}-check/` holds the check's frames; it is safe to delete.
