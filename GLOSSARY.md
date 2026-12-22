# asciimural

asciimural separates wallpaper playback from the tools used to select and
author wallpapers.

## Language

**Profile**:
The settings, wallpaper library and local control endpoint used together by
an app, its CLI and its daemon. An installed copy uses the user's installed
profile; each portable copy uses its own profile.

**Desktop ownership**:
One daemon's exclusive right to present asciimural wallpaper on a desktop.
Independent of which **Profile** that daemon uses.

**Terminal command**:
The per-user setup that lets a terminal run `asciimural` from any folder:
this copy's folder on the Windows user PATH, or a link in a user bin folder
plus, where needed, marked shell startup lines on Linux and macOS. Off
until the user turns it on; asciimural owns only what it recorded making.
