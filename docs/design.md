# asciimural design

This file is the source of truth for how the asciimural app looks and behaves.
Every UI change must follow it. If something here is wrong or missing, change
this file first in the same pull request, and say why.

The approved mockups are in `docs/design/mockups/` (`Gallery`, `Screens`,
`Customize`, `Settings`). They are HTML. Read them for exact values. They are a
reference, not code to port: the app is built in egui.

## Principles

1. **The wallpapers are the interface.** Live previews are the biggest thing on
   every screen. Chrome is quiet: black, grey and one accent.
2. **The accent comes from the wallpaper.** The selected or active wallpaper's
   color becomes the accent. Nothing else in the app is colored.
3. **What you see is what you get.** Previews are rendered by the same code as
   the real wallpaper (`asciimural-core`, plus a renderer). There are no fake
   preview images.
4. **No default egui look.** Every visible widget is styled or custom painted
   to match this file. Reviewers reject stock egui sliders, combo arrows, frames
   or fonts.
5. **Dark only.** There is no light theme, and none is planned.
6. **No AI-slop tropes.** No purple, no gradient washes, no glassmorphism, no
   emoji, no left-border "callout" cards, no drop shadows on cards. The one
   gradient allowed is the black scrim under text on the hero preview.

## Tokens

### Color

| token | value | use |
|---|---|---|
| `bg` | `#050505` | window background |
| `well` | `#000000` | preview wells, hero, screen diagram panel |
| `surface-1` | `#0b0b0b` | settings section cards |
| `surface-2` | `#111111` | segmented-control track (Customize) |
| `surface-3` | `#141414` | small header buttons, segmented track (Settings) |
| `selected` | `#262626` (Customize) / `#2e2e2e` (Settings) | active segment |
| `hairline` | `#161616` | header bottom border, card borders, row dividers |
| `border` | `#262626` | small button borders |
| `ghost-bg` | `rgba(255,255,255,0.08)` | secondary button fill |
| `ghost-border` | `rgba(255,255,255,0.16)` | secondary button border |
| `switch-off` | `#2a2a2a` | switch track when off |
| `text` | `#ededed` | primary text |
| `text-2` | `#a8a8a8` | secondary text, breadcrumbs, meta |
| `text-3` | `#8a8a8a` | captions, inactive tabs, hints |
| `text-disabled` | `#5c5c5c` | disabled items (Playlists tab until built) |
| `on-accent` | `#050505` | text and knobs on accent fills |
| `error` | `#ff6b6b` | a failed command, a broken settings file, a failed import |
| `accent` | dynamic | see below |

**Accent rules**

- Accent = the `accent` color declared in the selected wallpaper's `.asc`
  header. If it has none, use its dominant foreground color.
- Which wallpaper counts as "selected" on each screen:
  - Library: the selected tile.
  - Screens: the wallpaper on the selected monitor.
  - Customize: the wallpaper being edited.
  - Settings: the wallpaper on the primary monitor.
- Fallback when nothing is selected: `#ededed`.
- The accent must reach a contrast of 4.5:1 against `bg`. If it is darker,
  lighten it in OKLCH until it passes. Text on accent fills is always
  `on-accent`.
- The accent is used only for:
  - the active tab underline
  - the "mural" half of the wordmark
  - the status dot
  - the primary button fill
  - selection outlines
  - switch-on tracks
  - slider fill
  - the selected wallpaper's name in sentences ("DP-1 is showing **Planet**")

### Type

Bundled fonts (both SIL OFL 1.1, license texts shipped in `assets/fonts/`):
**Inter** (400, 500, 700, 800) for the interface, and **JetBrains Mono** (400,
600) for ASCII, labels, the wordmark and technical values. Never rely on system
fonts.

| role | font | size / weight | notes |
|---|---|---|---|
| hero title | Inter | 44 / 800 | letter-spacing −0.02em |
| page title | Inter | 32 / 800 | −0.02em (Settings, Screens sentence) |
| detail title | Inter | 30 / 800 | Customize wallpaper name |
| section title | Inter | 18 / 700 | "Library" |
| body, tabs, rows | Inter | 14 / 500 (labels) or 400 | |
| secondary | Inter | 13 / 400 | hints, buttons in tight spots |
| overline | JetBrains Mono | 11–12 / 400 | UPPERCASE, letter-spacing +0.08em ("NOW ON DP-1 + DP-2", "PLAYBACK") |
| meta | JetBrains Mono | 10–12 / 400 | kinds, monitor specs, paths, cell counts |
| wordmark | JetBrains Mono | 14 / 600 | `ascii` in `text`, `mural` in accent |
| ASCII previews | JetBrains Mono | per preview, line-height = font size | |

