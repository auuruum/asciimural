# Terminal command (#33)

Contract: [cli-path](../cli-path.md), [ADR 0035](../adr/0035-terminal-command.md).

## Seams

- `cli_path::WindowsCli` over the `Environment` trait, with a fake registry,
  on every OS: value types, `%VARIABLES%`, empty and quoted entries, order,
  duplicates, replacements, external edits, removal by hand, other copies,
  permission failures, 32,767-character limit, Unicode. Doesn't verify the
  registry adapter or what Windows terminals see.
- The registry adapter (`cli_path::Registry::scratch`) against a scratch
  `HKCU\Software\asciimural-tests\…` key, Windows only: both string types,
  values longer than its first buffer, missing and unusual values, and the
  record. The real `HKCU\Environment` is never opened by tests.
- `cli_path::Unix` against temporary homes, PATHs and shells, Linux and
  macOS: bin folder on PATH, shell lines for bash, zsh and fish, existing
  links to this copy, replaced links, edited and duplicated lines, linked or
  hard-linked startup files, unknown shells, folders others can write to,
  read-only folders and files, long Unicode paths with quotes (checked by
  `/bin/sh`), other copies and a damaged record.
- The shipped binary with a cleared environment and scratch `HOME`:
  portable refusal on every OS, and on Linux and macOS `path add`, a new
  `bash` in another folder running this copy, and `path remove` keeping
  later edits.
- Settings with fixed daemon state: every state's switch, availability and
  hint, the read failure paragraph, and six 1280×800 snapshots
  (`terminal_*`). The system is never read: fixed apps have no profile.

## Native checklist (not yet run)

Use a disposable standard account or VM. Identify the tested SHA. Never use
a real user's environment.

1. Windows 10 and 11, installed copy in a spaced Unicode folder: Settings
   says what turning it on changes. Turn it on: one entry at the end of the
   user `Path` (check with `reg query HKCU\Environment /v Path`), type kept,
   no UAC. A new cmd, PowerShell and Windows Terminal tab in another folder
   run `asciimural --version`. Settings says a new terminal is needed until
   the app restarts.
2. Edit the user `Path` with the Environment Variables dialog around our
   entry, then turn it off: only our entry goes. Duplicate it by hand:
   Settings explains and the switch is disabled; nothing changes. Remove
   all copies by hand: the switch turns off.
3. Put another `asciimural.exe` earlier on PATH: Settings says it comes
   first. Turn it on from `asciimural path add` in a terminal and off from
   Settings: both agree within a second.
4. Linux (bash, zsh, fish; with and without `~/.local/bin` on PATH) and
   macOS (zsh, bash): the plan names the file; a new terminal finds the
   command; removal restores the startup file except for later edits.
5. Portable copy beside an installed one: disabled, never reads or changes
   the installed setup.

## Automated evidence

Checked on Linux against `feat/windows` at `8598a1e`, with default Cargo settings:

- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D
  warnings` and `cargo test --workspace` passed (454 tests, including 29
  `cli_path` policy/adapter tests, 2 binary tests and the Settings states).
  The SDK wasm build and `gen-examples --check` passed.
- `cargo clippy --all-targets --target x86_64-pc-windows-msvc -- -D warnings`
  for platform, IPC, UI, CLI and the binary passed. Compiling isn't running:
  the scratch-registry tests run only on Windows CI.
- macOS cross-lint wasn't run: the `aarch64-apple-darwin` target isn't
  installed on the build host. The Unix tests cover macOS bash through a
  flag. macOS CI is the first real run.
- Six new `terminal_*` snapshots were checked by eye. The existing
  `windows_login_*` and `windows_mouse_keyboard` snapshots changed on purpose:
  the System card now has the Terminal command row.

No real PATH, shell startup file or registry value was read or changed.
Native Windows, Linux-desktop and macOS checks from the checklist above
are still to do.
