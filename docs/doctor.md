# Offline diagnostics

Run `asciimural doctor` for a readable report, or
`asciimural doctor --json` for automation. Run the executable for the copy
you want to check: an installed copy inspects the installed profile, and a
copy with `portable.flag` inspects its own profile, not the current working
directory.

In the app, open **Settings → Run diagnostics** even if playback is offline
or `config.toml` is broken. Use **Copy report** to paste the sanitized text
into a bug report, or **Export report** to save and attach it. Export asks
for the full path to a new file in an existing folder; it does not overwrite.
Copy and export contain the same readable report as `asciimural doctor`,
not other messages shown in Settings.

Doctor does not start the app or daemon, create missing files or
directories, try writing to test permissions, fix settings, or make
Internet requests. It reads local profile metadata and settings and, if
the daemon is available, sends one read-only status request over
[local IPC](ipc.md). Connection and reply share a two-second budget. The
settings read is capped at 128 KiB plus one byte to detect oversized
files; system filesystem calls are subject to OS and filesystem latency.
It does not load wallpapers or test the desktop, displays or rendering.
A successful read does not prove that the profile can be written.

## Report format (version 1)

The JSON object contains only `version` (integer), `os` and `arch` (Rust
target names, such as `windows` and `x86_64`), and `checks` (array). Each
check has `id`, `state`, `severity` and `summary` strings, and a
`suggestion` string or `null`. Summaries and suggestions are fixed guidance,
not interpolated diagnostics. Reports omit paths, usernames, command
lines, settings values and contents, wallpaper names and sources, raw
errors, and the daemon's status payload.

| Stable check ID | What it checks | Possible states |
|---|---|---|
| `profile` | Resolves installed or portable settings, library and endpoint together | `ok`, `unavailable` |
| `config` | Reads the bounded UTF-8 settings file and validates it with the daemon's parser | `ok`, `missing`, `invalid`, `unavailable` |
| `library` | Checks whether the wallpaper directory can be read, not whether its wallpapers load | `ok`, `missing`, `unavailable` |
| `ipc` | Checks whether the local peer answers a compatible status request | `ok`, `offline`, `incompatible`, `unavailable` |

- `info`: a successful check, a fresh profile with missing settings or
  library, or an offline daemon. Offline is normal for authoring.
- `warning`: a check could not determine the result (e.g. permissions,
  a stalled or malformed peer, or a profile that could not be resolved).
  `unavailable` is not a pass.
- `error`: the profile could not be resolved, settings are invalid, or the
  daemon speaks an incompatible IPC version.

Exit status is **0** when the report has no error checks (warnings alone
do not fail), **1** when a check has severity `error` or the command cannot
produce a report, and **2** for invalid CLI usage. These rules apply to
both formats.

Use `version`, `id`, `state` and `severity` in tools rather than the
wording or check order. Version 1 accepts additive fields and check IDs;
consumers should ignore fields and checks they don't recognize. Breaking
schema or exit semantics require a new report version, independent of the
daemon IPC version.
