//! Hardware presentation for one output at a time. The policy here is
//! portable so it runs in tests on every OS; the wgpu device code is in
//! `hardware.rs` (Windows only).
//!
//! Every presentation API gets a window of its own. DXGI documents that
//! GDI stops working on an HWND after its first flip-model present, even
//! after the swap chain is gone, and Khronos documents DXGI → Vulkan
//! failures on a reused HWND (docs/research/windows/graphics.md).

#[cfg(windows)]
mod hardware;
#[cfg(windows)]
pub(super) use hardware::Hardware;

use std::time::Duration;

use asciimural_core::{Grid, Placement, Rgb};
use asciimural_shader::{AdapterId, GpuRequest};

pub(super) use crate::failure::Failure;
use crate::{Adapters, Frame, Picture, ScreenId};

/// What a native presentation window was created for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// A layered child, drawn with GDI by the shell thread.
    Gdi,
    /// A child without a redirection surface, for a flip-model DXGI swap
    /// chain (DirectX 12).
    Dxgi,
    /// A layered child for a Vulkan swapchain. Drivers may present by
    /// blitting to the redirection surface, which a raised desktop's
    /// Progman doesn't have for non-layered children.
    Vulkan,
}

/// A window the shell attached behind the icons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct NativeWindow {
    pub hwnd: usize,
    pub kind: Kind,
}

/// A hardware presentation API, most preferred first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Api {
    Dx12,
    Vulkan,
}

impl Api {
    pub fn window(self) -> Kind {
        match self {
            Api::Dx12 => Kind::Dxgi,
            Api::Vulkan => Kind::Vulkan,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Api::Dx12 => "DirectX 12",
            Api::Vulkan => "Vulkan",
        }
    }
}

/// What drawing a GPU frame did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shown {
    Presented,
    /// The screen already shows this frame.
    Unchanged,
    /// No swapchain image yet (timeout or occlusion): try again shortly.
    Later,
}

/// What a screen showed before its renderer changed. A paused Host draws no
/// new frame for the fresh window, so this picture is shown there again.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Kept {
    pub grid: Grid,
    pub placement: Placement,
    pub background: Rgb,
}

impl Kept {
    pub fn frame(&self) -> Frame<'_> {
        Frame {
            picture: Picture::Grid(&self.grid),
            placement: self.placement,
            background: self.background,
        }
    }
}

/// A screen whose device failed, and why.
pub(super) struct Lost {
    pub id: ScreenId,
    pub error: String,
    pub kept: Option<Kept>,
}

/// Why [`Graphics::next_api`] found nothing on a computer without a GPU.
pub(super) const NO_HARDWARE: &str = "no DirectX 12 or Vulkan hardware GPU is available";

/// Hardware devices and swapchains for the outputs on the GPU path. One
/// device is shared by every output its adapter can present to.
pub(super) trait Graphics {
    /// The most preferred hardware API not in `tried` that has an adapter
    /// for `request`, or why there is none. Never a software adapter: `gpu` must not silently become
    /// WARP, which only runs shaders for the CPU renderer. Later APIs are
    /// only probed when earlier ones are unavailable, so a working DirectX
    /// 12 never loads Vulkan drivers. Probing can wake a sleeping discrete
    /// GPU: call this only to draw on the GPU, and never probe for an API
    /// when an open device already serves the request.
    fn next_api(&mut self, request: &GpuRequest, tried: &[Api]) -> Result<Api, String>;
    /// Starts presenting screen `id` with `api` on `window`, on an adapter
    /// that `request` allows. The window stays valid until
    /// [`Graphics::close`].
    /// [`Failure::Surface`] means this window is gone, anything else that
    /// `api` can't present on this screen.
    fn open(
        &mut self,
        id: ScreenId,
        api: Api,
        request: &GpuRequest,
        window: NativeWindow,
    ) -> Result<(), Failure>;
    /// Draws and presents a frame of `size` pixels. `force` presents even
    /// if the screen already shows it.
    fn draw(
        &mut self,
        id: ScreenId,
        frame: &Frame<'_>,
        size: (u32, u32),
        force: bool,
    ) -> Result<Shown, Failure>;
    /// GPU time of a shader frame measured since the last call.
    fn gpu_time(&mut self, id: ScreenId) -> Option<Duration>;
    /// Stops presenting to the screen's window and frees its swapchain.
    /// Closes a device that no screen uses any more. Returns the grid it
    /// showed; a shader's cells exist only on the GPU. Also call this to
    /// give up on a screen whose window never arrived.
    fn close(&mut self, id: ScreenId) -> Option<Kept>;
    /// Screens whose device failed since the last call. Their swapchains
    /// are already closed.
    fn failures(&mut self) -> Vec<Lost>;
    /// The adapter that presents screen `id`.
    fn adapter(&self, id: ScreenId) -> Option<AdapterId>;
    /// The devices that are open now.
    fn adapters(&self) -> Adapters;
    /// Video memory held for this screen's swapchain and buffers.
    fn video_memory(&self, id: ScreenId) -> u64;
}

/// Stands in for hardware where there is none: no API is available.
#[cfg_attr(windows, allow(dead_code))]
pub(super) struct NoGraphics;

impl Graphics for NoGraphics {
    fn next_api(&mut self, _: &GpuRequest, _: &[Api]) -> Result<Api, String> {
        Err(NO_HARDWARE.into())
    }
    fn open(
        &mut self,
        _: ScreenId,
        _: Api,
        _: &GpuRequest,
        _: NativeWindow,
    ) -> Result<(), Failure> {
        Err(Failure::Device("no GPU".into()))
    }
    fn draw(
        &mut self,
        _: ScreenId,
        _: &Frame<'_>,
        _: (u32, u32),
        _: bool,
    ) -> Result<Shown, Failure> {
        Err(Failure::Device("no GPU".into()))
    }
    fn gpu_time(&mut self, _: ScreenId) -> Option<Duration> {
        None
    }
    fn close(&mut self, _: ScreenId) -> Option<Kept> {
        None
    }
    fn failures(&mut self) -> Vec<Lost> {
        Vec::new()
    }
    fn adapter(&self, _: ScreenId) -> Option<AdapterId> {
        None
    }
    fn adapters(&self) -> Adapters {
        Adapters::default()
    }
    fn video_memory(&self, _: ScreenId) -> u64 {
        0
    }
}
