# Manager launch and Quit (#30)

## Automated test seams

- **Shipped binary + local IPC:** exercises simultaneous launches and which
  profile receives activation or control, without opening a native window.
  This does not establish that the OS raises the window.
- **Daemon Host + local IPC:** drives output and shutdown with a headless
  desktop; observes the selected wallpaper, settings and the Quit event. This
  does not test Explorer attachment or a compositor's presentation order.
- **App offscreen + local IPC:** observes connection/launch outcomes, offline
  library usability, reconnect and viewport intent. Only native launch outcomes
  that cannot be made repeatable use a test substitute. This does not establish
  foreground permission or console visibility.

The startup tests substitute only native process creation/exit and desktop
availability; they still use real local IPC, profile paths and library loading.
Busy/incompatible peers speak the actual wire protocol. They catch accidental
respawn and misleading Start controls, but cannot prove Explorer foreground
permission or a launcher's activation-token delivery. The profile Quit test
runs the real settings writer and Host lifecycle, including Fire on a clean
profile, manager-close independence, pause, saved selection and another profile.

## Automated evidence and limits

The ticket checks use the worktree-local Cargo target with default settings:

- Library tests in IPC, platform, daemon, UI and CLI; endpoint integration tests;
  shipped-binary `app_launch`, `ipc_cli`, `import` and `portable` tests.
- All fixed-state UI screen tests with Mesa lavapipe. The three intentional new
  snapshots show Connecting, Busy and Incompatible with Start disabled and the
  offline library retained; existing snapshots are unchanged.
- Targeted all-targets Clippy on Linux and Windows MSVC. On macOS ARM64, IPC
  and platform Clippy can be checked here; the full daemon/UI/CLI check is
  blocked by Wasmtime's C build because the Linux host compiler lacks Apple
  `-arch` / `-mmacosx-version-min` support. It still needs native macOS CI.

No real user daemon or desktop was started or stopped for these checks.
Native focus, console behavior and presentation remain unverified. No render
hot path changed; activation uses a native directory watcher rather than a
polling timer, so it does not add periodic hidden-window repaints.

## Native checklist (not covered by cross-compilation)

Use a disposable OS account or desktop session with no personal asciimural
processes. Test two portable copies in separate writable directories (use
spaces and Unicode in at least one path). Do not point a test at a user's
existing profile or stop processes by executable name. Do not capture the
screen; check visually and use `status`, `resources` and logs as evidence.

1. On a clean copy, open the executable with no arguments. Verify one manager,
   one daemon and Fire on every output. Confirm `status` and check the manager
   and daemon PIDs with `resources`. Select another wallpaper and change a
   setting. Close the manager from its title bar: playback and the daemon PID
   must continue unchanged.
2. Reopen, minimize or hide the manager, then open the same copy again from the
   desktop launcher. Fire must not replace the saved selection; the same
   manager must be raised where the OS grants foreground activation. Repeat
   quickly from two launchers. Check that the PIDs did not multiply. Try Open
   from the tray, where available.
3. Open the other portable copy. Its manager should stay usable offline and
   explain desktop ownership, without controlling the first copy. Running
   `quit` from the second copy must not stop the first. Close the second
   manager and confirm first-copy settings and library are unchanged.
4. From the first copy, explicitly quit (using `asciimural quit` in the same
   profile, and separately the tray's Quit where available). Do this while
   paused as well as while playing. Both processes must exit without starting
   again; Start at login must be unchanged. Reopen and verify the saved
   wallpaper and settings.
5. End only the test daemon unexpectedly while its manager is open. The
   manager must remain open and offline, never respawn it in the background,
   and reconnect if the daemon is started explicitly. Confirm offline import
   and previews still work. With a copy whose data directory is read-only,
   check that automatic launch failure is explained without an installed-mode
   fallback.

Record builds, automated checks and native observations separately:

- **Windows 10 1809+ and Windows 11**: test Explorer launch and minimized
  foreground activation before and after the Windows 11 24H2 console-policy
  boundary. A manager-spawned child must not allocate a console. Run `quit`
  from cmd and PowerShell and check exit status. See the
  [Windows tray checklist](windows-tray.md) for tray-specific cases.
- **Linux Wayland**: check launch from a compositor launcher and a terminal,
  and tray Open where there is a StatusNotifier host. Check the activation
  token path on at least one launcher that supplies tokens. Recheck a desktop
  that doesn't offer layer-shell and confirm it stays offline. X11 playback
  is not implemented; run duplicate-window checks separately in an X11 session.
- **macOS**: verify launch/relaunch and minimize/restore in a real GUI session.
  The wallpaper backend remains unavailable; the manager must not spawn it,
  and offline library use should work.
