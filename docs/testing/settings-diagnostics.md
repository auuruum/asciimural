# Verifying Settings diagnostics (#46)

- **Fixed-state app, frozen previews, 1280×800 offscreen:** Settings can
  run and display the report offline and with broken settings. Exercise
  the buttons and the export dialog without touching a real clipboard or
  opening a desktop window. This does not verify OS clipboard delivery.
- **Shipped `doctor` and `doctor --json` plus the fixed-state app with the
  same scratch profile:** compare what appears in Settings and what gets
  copied and exported with both command formats. Sensitive fixtures catch
  leaks from settings, paths and probe errors, not every possible native
  probe or filesystem side effect. See [the doctor checklist](doctor.md)
  for native process and I/O traces.

## Automated

```sh
cargo test -p asciimural-ui --test screens
cargo test -p asciimural --test doctor
```

Run on Linux, Windows and macOS. The Settings snapshot changed only to add
Run diagnostics at the top; the new snapshots cover results, the export
confirmation and a failed export with the report still visible.

## Native checklist

Use a disposable portable copy with a scratch profile and no daemon.
Run these checks on Linux (Wayland and X11), Windows 10 and 11, and macOS.

1. Open Settings; use **Run diagnostics** with a malformed `config.toml`.
   Check that the app stays responsive and explains both invalid settings
   and offline IPC. Compare with `asciimural doctor` and `doctor --json`
   from this copy. No settings should be changed or daemon started by
   diagnostics. The app's normal startup is separate from this action.
2. Use **Copy report**, then paste into a local editor. Check that the text
   matches `asciimural doctor` and omits the private config path, values
   and raw settings error shown elsewhere in the app.
3. Choose **Export report** and cancel; nothing should be written. Try a
   destination with a missing parent directory or an existing file; the
   error should leave the report available and not overwrite anything.
   Save to a new file in a writable folder (include spaces and Unicode in
   the path). The resulting text should match the copied report.
4. Verify that Settings' login control and ordinary playback settings
   behave as before. No desktop screenshot is needed.