### Space and shape

- Header: height 56, horizontal padding 32, gap 28 between groups, gap 22
  between tabs. A 1px `hairline` bottom border.
- Page horizontal padding: 32. Vertical rhythm: 24 to 28 between blocks.
- Library grid:
  - columns: auto-fill, minimum tile width 300
  - gaps: 20 vertical, 16 horizontal
  - tile preview height 150
- Screens wallpaper strip: minimum tile width 176, preview height 84.
- Radii:
  - hero and diagram panel: 10
  - tiles and settings cards: 8–10
  - buttons: 8
  - segmented: outer 8, inner 6
  - small header buttons: 6
  - switches: full pill
- Minimum hit target: 44px tall for primary actions. Segments and small
  buttons are at least 34px.
- Selection: a 2px accent outline, offset 3px from the preview, with no fill
  change.
- Focus: a 2px `text` outline, offset 2px, on every focusable element.

## Components

- **Header**:
  - wordmark
  - tabs: Library · Screens · Playlists · Settings. Playlists is disabled
    (`text-disabled`) until that milestone. The active tab has
    `text` + a 2px accent underline; inactive tabs are `text-3`.
  - on the right: a status dot + text ("running on 3 screens", "paused"),
    then a Pause/Resume button (`surface-3`, `border`)
  - when the daemon is absent: "not running" and a Start button in the
    same place. While connecting or starting, disable Start.
  - when the endpoint is busy, denied or incompatible, distinguish that from
    absence in the status and explain it below the header. Never start a
    second daemon in these cases. Also explain unsupported desktops offline.
  - when a command fails: one line of `error` text left of the status, until
    the next action
  - if another profile owns the desktop or this profile can't start, show a
    wrapping `error` line below the header, aligned with the page content.
    Keep the local library and previews usable; leave Start available for a
    retry. Clear the message on retry or on connecting to this profile's daemon.
- **Hero** (Library):
  - a full-width `well`, height 330, radius 10, showing the live preview of the
    selected wallpaper
  - a bottom scrim (`#000` → transparent) carrying:
    - an overline: "NOW ON <screens>" or "NOT ON ANY SCREEN"
    - the title (44/800)
    - meta: kind · what it reacts to · fps
    - a primary button, "Set on all screens"
    - a ghost button, "Customize"
- **Tile**:
  - a live preview in a `well` (radius 8)
  - under it: the name (Inter 600) on the left, the kind in mono `text-3` on
    the right
  - selected: an accent outline. No hover lift and no shadow.
  - a hover brightens the name to `#fff`
- **Filter pills**: All · Static · Frames · Script · Shader. Each is a text button; the
  active one gets `#1c1c1c` fill + `text`.
- **Primary button**: accent fill, `on-accent` 700 text, radius 8, 44 tall.
- **Ghost button**: `ghost-bg` fill, `ghost-border`, `text` 500, radius 8.
- **Segmented control**:
  - a track (`surface-2` or `surface-3`, radius 8, padding 4)
  - segments are radius 6; the active one gets the `selected` fill + `text`,
    inactive ones `text-3`
- **Choice list** (a setting with too many or too long options for
  segments, like GPU names):
  - closed: a ghost button, 34 tall, with the current choice and `↓` (`↑`
    while open), on the right of its row
  - open: a `surface-3` track (radius 8, padding 4) under the row, inside the
    card and as wide as its content. It pushes the rest of the page down and
    never floats over it.
  - options are 34 tall, radius 6, text on the left and an optional mono note
    (`text-3`) on the right. The chosen one gets the `selected` fill +
    `text`, the others `text-3`. Picking one closes the list.
- **Switch**: 44×26 pill, accent when on, `switch-off` when off, knob 18px
  `on-accent`. The whole row is the label; the switch has an accessible name.
- **Slider**:
  - a thin track; the filled part is accent
  - the value is shown on the right of the label row in mono `text-2`
    ("10 px", "30 fps")
- **Settings section**:
  - a mono overline title
  - a `surface-1` card, radius 10, 1px `hairline` border, padding 0 20
  - rows separated by `hairline`, padding 14 0
  - each row: label (500) + hint (13, `text-3`) on the left, the control on
    the right, wrapping under on narrow widths
