# Shader additions to the four screens

Same tokens and geometry as the adjacent canvas exports. The new Library
pill follows Script. In Screens, under a monitor preview, keep the connector
left aligned and put `WARNING` or `HEAVY` at the right, in error ink. The
selected monitor's explanation goes below the diagram, above the title.

```text
DP-1                               HEAVY

DP-1: software adapter: no GPU · 7.5% of a core
DP-1 is showing Planet                     [Use on all screens] [Customize]
```

Customize, right column (380 px; controls shown in their closed state):

```text
Planet
A slow-spinning world and its stars.

PARAMETERS
Spin                                   0.6
━━━━━━●───────────────────────────────────
Sky                             #121926  ●
Stars                                  (●)
Palette
[  Day  |  Dusk  ]
[Reset to defaults]

TEXT
…
RENDERER
[ Inherit | Auto | GPU | CPU ]
LAYOUT · COLOR
…
```

A swatch expands three labeled 0–255 channel sliders below the row. A
choice too wide for the track expands a single column of buttons instead.

Settings, between Rendering and Mouse · Keyboard. Numbers in mono, same
card as Playback; unavailable readings use a dash, never zero.

```text
RESOURCES
╭────────────────────────────────────────────────────────────────────────╮
│ GPU                                     NVIDIA GeForce RTX 4060 (Vulkan)│
│ Daemon                              1.2% CPU · 168 MiB RAM · 76 MiB VRAM│
│ App                                 2.0% CPU · 128 MiB RAM · 32 MiB VRAM│
│ DP-1 · Planet · GPU                                  29/30 fps · 25 MiB│
│ 0.4% CPU · 0.12 ms CPU · 0.01 ms GPU                                   │
╰────────────────────────────────────────────────────────────────────────╯
```
