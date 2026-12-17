# 30. Windows GPU presentation: one window per API, swapchains on the Host thread

- Status: accepted; applies [0011](0011-rendering.md) to Windows
- Date: 2026-12-17

## Context

The Windows wallpaper is a child of Explorer's desktop windows, created and
pumped by a dedicated shell thread so cross-process calls never block
drawing. GDI frames already cross to that thread as canvases. A hardware
swapchain can't follow the same route: shader frames borrow the daemon's
state, and copying grids to another thread would duplicate the renderer.

DXGI documents that GDI stops working on an HWND after its first
flip-model present, even after the swap chain is destroyed, and Khronos
documents DXGI → Vulkan failures on a reused HWND. A raised desktop's
Progman has no redirection surface, so content that is blitted (GDI, some
Vulkan drivers) needs a layered child to be visible there.

## Decision

- The Host thread owns devices and swapchains and presents into windows
  the shell thread owns. The shell never waits for the Host, so DXGI's
  synchronous window messages can't deadlock.
- Each presentation path gets its own window kind: a layered child for GDI,
  a child without a redirection surface for DirectX 12 (flip model), and a
  layered child for Vulkan. Switching path always uses a fresh window.
- The shell only hides a GPU window when it detaches it, and destroys it
  after the Host reports that its swapchain is closed.
- `gpu` tries DirectX 12, then Vulkan, low-power hardware first, and never
  a software adapter. If no hardware API can present, the screen shows an
  error wallpaper (drawn with GDI) explaining why, and the daemon keeps
  running; it retries when the renderer setting changes. One device per
  adapter is shared by every screen it can present to.
- Each screen keeps its own timer pacing; a mailbox swapchain is preferred
  so one screen's vblank never delays another's frame.

## Consequences

A screen briefly gets a GDI window before its first GPU window. A Vulkan
window may show uninitialized content until its first present. Explorer
destroying the parent window also destroys our child while the Host may
still hold its swapchain; the next present then fails like any surface
loss. All of this needs native verification on both desktop layouts
([checklist](../platforms.md#hardware-rendering-36-native-verification-pending)).
Shaders use the same swapchains and follow the renderer policy of
[0024](0024-shader-wallpapers.md): on the software adapter (WARP) their
cells are read back and drawn with GDI, never presented from WARP.
Recovery from lost windows and devices is [0031](0031-graphics-recovery.md);
which adapter is chosen is [0032](0032-gpu-preference.md).

Other wallpapers in `auto` follow [0021](0021-auto-renderer-by-cost.md), per
screen, with the same thresholds and code as Wayland:

- The cost is the time the Host thread spends rasterizing plus the time the
  shell thread spends copying, without the scene's own work, which a GPU
  wouldn't save. Process CPU time isn't used here: Windows counts it in
  scheduler ticks (about 16 ms), and a short frame between two ticks can
  read as zero.
- Idle means nothing was presented for 30 seconds. An occluded animation
  that waits for a swapchain image isn't idle.
- A fresh window starts empty, and a paused or covered screen draws no new
  frame for it. Whenever the renderer changes, the screen's last grid is
  therefore shown again on the new window. A shader's cells exist only on
  the GPU; a paused shader reappears when playback resumes.
- wgpu's DirectX 12 backend opens every adapter briefly to list them, a
  sleeping discrete GPU included. So adapters are listed only when a screen
  needs the GPU and no open device can serve it, and once per attempt.
