# Verifying offline doctor (#44)

- **Shipped binary + scratch profile:** checks text/JSON, exit codes,
  profile isolation, redaction, and whether missing or existing app state
  changes. This does not observe every OS operation or prove write denial
  on a filesystem that ignores permissions.
- **Shipped binary + real local IPC:** controlled socket/named-pipe peers
  check the read-only request, matching and mismatched versions, and a
  silent peer. This does not test the daemon's desktop, a GPU or a busy
  real desktop session.
- **Native process/I/O trace:** observes process creation, writes and
  network attempts by the shipped binary. A network-disconnected VM by
  itself only proves that the operation can complete offline.

## Automated

Run `cargo test -p asciimural --test doctor` on Linux, Windows and macOS.
The tests need no desktop or daemon; only their test peers bind local
endpoints. Use an ordinary user and a filesystem that enforces permissions.

## Native verification

Run with a disposable user or VM and a copy of the binary in a path with
spaces and Unicode. Use a fresh `portable.flag` beside it and set
`ASCIIMURAL_RUNTIME_DIR` to an absolute, private scratch location to keep
it away from a real daemon.

1. With no `data/`, run `doctor` and redirect `doctor --json` outside the
   profile. Confirm exit 0, `config` and `library` are `missing`, `ipc` is
   `offline`, and neither data nor runtime state is created.
2. Add `data/config.toml` containing `renderer = "private-name"` and put a
   file with a different secret in `data/wallpapers`. Expect exit 1 and
   `config: invalid`, neither secret nor any other private path in either
   report, and no change in file contents, modification times or entries.
3. Replace the settings with valid TOML and repeat on read-only media or
   with writes denied to the test account. On Windows use a real ACL, not
   the directory Read-only attribute. Expect exit 0 with readable config
   and library checks, no writes, and no fallback to installed settings.
4. Observe these runs with a process and I/O tracer (e.g. Linux `strace`,
   Windows Process Monitor, or macOS System Trace). Look for no child
   process, profile write, registry mutation or Internet socket activity;
   only the path and read operations needed for the report. Terminal output
   and a user-requested shell redirection are not profile writes. If
   checking an online daemon, the only application request is local IPC
   `status`. Do not capture the desktop.

Record the OS/version, test command and trace findings separately from
compilation, cross-lint and CI results. A Windows Server runner is not a
Windows 10 or 11 desktop check.