- **Screen diagram** (Screens):
  - when no screens are available, show the daemon's desktop error and
    recovery hint in place of the generic empty message, if known. Omit the
    click-a-screen caption until there is a screen to select.
  - a `well` panel showing the real monitor arrangement from the compositor or
    OS, scaled to fit, with gaps of about 10px between screens
  - each screen previews its assigned wallpaper. The diagram, tile labels,
    selection and actions follow the assignment immediately, even when a
    fullscreen window or Pause keeps the desktop on its previous frame.
  - each screen has a 1px `border` edge, so a dark wallpaper doesn't vanish
    into the well
  - the selected screen gets an accent outline (offset 4)
  - a mono label under each screen
  - caption: "ARRANGED AS IN YOUR COMPOSITOR · CLICK A SCREEN"
- **Breadcrumb**: mono 12 UPPERCASE `text-3`, for example
  `← LIBRARY / FIRE / CUSTOMIZE`.
- **Drop overlay**: while files are dragged over the window, the page dims
  to `#000` at 86% with a 2px accent outline (radius 10, inset 24) and
  "Drop .asc files to add them to the library" (Inter 18/700). After the
  drop, the result shows next to the library count (`text-3`, or `error`).

## Screens

1. **Library** (home):
   - header, then hero, then "Library" + count + filter pills, then the tile
     grid
   - clicking a tile selects it (hero and accent update)
   - double-click or Enter opens Customize
   - dropping `.asc` files onto the window imports them: valid files are
     copied into the library folder (never overwriting; files already
     there are skipped), and the Library tab opens. A bad file doesn't discard
     other files in the drop; report failures and the number successfully added
     next to the library count using the existing error treatment.
   - check scripts and shaders against the authoring budget before copying
   - script and shader previews use a fixed character size: 10 px in the hero, 8 in
     tiles, 7 in the screen diagram and 6 in the strip. At the real size a
     1080p screen shrunk into a tile would be a blur of 2 px characters.
     Everything else (colors, background, effects, fill/fit) comes from
     `[screens.default]`
2. **Screens**:
   - the screen diagram, then a sentence "<SCREEN> is showing <Wallpaper>"
     (title size) with "Use on all screens" (ghost) and "Customize" (primary).
     Say "will show" until the assigned wallpaper has drawn its first frame.
     If the daemon reports an error for that assignment, say "can't show"
     and keep the diagnostic visible. Don't carry the previous wallpaper's
     title or warnings over to the new one.
   - under each screen label show a short error-colored warning when heavy,
     broken or running the last good revision. Show the selected screen's
     full reason below the diagram, wrapping long diagnostics. For playback
     warnings, include a concrete next step for that screen (e.g. select a
     different wallpaper, fix the source, lower its cost in Customize, or
     change the renderer). If the warning needs a separate remedy line, use
     `text-2` below the reason. This stays visible whether or not a desktop
     notification appears.
   - if Windows can't uniquely identify a screen, show the same warning
     treatment and explain that it uses defaults. Disable its individual
     assignment and Customize actions; never save under a temporary label.
     Keep “Use on all screens” available. This also disables Library →
     Customize if the primary screen has a temporary label.
   - then the wallpaper strip; clicking a tile assigns it to the selected
     screen
   - each tile shows which screens use it (mono, `text-3`). If long output
     keys would crowd out the wallpaper name, show the screen count and
     reveal the full list on hover.
3. **Customize**:
   - a breadcrumb, then a large live preview on the left that reacts
     instantly to every control
   - the preview is the target screen at its real aspect, scaled down
     exactly, character size included
   - under the preview, a mono caption: the target screen and resolution,
     and the resulting grid ("320 × 108 CELLS · 30 FPS"; "STILL" for a
     static picture)
   - the target screen is the selected screen when opened from Screens, and
     the primary screen when opened from Library
   - the right column (320–380 wide), in this order:
     - wallpaper name and description
     - PARAMETERS (only when declared): in header order, stepped number
       sliders, a color swatch with hex value opening inline RGB sliders,
       switches and a segmented choice (dropdown list above four options
       or for long names). Reset to defaults resets just the parameters.
       Apply saves them by wallpaper, shared across screens.
     - TEXT: character size slider (6–24 px) and frame rate slider (1–60).
       Character size applies to scripts and shaders and frame rate to animated
       wallpapers; otherwise the control is disabled and a 12px `text-3`
       note says why
     - RENDERER: Inherit / Auto / GPU / CPU for this screen
     - LAYOUT · COLOR: Fill/Fit (disabled for scripts and shaders, which always cover
       the screen), then Wallpaper colors / One color (`#ededed`), then
       background swatches: Wallpaper's own, Black `#000000`, Ink
       `#0b0d14`, Graphite `#161616`, Ember `#140904`
     - EFFECTS · PERMISSIONS: switches for Glow, Ripple and Lens, and
       Keyboard input (off by default, with the focus-only hint). On Windows,
       show a disabled, off switch and explain that saved permissions are kept
       but Windows never sends wallpaper keystrokes. Neither Apply nor Reset
       edits permissions on Windows.
     - at the bottom: "Apply to <screen>" (primary) and "Reset" (ghost).
       Reset returns the controls to `[screens.default]`. Apply writes only
       what differs from `[screens.default]` to `[screens."<screen>"]`
