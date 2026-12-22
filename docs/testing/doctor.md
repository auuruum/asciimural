# Verifying offline and native doctor (#44, #45)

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
   Windows Process Monitor, or macOS System Trace). Expect only short-lived
   `native-doctor` children of the same executable, no daemon, profile write,
   registry mutation, or Internet socket activity. Terminal output
   and a user-requested shell redirection are not profile writes. If
   checking an online daemon, the only application request is local IPC
   `status`. Do not capture the desktop.

Record the OS/version, test command and trace findings separately from
compilation, cross-lint and CI results. A Windows Server runner is not a
Windows 10 or 11 desktop check.

## Native capability checklist (#45)

Capture text, JSON and exit status from the same scratch copy. Inspect only
local logs/traces and offscreen output, never the desktop or screenshots.

| Environment | Evidence to check |
|---|---|
| Native Wayland with `wlr-layer-shell` (e.g. sway or Hyprland) | Wayland responds, host protocol is advertised, current output modes appear, no surface is created. Check a GNOME session separately for `unsupported` rather than `failed`. |
| Local Xorg vs an SSH-forwarded or stale `DISPLAY` | Only the local socket is touched. If XRandR supplies active monitors they are reported, even though X11 playback is unsupported. Forwarding is left unprobed; socket/authentication failures are not a pass. |
| Windows 10 and Windows 11 standard Explorer | Record session, active paths, and an observed classic/raised slot or why evidence is incomplete. Check an existing locked or noninteractive session separately; no WorkerW creation, window, input capture, or profile/registry writes during doctor. If known, compare the installed copy's pre-existing login state to Startup settings, without changing it. |
| macOS Intel and Apple Silicon | Check WindowServer, active displays and Metal from a GUI Terminal. Compare an SSH/headless run without assuming permission denial. No permissions prompt; live wallpaper and managed login remain unsupported. |
| Headless or software-only graphics | With no configured desktop, or with `WGPU_BACKEND=noop`, check that CPU offline rendering remains available. Check hardware and software/compute evidence separately on an existing software-only setup; no device/surface or shader execution is verified by an enumeration. |

The Linux binary tests use isolated profile directories and a local Wayland
protocol peer to simulate a stalled registry and a native failure carrying
private text. They check both report formats, preserve IPC and graphics facts,
and never need a native compositor. Cross-target lint and headless automation
are not client desktop verification. Record the native results separately for
each environment above.
