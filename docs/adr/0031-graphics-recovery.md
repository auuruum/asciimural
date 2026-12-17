# 31. Graphics failures: recover by what failed, a bounded number of times

- Status: accepted
- Date: 2026-12-17
- Extends: [0021](0021-auto-renderer-by-cost.md),
  [0024](0024-shader-wallpapers.md), [0030](0030-windows-gpu-windows.md)

## Context

Drivers reset, are updated and get replaced while a wallpaper runs. Explorer
destroys our windows. Until now every one of these ended the GPU path for
good, sometimes for every screen. Trying again blindly is no better. Nothing
made on a lost device works on the next one, and DirectX 12 returns the same
removed device until every reference to it is gone. If the wallpaper itself
hangs the GPU, each attempt freezes the whole desktop until the driver times
out, and Windows stops the computer after a few of those in a minute
(`TdrLimitCount` 5, `TdrLimitTime` 60 s).

## Decision

What failed decides what happens:

| Failure | Affects | Answer |
|---|---|---|
| No image (timeout, occlusion) | nothing | Ask again after 16 ms, doubling up to 250 ms (Windows; 50 ms on Wayland). Not a loss. Three timeouts in a row are. |
| No pixels (zero size) | nothing | Draw nothing until there are some. |
| Outdated surface | one screen | Configure it again, once per frame. |
| Lost surface or window | one screen | A new surface (Windows: on a fresh window) at once, twice. The device stays open. |
| Lost device | every screen on it | Close all of its swapchains, buffers and kernels first, then open the GPU again after 0.5 s and after 3 s. |
| Shader can't run | one wallpaper | Error wallpaper. Nothing is reopened. |
| Beyond the GPU's limits | one screen | Not an error of the device: `auto` uses the CPU path, `gpu` explains. |

- Attempts are counted per screen and return after a calm period (10 s for a
  surface, 60 s for a device), not after one good frame. Changing the
  `renderer` setting also returns them.
- When they run out, `auto` moves a shader to the software adapter and
  `gpu` says why: an error wallpaper on Windows, an error and exit on
  Wayland, as before. `gpu` never becomes software.
- A grid in `auto` doesn't wait for the GPU. It goes on with the CPU at once
  and stays there, as ADR 0021 says.
- The software adapter, and the device behind the app's previews, follow the
  same rules ([`SharedDevice`](../../crates/shader/src/recover.rs)). Screens
  and previews keep their last picture meanwhile. Previews may move from
  hardware to software; a screen set to `cpu` only ever reopens software.
- Resource reports drop a device when it is lost and name it again when it
  is open again.
- A still submits nothing and would never notice a reset, so the Windows
  loop asks the driver every 5 seconds while a screen presents.

## Consequences

A driver update costs a screen about half a second of a frozen or empty
desktop. A wallpaper that hangs the GPU does so at most three times before
it is moved or explained. A wgpu error that isn't tied to a frame still
counts as a lost device, since its state is unknown.

Destroying a window under a DirectX 12 swapchain makes wgpu report the whole
device as lost. The Windows code checks the window before each frame, so
this needs a destroy in the moment between the check and the present. The
device then recovers like any other.
