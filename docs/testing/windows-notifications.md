# Windows wallpaper warnings (#43)

The daemon uses Windows' existing notification-area icon for wallpaper
warnings. It needs no Start menu shortcut, AppUserModelID, or registration
for toast activation. This works the same way for installed and portable
copies. Turning off **Tray icon** removes this delivery channel, not the
warnings in **Screens**. Windows can also suppress the banner; a request
accepted by Explorer is not proof that the user saw it.

## Automated coverage

Headless Host/IPC tests inject delivery outcomes and rendering costs. They
check per-wallpaper deduplication (including errors on multiple screens),
a fresh daemon session, unavailable/refused delivery, and independent screen
status. The fixed-state Screens test checks that the affected screen still has
a reason and remedy and that a healthy screen showing the same wallpaper
does not inherit them. Automated tests do not send notifications, register
an icon or toast, or use a real desktop.

## Native checklist (pending: Windows 10 1809+ and Windows 11)

Use a disposable Windows account with no personal asciimural process, one
installed test copy and one portable test copy. Run only one daemon at a
time. Don't capture the desktop. Record the SHA, OS build, adapter, observed
banners and screen status separately from automated results.

1. With the installed copy, enable Windows notifications and the
   asciimural tray icon. Close the manager. In scratch settings, assign a
   nonexistent `.asc` file to one screen and a built-in wallpaper to
   another. Expect a Windows warning naming only the affected screen.
   Click it to open the owning manager (or open it from the tray), then
   open **Screens**. Select the affected screen: it should explain the
   failure and how to recover. The healthy screen should keep playing.
2. Assign the same bad path to both screens or reapply it during that
   daemon lifetime. Both affected screens should report their own error
   without another notification. Quit and restart the daemon with the
   bad assignment; a fresh session should warn again.
3. Exercise the live shader guard on an otherwise healthy screen. In the
   scratch config select a WGSL wallpaper on a Windows machine with WARP
   and force `renderer = "cpu"` for that screen. Use an expensive but
   bounded valid WGSL scene known to exceed the software budget on that
   machine (see [the budget](../shader-api.md#cost-and-limits)); select it via
   the scratch config to exercise live playback rather than the import
   gate. Confirm using `resources` and **Screens** that it actually
   slows down or stops due to budget, not adapter unavailability. Expect
   one warning when it slows down and one critical warning when it stops
   ([ADR 0037](../adr/0037-notification-escalation.md)), nothing more.
4. Repeat a fresh failure with Windows notifications off, in Do not
   disturb/Focus assist, and with **Tray icon** disabled. Check that the
   manager still gives the screen-specific warning and remedy and that
   playback/IPC continue. Restart Explorer with the tray enabled and
   check a new wallpaper can warn after the icon comes back; missed
   warnings must not replay.
5. Quit the installed copy and repeat with the portable copy, using its
   own scratch data. Verify the warning opens that copy's manager, not
   the installed manager. Compare before/after Start menu shortcuts,
   installed profile data, PATH and startup entries: no changes from
   warnings. Repeat with the portable tray disabled; it must not create
   an icon, shortcut or toast registration to send a warning.
