# Windows integration audit: app, CLI and profiles

Baseline: `f4300f9`. Source inspection only, not a Windows runtime test.

## One executable: a decision for older Windows

[ADR 0004](../../adr/0004-one-binary.md) and [the entry point](../../../crates/asciimural/src/main.rs)
share an executable. [CLI dispatch](../../../crates/cli/src/lib.rs) opens the
app only without a subcommand. Preserve that distinction: authoring, help,
JSON output and diagnostics must not acquire the app lock or start a daemon.

Microsoft's [console allocation policy](https://learn.microsoft.com/windows/console/console-allocation-policy)
supports a console executable with a `detached` manifest **from Windows 11
24H2 (26100)**. Explorer can then launch it without a console while shells
still wait for completion. A GUI-subsystem executable is not an equivalent
fix: [PowerShell](https://github.com/PowerShell/PowerShell/blob/60ff39ac44a0cc6a12879e0b14ad8cb3d9967e85/src/System.Management.Automation/engine/NativeCommandProcessor.cs#L891-L906)
can background the last command, breaking `new` followed by `cd`, exit
codes and scripts. [FreeConsole](https://learn.microsoft.com/windows/console/freeconsole)
detaches **after** allocation; it cannot guarantee no initial flash.

Owner decision: tolerate that flash on older systems or approve a separate
launch mechanism there. [CREATE_NO_WINDOW](https://learn.microsoft.com/windows/win32/procthread/process-creation-flags)
can suppress a console for child processes we spawn, not an arbitrary
Explorer double-click. Verify Explorer, PowerShell and cmd on both sides
of build 26100: `new test`, immediate file access, invalid input, redirected
`check --json`, exit status and Ctrl+C in `--watch`. Check that an app
launch from a terminal never hides the user's existing console.

## Profile isolation and lifecycle

- [Daemon startup](../../../crates/daemon/src/lib.rs) resolves config and
  library separately. `daemon --config` changes only the former. [IPC](../../../crates/ipc/src/endpoint.rs)
  independently resolves the runtime directory; [Windows](../../../crates/ipc/src/endpoint/windows.rs)
  names the pipe using the SID and a hash of the directory. A distinct
  profile avoids IPC collisions but does **not** prevent two profiles from
  drawing on the same desktop.
- Proposal: resolve installed vs portable from the executable directory,
  never the working directory. Share that resolution across CLI, UI,
  daemon and tray, including offline import/list. Keep scratch IPC overrides
  and user isolation. Reserve desktop ownership independently per user
  session before drawing. Never redirect a portable client to the installed
  daemon. Test parallel starts, read-only media, spaces and Unicode paths.
- [UI connection loop](../../../crates/ui/src/remote.rs) retries, supports
  manual Start and handles Quit. [App lock](../../../crates/ui/src/lib.rs)
  rejects duplicate launches but does not raise an existing window. On GUI
  startup distinguish an absent daemon from a busy pipe, permission error
  or incompatible protocol. Only attempt automatic launch once, not every
  reconnect. Check Quit during startup and recovery after failed launch.
- [Autostart](../../../crates/ui/src/autostart.rs) lives in the UI and is
  stubbed on Windows; [tray](../../../crates/daemon/src/tray.rs) lives in the
  daemon. Share the login-entry logic below both. Tray Quit is local; the
  [IPC request set](../../../crates/ipc/src/lib.rs) has no quit request.
  Upgrade and uninstall need a scoped shutdown path, not killing processes
  by file name. Preserve settings, unrelated PATH entries and other profiles.
- [Notifications](../../../crates/daemon/src/notice.rs) already deduplicate
  per wallpaper, but [delivery](../../../crates/platform/src/notify.rs) only
  logs on Windows. The [classic desktop toast route](https://learn.microsoft.com/windows/win32/shell/enable-desktop-toast-with-appusermodelid)
  needs a Start shortcut with an AppUserModelID. Do not silently install
  one for portable or shortcut-free profiles. Test a [notification-area](https://learn.microsoft.com/windows/win32/shell/notification-area)
  fallback where a tray exists; preserve the in-app warning when delivery
  is suppressed. Verify both tray-off and shortcut-free installs.

## Read-only diagnostics and test coverage

- Do not use [Settings::open](../../../crates/daemon/src/settings.rs),
  the UI library watcher or app lock for `doctor`: they can create files.
  Read bounded config text and use [Config::parse](../../../crates/core/src/config.rs).
  Use [timed IPC requests](../../../crates/ipc/src/client.rs) without binding.
  Distinguish missing, invalid, unavailable and not tested. Do not equate
  offline authoring with a broken install.
- Use one allowlisted report for CLI, JSON and Settings. Never copy raw
  settings, paths, command lines or error strings into exports. Test with
  identifying strings in malformed input. Keep diagnostics usable when
  [Settings](../../../crates/ui/src/settings.rs) disables editing. Update
  [design](../../design.md) before UI work. Check read-only behavior on
  Linux, Windows and macOS with missing config, missing IPC and failed GPU.
- [Process metrics](../../../crates/platform/src/process.rs) lack Windows
  CPU time. [Cost checks](../../../crates/daemon/src/budget.rs) then use wall
  time; [live reporting](../../../crates/daemon/src/live.rs) substitutes zero
  for missing CPU and memory. Verify actual Windows measurements before
  trusting performance results.
- Extend the existing binary [authoring](../../../crates/asciimural/tests/authoring.rs)
  and [IPC](../../../crates/asciimural/tests/ipc_cli.rs) tests. The former
  replaces the generated shader with a static example for the successful
  check. Also exercise the unchanged template on Windows. [App launch](../../../crates/asciimural/tests/app_launch.rs)
  and [offline import](../../../crates/asciimural/tests/import.rs) currently
  only run on Linux. A green Windows build alone cannot verify these flows.
