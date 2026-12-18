# Single-executable console checks (#21)

## Agreed seams (before implementation)

- Shipped binary through cmd, Windows PowerShell, PowerShell 7 when installed,
  and POSIX sh on Unix: catches synchronous completion, Unicode/space quoting,
  pipes, redirected JSON, separate error streams and exit codes. Cannot prove
  Explorer window visibility or real keyboard Ctrl+C delivery.
- Binary watch mode with real file edits and OS interruption on Unix: catches
  repeated output and cancellation leaving no child. Misses Windows console
  control-event delivery, which remains in the native checklist.
- Platform process-launch boundary (ticket criterion: GUI children have no
  consoles): a real Windows child probes its console attachment, including
  manager-only release and a shared parent console. GUI children use
  `DETACHED_PROCESS`: `CREATE_NO_WINDOW` can still leave a private console
  attached. The probe checks for zero attached processes and verifies that
  redirected stdout still works for diagnostics. It cannot verify visible
  Explorer timing.
- Windows shipped PE image: catches a GUI subsystem regression and a missing
  embedded detached-allocation manifest. Cannot prove an OS honors the policy.
- Existing offline binary commands with an isolated IPC endpoint: catches an
  unexpected daemon connection/start affecting their observable result. Does
  not prove GUI startup, login registration or profile ownership (other tickets).

No UI or rendering changes are intended; snapshots and hot-path measurements
are not applicable. Shell tests do not replace Windows client desktop checks.

## Local evidence

On the Linux implementation host:

- Passed: formatting; targeted CLI/platform/UI/binary Clippy with warnings
  denied on Linux and `x86_64-pc-windows-msvc` (including Windows test sources).
- Passed: real POSIX shell and watch-interruption tests, existing authoring,
  CLI unit, UI autostart, app-launch and IPC CLI tests. The unchanged generated
  shader produced five 1280×720 PNGs; all five were inspected offscreen.
- The initial Windows binary test attempt stopped at missing `link.exe`, not
  at an assertion. Native Windows red/green execution is **not established**.
  The shell additions provide regression coverage of existing working behavior;
  they were green on their first Linux run.
- Windows-only PE/console/shell tests are compiled by targeted MSVC Clippy but
  were not executed. A zero-test Linux result for those files is not evidence.
- macOS targeted Clippy was attempted but blocked in a dependency's C build:
  the local `cc` does not accept `-arch` or `-mmacosx-version-min`. Native macOS
  shell tests remain pending. No Cargo profile, job or target-directory overrides
  were used. Full workspace/prepush checks belong to the milestone coordinator.

## Native checklist (not yet run)

On Windows 10 1809+ and Windows 11 before/after 24H2, use a standard account:

- Double-click the EXE; no persistent console. Before Windows 11 24H2 a brief
  initial flash is accepted. Close the manager without ending playback.
- Start the manager from cmd and PowerShell: the existing terminal stays visible.
- Start the daemon from the manager: no extra console, including on older OSes.
- Run the automated shell tests; also try `new` followed immediately by `cd`,
  invalid arguments, `check --json > report.json 2> errors.txt`, pipelines and
  `$LASTEXITCODE` / `%ERRORLEVEL%` in a directory with spaces and Unicode.
- Run `check FILE --watch`, edit once, then Ctrl+C. The shell prompt returns,
  no orphan remains and a subsequent command works. Do not start a live wallpaper
  for this check; inspect only the generated offscreen PNGs.

Native console visibility and Ctrl+C checks remain unverified on this Linux host.
