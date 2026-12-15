# Native profile checks (#20)

Run on Windows 10 and 11 with a standard test user, and on a real Linux
Wayland session. Use a disposable user/profile or VM; don't use someone
else's config or library. No desktop screenshots are needed. The macOS
checks cover profile paths and offline work; its live backend is not
implemented yet.

1. Put the same binary in three directories: one without a marker and two
   with an empty `portable.flag`. Use spaces and non-ASCII characters in
   one portable path. From a different working directory, import a distinct
   named wallpaper with each binary and run `list`. Each listing and the
   corresponding app Library must contain only that copy's import plus the
   built-ins. Launch the same app twice: only that profile's window should
   be deduplicated.
2. Before playback, set the same absolute `ASCIIMURAL_RUNTIME_DIR` in the
   three test shells and app launch environment. Start the installed and one
   portable daemon concurrently using their full paths. Only one should
   draw; the losing invocation should exit with code 3 and explain that
   another profile owns the desktop. The losing copy's `status` and `pause`
   must not reach or affect the winner. Its app should explain the conflict
   when starting playback; use the Library and import another wallpaper
   while offline. No login entry, shortcut or PATH change should occur.
3. Stop only the winning daemon (Ctrl+C in its test terminal). Start the
   losing copy and verify it now draws and answers `status`. Repeat with
   the portable profile started first. Check that the ordinary config lives
   under `data/` for portable mode and in the OS user config directory for
   installed mode. Repeat one launch with `daemon --config FILE`: the
   override file, not the default config, should be used while the library
   and IPC remain unchanged.
4. With the desktop free, put a portable copy on read-only media or deny the
   test user directory writes (an ACL, not the Windows folder Read-only
   attribute). Leave one readable wallpaper in its library. `list` should
   still show that wallpaper, `import` should fail, and `daemon` should
   exit with code 4. Verify the app can browse offline and Start explains
   that the copy must move to a writable folder. Check that installed
   settings/library and login integration were not created or modified.
5. On Linux, also try two separate compositor sessions belonging to the
   same user with distinct test runtime endpoints. Each should be able to
   start its own daemon. On Windows, repeat in separate interactive
   sessions if available. Do not count offscreen checks or MSVC cross-lint
   as verification of native desktop behavior.