4. **Settings**:
   - a centered column, max width 780
   - "Settings" title with a right-aligned ghost "Run diagnostics" button,
     then the subtitle "Changes apply instantly. The daemon never restarts."
   - Diagnostics stays available offline and with broken settings. Run it on
     demand, off the UI thread, and show progress while collecting. Show the
     shared doctor results in a `surface-1` card below the subtitle and settings
     warning: OS and architecture, check states (including unavailable), and
     wrapping summaries and next steps. Use mono captions for check IDs and
     states, `error` for errors, and neutral text for other results. Keep the
     profile and IPC checks visible. A ghost "Show native checks" button
     reveals the longer desktop, graphics and login results in the same card;
     collapse them by default for each new report. Copy and export always
     include all checks, regardless of what is expanded.
   - The report card has explicit "Copy report" and "Export report" ghost
     buttons and can be closed. Both actions use the same sanitized text as
     `doctor`; never include UI warnings or the displayed config path. Export
     asks for a full destination file path in a styled dialog, with Cancel and
     an explicit Save. Don't overwrite a file. Show success or a useful error
     without discarding the report.
   - sections:
     - PLAYBACK: pause behind fullscreen apps, save battery, frame rate cap
       (30/60/120/144)
     - RENDERING: Auto/GPU/CPU, with a hint that changes per choice. Auto:
       "GPU first for shaders; moves other busy screens to the GPU";
       GPU: "Vulkan, Metal or DirectX. Errors if unavailable"; CPU: "Shaders need a software adapter (unavailable on macOS)"
       GPU: a choice list, always separate from the renderer: Automatic,
       Power saving, High performance, then each GPU by name. The hint says
       what the choice means, or with the CPU renderer that it doesn't apply
       now. The names are those the app's own window already found; opening
       Settings never looks for GPUs, which would wake a sleeping one. A
       chosen GPU that isn't there stays in the list as "not found" and is
       never replaced by another choice. When a screen can't use the chosen
       GPU, an `error` paragraph under the row names the screens and the
       reason.
       (Added with the GPU setting: names don't fit a segmented control, and
       a refused GPU has to be explained where it is chosen.)
     - RESOURCES: read-only card refreshed once a second while Settings is
       open. Adapter, daemon and app CPU, RSS and video memory, then one
       row per screen with renderer, fps, frame times, adapter and warnings.
       Under a process, `text-3` mono captions give its local and non-local
       video memory and budget on each adapter it uses, or why there is no
       measurement. Under a screen, one names the adapter, graphics API and
       kind that really draw it; a screen drawn by the CPU alone has none.
       A `~` marks asciimural's own estimates (each screen's memory, and the
       daemon's where the driver reports nothing). Show an em dash for
       missing process measurements, not a misleading zero. Numbers older
       than five seconds, and screens that were unplugged, disappear rather
       than stay. Mono numbers, same hairlines and spacing as other
       settings. No new tab.
       (The captions came with GPU memory diagnostics: one unlabeled number
       mixed measurements with estimates, and only computers with several
       GPUs in use said which one drew a screen.)
     - MOUSE · KEYBOARD: Desktop/Everywhere/Off, with a hint per choice; allow
       keyboard input. On Windows, explain that only motion is added over apps
       and Off stops wallpaper mouse input. Keep the keyboard switch disabled
       and off even when the imported setting is on, with the same explanation
       as Customize.
     - SYSTEM: start at login (the app installs or removes the autostart
       entry, `docs/autostart.md`; daemon only, independent of playback).
       On Windows, read the actual per-user entry on opening Settings and
       while it is visible. Show off/on, portable, foreign or stale entry,
       Windows-disabled, and read/write failure states. The switch reflects
       ownership of the Run registration; when Windows disables execution, keep
       the registered switch on so it can still be removed, and explicitly say
       "Registered, but Windows disabled startup" in its hint. Never silently replace
       another copy's entry. Keep explanatory hints in the styled row; show
       native failures in a wrapping error-colored paragraph above the System
       card. Login startup stays usable with an offline daemon or broken config.
       Portable mode disables it without reading the installed entry.
       Terminal command (after Start at login): lets terminals run
       `asciimural` from any folder (`docs/cli-path.md`). Off until the user
       turns it on. While off, the hint says exactly what turning it on will
       change (the folder added to the user PATH, the link made, the shell
       startup file edited), so flipping the switch is informed consent. Read
       the actual state on opening Settings and once a second while visible.
       The switch shows whether asciimural set it up for this profile. Hints
       cover ready, open a new terminal, another `asciimural` coming first,
       already available without asciimural's help, another copy's setup,
       leftovers of a copy that no longer exists (removable), a setup edited
       outside asciimural and a case that can't be set up safely (both
       disabled, saying what to fix by hand), and portable mode (disabled,
       never read). Failures use the same error paragraph above the System
       card as login startup. Independent of the daemon and the settings file.
       (Added with CLI PATH management, #33: the spec requires explicit
       consent, and the row is where it is given.)
       Tray icon (`[system] tray`), config
       file path + "Open folder"
   - while the daemon isn't running, or the file on disk is broken, the
     playback/input/config-backed controls are disabled and a line under the
     subtitle says why (`error` for a broken file). Login startup is independent
     of these controls.
