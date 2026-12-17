# Windows notification-area icon (#32)

## Automated coverage

The tray handler and registration tests cover current menu state, repeated
commands, disabled and re-enabled tray state, shell restart and bounded
retries. Local IPC tests exercise delivery to only the owning profile and
failure when its daemon is unavailable. The manager lifecycle tests cover the
shared Quit signal. These tests do not establish native Explorer behavior.

## Windows 10 1809+ and Windows 11 (pending)

Use a disposable Windows account or desktop session with no personal
asciimural process, one installed test copy and one portable test copy. Use
`status`, `resources`, logs and visual checks; do not capture the desktop.

1. Start the installed copy. Check for one icon (including taskbar overflow).
   Minimize the manager and primary-click the icon: the same manager should
   restore and raise. Repeat with keyboard activation and the menu's **Open
   asciimural**. Close the manager, then double-click the icon: one manager
   should open, with the original daemon PID unchanged.
2. Open the menu by right-click or the keyboard context-menu key. Cancel with
   Escape and by clicking away. Reopen after pausing or resuming from the CLI
   or manager: expect the opposite action in the menu. Use **Pause**,
   **Resume** and **Next wallpaper** several times; compare playback and
   selection with `status` and the manager.
3. Toggle **Start with Windows** from the tray and compare with Settings.
   Change it from Settings and reopen the menu to check the checkmark. Check
   the blocked state in Windows Settings or Task Manager, and the disabled
   entry in the portable copy (see [login tests](windows-login.md)).
4. Disable **Tray icon** in Settings: the icon should disappear, but playback
   and IPC must continue. Restart Explorer from Task Manager: no icon while
   disabled. Re-enable and repeat by saving `tray = false` under `[system]` in
   the scratch config while the tray menu is open (use a delayed write). The
   menu should dismiss and the icon disappear. Re-enable; expect one icon.
5. With the icon enabled and the manager closed, restart Explorer again. One
   responsive icon should return without a new daemon. Check Open and playback
   after recovery. Repeat while paused; recovery must preserve manual pause.
6. Launch the portable manager while the installed daemon owns the desktop.
   Open from the installed tray must target the installed manager, not the
   portable one. **Quit asciimural** must stop the installed daemon and manager
   only, even when paused, and leave the installed login state unchanged.
   Repeat with the portable copy owning the desktop; its tray must not control
   the installed manager or change login startup.

Record the tested SHA, OS version, and native observations separately from
compilation and automated results. A cross-target lint or Windows Server run
is not a Windows client desktop result.
