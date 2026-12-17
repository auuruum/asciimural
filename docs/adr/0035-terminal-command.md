# 35. The terminal command: recorded, reversible and never assumed

- Status: accepted
- Date: 2026-12-17
- Related: [0014](0014-autostart-tray.md), [0029](0029-portable-profiles.md)

## Context

Users want to type `asciimural` in any terminal. Each OS puts commands on
PATH differently. Windows keeps a per-user `Path` value in the registry
that people and installers also edit. Linux and macOS have no per-user
PATH setting: a user bin folder is on PATH on some systems, and otherwise
only shell startup files can add one. Removing something asciimural didn't
add, or something a user has since edited, would break their setup.

## Decision

The terminal command is off until the user turns it on (Settings, or
`asciimural path add`). Settings, the CLI and the Windows installer use the
same code, `asciimural_platform::cli_path`.

- **Windows:** append this copy's folder to the end of `HKCU\Environment`
  `Path`, so it never shadows another program. Keep the value's type
  (`REG_SZ` or `REG_EXPAND_SZ`) and every other character. Record the exact
  segment, and whether the value was created, in
  `HKCU\Software\asciimural\CliPath`. Broadcast `WM_SETTINGCHANGE`, bounded.
- **Linux and macOS:** link `asciimural` into the user's own bin folder
  (`$XDG_BIN_HOME`, `~/.local/bin` or `~/bin`) when one is already on PATH.
  Otherwise use `$XDG_BIN_HOME` or `~/.local/bin` and add a few marked lines
  for the user's login shell: `.bashrc` (`.bash_profile` on macOS),
  `.zshenv`, or a separate fish `conf.d` file. Other shells, linked or
  shared startup files and folders other users can write to are refused
  with an explanation. Record every link, folder and line in the installed
  profile (`cli-path.json`).
- A change is recorded when it is made. Removal undoes only recorded
  changes that are still exactly as made. Something already there is never
  claimed, even when it runs this copy. Duplicated or edited entries are
  left alone until the user fixes them by hand; entries removed by hand are
  no longer ours.
- Portable copies never read or change it (ADR 0029).

## Consequences

- Turning it off restores what was there before, including edits made
  since, but not edits made inside asciimural's own lines.
- A GUI app may not see the PATH that shells see, so Settings can say "open
  a new terminal" when one already works.
- Folders asciimural made are removed only while empty. The Windows record
  key's parent, `HKCU\Software\asciimural`, stays.