5. **Playlists**: no design yet. Design it, get approval, and add it here
   before building it.

## Behavior

- Window: default 1280×800, minimum 960×640. The grid reflows, and side
  columns wrap under the main column on narrow windows. If the app is already
  open, launching the same profile again (including from the tray) requests
  activation of that window rather than opening another. The OS or compositor
  decides whether it can grant focus. Closing the window leaves the wallpaper
  running. To stop both, choose "Quit asciimural" in the tray menu where
  available or run `asciimural quit` from the same copy. This does not change
  Start at login.
- Previews animate at the wallpaper's fps, capped at 30 in the app. They stop
  completely when the window is hidden or minimized: this was measured at about
  0% CPU with egui, and it must stay that way.
- Only previews that are on screen are rendered.
- Every change in the app is sent to the daemon immediately and saved to the
  config. No Save button is needed for settings; Customize has its own
  "Apply to <screen>". Settings in `config.toml` belong to screens, not to
  wallpapers, and Customize can edit a wallpaper that no screen shows yet,
  so its controls change the preview until Apply puts them on the screen.
- Follow the OS primary screen when specified, even if it changes while the
  app is open. Otherwise use the first screen the daemon reports (Wayland).
  A screen selected explicitly stays selected by name while connected.
- The app connects to its profile's daemon first. It starts playback once
  on initial launch only if the endpoint is absent and the desktop supports
  playback. First launch uses Fire; existing settings are never reset.
  Offline, the library and previews still work. The app keeps checking for a
  connection but never restarts playback on reconnect. Explicit Start retries
  a failed launch when the endpoint is absent. Show a wrapping error strip below
  the header without hiding the library or previews. A desktop ownership conflict
  explains that the other profile must quit first. Clear launch failures on
  explicit retry or successful connection.
- No modal dialogs except to confirm deleting a wallpaper or choose the
  file destination for a diagnostics export.
- No animations longer than 150ms. Selection and hover changes are instant
  or 100ms fades.
- Keyboard:
  - Tab and arrow keys move through tiles
  - Enter opens Customize; Esc goes back
  - Ctrl+1 to Ctrl+4 switch tabs
  - Space pauses and resumes
- Accessibility: AccessKit stays enabled, every control has a name, and text
  contrast is at least 4.5:1 (disabled items excepted).

## egui implementation notes

- Fonts: load both fonts from `include_bytes!` at startup. Proportional family
  = Inter, Monospace family = JetBrains Mono.
- Set `Visuals` completely from the tokens above (panel fill, window fill,
  widget colors, selection color = accent, corner radii, strokes). Then
  custom paint the tile, switch, segmented control, slider and header tabs,
  because egui's single `Visuals` can't express them. The ui-spike showed this
  takes about 150 lines.
- The accent is recomputed each frame from the current selection and pushed
  into the style.
- Previews:
  - use the shared renderer (CPU renderer into a texture, or the GPU renderer
    through an egui wgpu paint callback)
  - never re-lay out text strings every frame for large previews
- UI picture tests use `egui_kittest`. Each screen has a snapshot test at
  1280×800, so UI changes show up as image diffs in pull requests.
