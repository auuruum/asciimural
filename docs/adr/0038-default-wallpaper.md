# 38. The default wallpaper is Ouranos

- Status: accepted
- Date: 2026-12-22
- Related: [0024](0024-shader-wallpapers.md)

## Context

Every screen shows the default wallpaper until the user picks one, so it is
the first impression. It was `fire`, a 12 fps frame animation that needs no
GPU. The owner wants `ouranos`, a shader, in its place.

## Decision

`[screens.default] wallpaper` defaults to `ouranos`. Settings that name a
wallpaper keep it.

## Consequences

- A shader needs a GPU or a software adapter. Windows has WARP and every
  supported Mac has Metal. A Linux machine with neither a GPU nor lavapipe
  shows the error wallpaper, which says what to install; `fire` still works
  there.
- The default is now drawn on the GPU under `renderer = "auto"`, which holds
  more memory than frames drawn on the CPU.
