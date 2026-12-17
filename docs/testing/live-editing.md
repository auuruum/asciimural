# Live editing and playback controls (#42)

## Automated seams

- `crates/daemon/src/edit_tests.rs` drives the real control thread, file
  watcher and IPC with a test host instead of a desktop backend. It covers
  valid, broken and repaired saves for all four kinds; bursts of saves;
  replaced folders and (Unix) symlinks; files edited while their screen is
  unplugged; `next`; direct source versus imported copy; and a restart.
- `the_app_other_clients_and_the_scenes_agree`, in the same file, connects
  the real app model to that daemon next to a second IPC client. It compares
  the app, the client, the config file and the parameters and effects in the
  drawn frame. The CLI sends the same requests; its argument handling is
  tested in `crates/asciimural/tests/ipc_cli.rs`.
- `crates/ui/src/remote.rs` and `preview.rs` cover a refused pause, a library
  file caught half written, and previews using the screen's own parameters.

These don't present anything on a desktop, and don't show how a native file
system or editor reports a save on an OS they haven't run on.

## Native checks

Repeat on Windows 10 (1809+), Windows 11, macOS 13+, and on Linux under
native Wayland and X11. Use a scratch config. Don't capture the screen.

- [ ] For one wallpaper of each kind, set by path: save a valid change, a
  broken one and a repair from a normal editor. The screen changes, then
  keeps the last working version with a warning in `status` and Screens, then
  recovers.
- [ ] Rename the file's folder away and put another in its place, then save
  in the new folder. On Windows, also confirm that Explorer and the editor
  can still rename and delete the folder while it is watched.
- [ ] Give a second monitor its own wallpaper, unplug it, edit the file and
  plug it back in. It shows the edit and keeps its override.
- [ ] With the app open, use the CLI and the tray or menu to select, go to
  the next one, pause and resume. The app follows; the app's changes show in
  `asciimural status`.
- [ ] Change effects and shader parameters in Customize and compare the
  preview with the screen. Restart the daemon: everything returns except
  pause.
