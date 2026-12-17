//! Hardware swapchains on Explorer-hosted windows with wgpu: DirectX 12
//! first, Vulkan as the compatible alternative. One device per adapter,
//! shared by every output it can present to. Runs on the Host thread; the
//! shell thread owns and pumps the windows.

use std::collections::BTreeMap;
use std::num::NonZeroIsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

use asciimural_render_gpu::Renderer;
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, Win32WindowHandle, WindowsDisplayHandle,
};
use wgpu::PresentMode;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::IsWindow;

use super::{Api, Failure, Graphics, Kept, Lost, NativeWindow, Shown};
use crate::gpu::{Surface, adapter_name, surface_config};
use crate::{Adapters, Frame, ScreenId, Waker};

/// The Host loop paces each screen at its own refresh rate. A mailbox
/// swapchain never blocks one screen on another's vblank; DXGI presents it
/// with sync interval 0 and no tearing.
const PRESENT: &[PresentMode] = &[PresentMode::Mailbox, PresentMode::Fifo];

impl Api {
    fn backends(self) -> wgpu::Backends {
        match self {
            Api::Dx12 => wgpu::Backends::DX12,
            Api::Vulkan => wgpu::Backends::VULKAN,
        }
    }
}

struct Device {
    api: Api,
    /// The instance `adapter` is from. Another device may have made
    /// [`Hardware`] start a new one since.
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    name: String,
    renderer: Renderer,
}

impl Device {
    /// Why the device is lost, if it is. wgpu notices this only when it
    /// submits or presents something, so ask the driver too.
    fn check(&self) -> Result<(), String> {
        let device = self.renderer.device();
        // Reports a lost Vulkan device through the renderer.
        let _ = device.poll(wgpu::PollType::Poll);
        self.renderer.check()?;
        // SAFETY: only asks for the state; nothing is released or changed.
        let removed = unsafe { device.as_hal::<wgpu::hal::api::Dx12>() }
            .and_then(|hal| unsafe { hal.raw_device().GetDeviceRemovedReason() }.err());
        match removed {
            Some(reason) => Err(format!("GPU device lost: {reason}")),
            None => Ok(()),
        }
    }
}

/// One screen's swapchain.
struct Screen {
    device: u32,
    surface: Surface,
    window: NativeWindow,
}

pub(in crate::windows) struct Hardware {
    wake: Waker,
    instances: BTreeMap<Api, wgpu::Instance>,
    devices: BTreeMap<u32, Device>,
    next_device: u32,
    /// Each GPU screen's device and swapchain.
    screens: BTreeMap<ScreenId, Screen>,
    /// The adapter `next_api` found, for the `open` that follows: listing
    /// adapters again would wake a sleeping discrete GPU a second time.
    /// Never a discrete GPU, which holding on to could keep awake.
    found: Option<(Api, wgpu::Adapter)>,
}

impl Hardware {
    pub fn new(wake: Waker) -> Self {
        Self {
            wake,
            instances: BTreeMap::new(),
            devices: BTreeMap::new(),
            next_device: 0,
            screens: BTreeMap::new(),
            found: None,
        }
    }

    /// `None` when `WGPU_BACKEND` excludes the API.
    fn instance(&mut self, api: Api) -> Option<wgpu::Instance> {
        let enabled = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::all());
        if !enabled.contains(api.backends()) {
            return None;
        }
        let instance = self.instances.entry(api).or_insert_with(|| {
            wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends: api.backends(),
                ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
            })
        });
        Some(instance.clone())
    }

    /// Hardware adapters for `api`, low-power first: a wallpaper is light
    /// work. WARP and other software adapters never qualify. wgpu opens
    /// every adapter briefly to read its limits, even a discrete GPU that
    /// isn't used in the end.
    fn hardware(&mut self, api: Api) -> Vec<wgpu::Adapter> {
        let Some(instance) = self.instance(api) else {
            return Vec::new();
        };
        let mut adapters: Vec<_> = pollster::block_on(instance.enumerate_adapters(api.backends()))
            .into_iter()
            .filter(|a| a.get_info().device_type != wgpu::DeviceType::Cpu)
            .collect();
        adapters.sort_by_key(|a| match a.get_info().device_type {
            wgpu::DeviceType::IntegratedGpu => 0,
            wgpu::DeviceType::DiscreteGpu => 1,
            _ => 2,
        });
        adapters
    }

    /// Closes devices no screen uses, then instances without devices.
    fn drop_idle(&mut self) {
        let screens = &self.screens;
        self.devices.retain(|key, device| {
            let used = screens.values().any(|s| s.device == *key);
            if !used {
                log::info!("no screen presents with {}; closing it", device.name);
            }
            used
        });
        let (devices, found) = (&self.devices, &self.found);
        self.instances.retain(|api, _| {
            devices.values().any(|d| d.api == *api) || found.as_ref().is_some_and(|f| f.0 == *api)
        });
    }
}

fn kept(surface: &Surface) -> Option<Kept> {
    let (grid, placement, background) = surface.picture()?;
    Some(Kept {
        grid,
        placement,
        background,
    })
}

/// Explorer can destroy a window at any time. Presenting to it would make
/// DirectX report the whole device as lost, so look before every frame.
fn exists(window: NativeWindow) -> Result<(), Failure> {
    // SAFETY: takes any value, also a handle that isn't valid any more.
    if unsafe { IsWindow(window.hwnd as _) } == 0 {
        return Err(Failure::Surface("the wallpaper window is gone".into()));
    }
    Ok(())
}

fn same_adapter(a: &wgpu::Adapter, b: &wgpu::Adapter) -> bool {
    let (a, b) = (a.get_info(), b.get_info());
    (a.backend, a.vendor, a.device, &a.name) == (b.backend, b.vendor, b.device, &b.name)
}

fn create_surface(
    instance: &wgpu::Instance,
    window: NativeWindow,
) -> Result<wgpu::Surface<'static>, String> {
    let hwnd = NonZeroIsize::new(window.hwnd as isize).ok_or("no window to present to")?;
    let mut handle = Win32WindowHandle::new(hwnd);
    // SAFETY: the module handle of this executable; nothing is released.
    handle.hinstance = NonZeroIsize::new(unsafe { GetModuleHandleW(std::ptr::null()) } as isize);
    let target = wgpu::SurfaceTargetUnsafe::RawHandle {
        raw_display_handle: Some(RawDisplayHandle::Windows(WindowsDisplayHandle::new())),
        raw_window_handle: RawWindowHandle::Win32(handle),
    };
    // wgpu-hal 30 panics instead of returning an error when a Vulkan
    // driver can't create a Win32 surface. Keep the daemon alive.
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: the shell thread destroys this window only after the
        // Host closed every surface on it (`Request::Release`).
        unsafe { instance.create_surface_unsafe(target) }
    }))
    .map_err(|_| "the GPU driver failed to create a window surface".to_owned())?
    .map_err(|e| format!("can't create a GPU surface: {e}"))
}

impl Graphics for Hardware {
    fn next_api(&mut self, tried: &[Api]) -> Option<Api> {
        let api = [Api::Dx12, Api::Vulkan].into_iter().find(|&api| {
            if tried.contains(&api) {
                return false;
            }
            if self.devices.values().any(|d| d.api == api)
                || self.found.as_ref().is_some_and(|f| f.0 == api)
            {
                return true;
            }
            let Some(adapter) = self.hardware(api).into_iter().next() else {
                return false;
            };
            if adapter.get_info().device_type != wgpu::DeviceType::DiscreteGpu {
                self.found = Some((api, adapter));
            }
            true
        });
        self.drop_idle();
        api
    }

    fn open(&mut self, id: ScreenId, api: Api, window: NativeWindow) -> Result<(), Failure> {
        exists(window)?;
        let instance = self
            .instance(api)
            .ok_or_else(|| Failure::Device(format!("WGPU_BACKEND excludes {}", api.name())))?;
        let found = self.found.take().filter(|f| f.0 == api).map(|f| f.1);
        let result = (|| {
            // Share an open device when its adapter can present here.
            for (&key, device) in self.devices.iter().filter(|(_, d)| d.api == api) {
                let surface = create_surface(&device.instance, window)?;
                if device.adapter.is_surface_supported(&surface) {
                    let config = surface_config(&surface, &device.adapter, PRESENT)?;
                    log::info!("screen {id}: sharing {}", device.name);
                    return Ok((key, Surface::new(surface, config)));
                }
            }
            let surface = create_surface(&instance, window)?;
            let mut error = format!(
                "no {} hardware adapter can present on this display",
                api.name()
            );
            let mut refused = Vec::new();
            // List the other adapters only if the one found earlier fails.
            let mut listed = found.is_none();
            let mut adapters = match found {
                Some(adapter) => vec![adapter],
                None => self.hardware(api),
            }
            .into_iter();
            loop {
                let Some(adapter) = adapters.next() else {
                    if std::mem::replace(&mut listed, true) {
                        break;
                    }
                    adapters = self.hardware(api).into_iter();
                    continue;
                };
                let mut opened = self.devices.values().map(|d| &d.adapter);
                if opened.any(|a| same_adapter(a, &adapter))
                    || refused.iter().any(|a| same_adapter(a, &adapter))
                    || !adapter.is_surface_supported(&surface)
                {
                    continue;
                }
                let wake = self.wake.clone();
                let opened = surface_config(&surface, &adapter, PRESENT)
                    .and_then(|config| Ok((config, Renderer::new(&adapter, move || wake.wake())?)));
                match opened {
                    Ok((config, renderer)) => {
                        let name = adapter_name(&adapter);
                        log::info!("GPU device: {name}");
                        let key = self.next_device;
                        self.next_device += 1;
                        self.devices.insert(
                            key,
                            Device {
                                api,
                                instance: instance.clone(),
                                adapter,
                                name,
                                renderer,
                            },
                        );
                        return Ok((key, Surface::new(surface, config)));
                    }
                    Err(e) => {
                        error = format!("{}: {e}", adapter_name(&adapter));
                        refused.push(adapter);
                    }
                }
            }
            Err(error)
        })();
        match result {
            Ok((device, surface)) => {
                let screen = Screen {
                    device,
                    surface,
                    window,
                };
                self.screens.insert(id, screen);
                Ok(())
            }
            Err(error) => {
                self.drop_idle();
                // A window that went meanwhile says nothing about the API.
                exists(window)?;
                Err(Failure::Device(error))
            }
        }
    }

    fn draw(
        &mut self,
        id: ScreenId,
        frame: &Frame<'_>,
        size: (u32, u32),
        force: bool,
    ) -> Result<Shown, Failure> {
        let Screen {
            device,
            surface,
            window,
        } = self
            .screens
            .get_mut(&id)
            .ok_or_else(|| Failure::Surface("no GPU swapchain".into()))?;
        let device = self
            .devices
            .get_mut(device)
            .ok_or_else(|| Failure::Device("no GPU device".into()))?;
        exists(*window)?;
        if force {
            surface.forget();
        }
        if surface.shows(frame, size) {
            return Ok(Shown::Unchanged);
        }
        let texture = match surface.acquire(&device.renderer, size) {
            Ok(Some(texture)) => texture,
            Ok(None) => return Ok(Shown::Later),
            // A removed device can also fail its swapchains first.
            Err(Failure::Surface(e)) => {
                return Err(match device.check() {
                    Ok(()) => Failure::Surface(e),
                    Err(lost) => Failure::Device(lost),
                });
            }
            Err(e) => return Err(e),
        };
        surface.draw(&mut device.renderer, frame, &texture, size)?;
        device.renderer.queue().present(texture);
        device.renderer.check().map_err(Failure::Device)?;
        Ok(Shown::Presented)
    }

    fn gpu_time(&mut self, id: ScreenId) -> Option<Duration> {
        self.screens.get_mut(&id)?.surface.take_gpu_time()
    }

    fn close(&mut self, id: ScreenId) -> Option<Kept> {
        self.found = None;
        // Drop the swapchain before the shell may destroy its window.
        let shown = self
            .screens
            .remove(&id)
            .and_then(|screen| kept(&screen.surface));
        self.drop_idle();
        shown
    }

    fn failures(&mut self) -> Vec<Lost> {
        let failed: Vec<(u32, String)> = self
            .devices
            .iter()
            .filter_map(|(&key, d)| d.check().err().map(|e| (key, e)))
            .collect();
        if failed.is_empty() {
            return Vec::new();
        }
        // It may be the lost adapter, which must go completely before
        // DirectX opens it again.
        self.found = None;
        let mut screens = Vec::new();
        for (key, error) in failed {
            let device = &self.devices[&key];
            log::warn!("{} failed: {error}", device.name);
            // A removed adapter makes its DXGI factory stale: list the
            // adapters with a new instance. Healthy devices keep theirs.
            self.instances.remove(&device.api);
            self.screens.retain(|&id, screen| {
                let lost = screen.device == key;
                if lost {
                    screens.push(Lost {
                        id,
                        error: error.clone(),
                        kept: kept(&screen.surface),
                    });
                }
                !lost
            });
        }
        self.drop_idle();
        screens
    }

    fn adapters(&self) -> Adapters {
        let names: Vec<_> = self.devices.values().map(|d| d.name.as_str()).collect();
        Adapters {
            gpu: (!names.is_empty()).then(|| names.join(", ")),
            gpu_memory: self
                .devices
                .values()
                .map(|d| d.renderer.memory_bytes())
                .sum(),
            software: None,
        }
    }

    fn video_memory(&self, id: ScreenId) -> u64 {
        self.screens
            .get(&id)
            .map_or(0, |s| s.surface.memory_bytes())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, MutexGuard, PoisonError};

    use asciimural_core::{Cell, Fit, Grid, Placement, Rgb};
    use asciimural_render_cpu::Font;
    use asciimural_shader::{Finish, GridSize, Input, Mouse, Program};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows_sys::w;

    use super::*;
    use crate::{Picture, windows::native::graphics::Kind};

    /// One test at a time uses the hardware.
    fn exclusive() -> MutexGuard<'static, ()> {
        static GPU: Mutex<()> = Mutex::new(());
        GPU.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Two screens share one device. It closes with the last of them, and
    /// a closed screen hands back the picture it showed.
    #[test]
    fn hardware_presentation_shares_a_device_until_the_last_screen_closes() {
        let _gpu = exclusive();
        let mut hardware = Hardware::new(Waker::new(|| {}));
        let grid = Grid::new(2, 1, Cell::blank(Rgb::WHITE, Rgb::new(9, 30, 60)));
        let placement = Placement::for_art(2, 1, 64, 48, Font::bundled().cell_metrics(), Fit::Fit);
        let frame = Frame {
            picture: Picture::Grid(&grid),
            placement,
            background: Rgb::BLACK,
        };
        let Some(api) = hardware.next_api(&[]) else {
            eprintln!("shared device: skipped, no DirectX 12 or Vulkan hardware");
            return;
        };
        let windows = [1, 2].map(|id| (id, Hidden::new(api.window())));
        for (id, window) in &windows {
            assert_eq!(hardware.next_api(&[]), Some(api));
            let native = NativeWindow {
                hwnd: window.0 as usize,
                kind: api.window(),
            };
            if let Err(e) = hardware.open(*id, api, native) {
                eprintln!("shared device: skipped, {e:?}");
                return;
            }
        }
        assert_eq!(hardware.devices.len(), 1);
        let name = hardware.adapters().gpu.unwrap();
        eprintln!("shared device: {name}");
        assert!(hardware.draw(1, &frame, (64, 48), true).is_ok());
        let shown = hardware.draw(2, &frame, (64, 48), true).unwrap();
        let kept = hardware.close(2);
        if shown == Shown::Presented {
            assert_eq!(kept.unwrap().grid, grid);
        }
        assert_eq!(hardware.adapters().gpu, Some(name), "still open");
        assert!(hardware.draw(1, &frame, (64, 48), true).is_ok());
        hardware.close(1);
        assert_eq!(hardware.adapters(), Adapters::default());
        assert!(hardware.instances.is_empty());
    }

    /// A destroyed window fails alone: before it has a swapchain, while it
    /// presents, and without taking the shared device with it.
    #[test]
    fn hardware_survives_a_window_that_is_destroyed() {
        let _gpu = exclusive();
        let mut hardware = Hardware::new(Waker::new(|| {}));
        let grid = Grid::new(2, 1, Cell::blank(Rgb::WHITE, Rgb::new(9, 30, 60)));
        let frame = Frame {
            picture: Picture::Grid(&grid),
            placement: Placement::for_art(2, 1, 64, 48, Font::bundled().cell_metrics(), Fit::Fit),
            background: Rgb::BLACK,
        };
        let Some(api) = hardware.next_api(&[]) else {
            eprintln!("destroyed window: skipped, no DirectX 12 or Vulkan hardware");
            return;
        };
        let [first, second, gone] = [1, 2, 3].map(|_| Hidden::new(api.window()));
        let native = |window: &Hidden| NativeWindow {
            hwnd: window.0 as usize,
            kind: api.window(),
        };
        for (id, window) in [(1, &first), (2, &second)] {
            if let Err(e) = hardware.open(id, api, native(window)) {
                eprintln!("destroyed window: skipped, {e:?}");
                return;
            }
            assert!(hardware.draw(id, &frame, (64, 48), true).is_ok());
        }
        assert_eq!(hardware.draw(1, &frame, (0, 48), true), Ok(Shown::Later));
        let window = native(&gone);
        drop(gone);
        let opened = hardware.open(3, api, window);
        assert!(matches!(opened, Err(Failure::Surface(_))), "{opened:?}");
        drop(second);
        let drawn = hardware.draw(2, &frame, (64, 48), true);
        assert!(matches!(drawn, Err(Failure::Surface(_))), "{drawn:?}");
        hardware.close(2);
        assert!(hardware.failures().is_empty(), "the device is fine");
        assert!(hardware.draw(1, &frame, (64, 48), true).is_ok());
        hardware.close(1);
    }

    /// The driver removes a DirectX 12 device that has work, then it opens
    /// again on a fresh window.
    #[test]
    fn a_removed_dx12_device_is_noticed_and_reopened() {
        let _gpu = exclusive();
        let mut hardware = Hardware::new(Waker::new(|| {}));
        let grid = Grid::new(2, 1, Cell::blank(Rgb::WHITE, Rgb::new(9, 30, 60)));
        let placement = Placement::for_art(2, 1, 64, 48, Font::bundled().cell_metrics(), Fit::Fit);
        let frame = Frame {
            picture: Picture::Grid(&grid),
            placement,
            background: Rgb::BLACK,
        };
        if hardware.next_api(&[]) != Some(Api::Dx12) {
            eprintln!("removed device: skipped, no DirectX 12 hardware");
            return;
        }
        let windows = [1, 2].map(|_| Hidden::new(Kind::Dxgi));
        let open = |hardware: &mut Hardware, window: &Hidden| {
            let native = NativeWindow {
                hwnd: window.0 as usize,
                kind: Kind::Dxgi,
            };
            hardware.open(1, Api::Dx12, native)
        };
        if let Err(e) = open(&mut hardware, &windows[0]) {
            eprintln!("removed device: skipped, {e:?}");
            return;
        }
        let shown = hardware.draw(1, &frame, (64, 48), true);
        assert!(hardware.failures().is_empty());
        // SAFETY: the test owns this device; everything using it is closed
        // through `failures`.
        unsafe {
            let device = hardware.devices.values().next().unwrap();
            let hal = device.renderer.device().as_hal::<wgpu::hal::api::Dx12>();
            let raw = hal.unwrap().raw_device().clone();
            use windows::core::Interface;
            raw.cast::<windows::Win32::Graphics::Direct3D12::ID3D12Device5>()
                .unwrap()
                .RemoveDevice();
        }
        // Without drawing anything.
        let lost = hardware.failures();
        assert_eq!(lost.len(), 1);
        assert!(lost[0].error.contains("lost"), "{}", lost[0].error);
        if shown == Ok(Shown::Presented) {
            assert_eq!(lost[0].kept.as_ref().unwrap().grid, grid);
        }
        assert_eq!(hardware.adapters(), Adapters::default());
        assert!(hardware.instances.is_empty());
        assert_eq!(hardware.next_api(&[]), Some(Api::Dx12));
        open(&mut hardware, &windows[1]).unwrap();
        assert!(hardware.draw(1, &frame, (64, 48), true).is_ok());
        assert!(hardware.failures().is_empty());
        hardware.close(1);
    }

    /// A hidden, never-shown popup for one presentation API.
    struct Hidden(windows_sys::Win32::Foundation::HWND);

    impl Hidden {
        fn new(kind: Kind) -> Self {
            let style = if kind == Kind::Dxgi {
                WS_EX_NOREDIRECTIONBITMAP
            } else {
                0
            };
            // SAFETY: a system class and no creation data; the window is
            // destroyed by Drop on this thread.
            let hwnd = unsafe {
                CreateWindowExW(
                    style | WS_EX_TOOLWINDOW,
                    w!("STATIC"),
                    std::ptr::null(),
                    WS_POPUP,
                    0,
                    0,
                    64,
                    48,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    GetModuleHandleW(std::ptr::null()),
                    std::ptr::null(),
                )
            };
            assert!(!hwnd.is_null());
            Self(hwnd)
        }
    }

    impl Drop for Hidden {
        fn drop(&mut self) {
            // SAFETY: created on this thread above.
            unsafe { DestroyWindow(self.0) };
        }
    }

    fn shader_frame<'a>(program: &'a Program, p: Placement, finish: &'a Finish) -> Frame<'a> {
        Frame {
            picture: Picture::Shader(crate::ShaderFrame {
                program,
                size: GridSize {
                    cols: p.cols as u32,
                    rows: p.rows as u32,
                    aspect: p.cell_aspect(),
                },
                input: Input {
                    scene: 1,
                    time: 0.0,
                    seed: 0,
                    mouse: Mouse::default(),
                    params: &[],
                },
                finish,
            }),
            placement: p,
            background: Rgb::BLACK,
        }
    }

    /// Presents a grid and a shader on every hardware API this machine offers, on a fresh
    /// hidden window each, and reports what actually ran. Software
    /// adapters (WARP) are never tried. `ASCIIMURAL_REQUIRE_GPU_TEST=
    /// hardware` fails instead of skipping.
    #[test]
    fn hardware_presentation_reports_the_adapter_or_why_it_skipped() {
        let _gpu = exclusive();
        let mut hardware = Hardware::new(Waker::new(|| {}));
        let grid = Grid::new(2, 1, Cell::blank(Rgb::WHITE, Rgb::new(9, 30, 60)));
        let placement = Placement::for_art(2, 1, 64, 48, Font::bundled().cell_metrics(), Fit::Fit);
        let wallpaper = asciimural_core::Wallpaper::parse(
            "asciimural 1\nkind = \"shader\"\nname = \"t\"\nabi = 1\n---\n@wgsl\n\
             fn cell(c: Cell) -> Out { return draw(35u, vec3f(1.0), vec3f(0.0)); }\n",
        )
        .unwrap()
        .wallpaper;
        let program = Program::compile(&wallpaper).unwrap();
        let finish = Finish::none();
        let covering = Placement::covering(12.0, 64, 48, Font::bundled().cell_metrics());
        let mut tried = Vec::new();
        let mut presented = Vec::new();
        while let Some(api) = hardware.next_api(&tried) {
            tried.push(api);
            let window = Hidden::new(api.window());
            let native = NativeWindow {
                hwnd: window.0 as usize,
                kind: api.window(),
            };
            if let Err(e) = hardware.open(1, api, native) {
                eprintln!("hardware presentation ({}): {e:?}", api.name());
                continue;
            }
            let frame = Frame {
                picture: Picture::Grid(&grid),
                placement,
                background: Rgb::BLACK,
            };
            let shown = match hardware.draw(1, &frame, (64, 48), true) {
                Ok(shown) => shown,
                Err(e) => panic!("{} drew nothing: {e:?}", api.name()),
            };
            let adapter = hardware.adapters().gpu.unwrap();
            eprintln!(
                "hardware presentation ({}): {shown:?} on {adapter}",
                api.name()
            );
            if shown == Shown::Presented {
                presented.push(adapter);
                assert!(hardware.video_memory(1) > 0);
                assert_eq!(
                    hardware.draw(1, &frame, (64, 48), false),
                    Ok(Shown::Unchanged)
                );
                let shader = shader_frame(&program, covering, &finish);
                assert_eq!(
                    hardware.draw(1, &shader, (64, 48), false),
                    Ok(Shown::Presented),
                    "a shader on the same swapchain"
                );
            }
            hardware.close(1);
            assert_eq!(hardware.adapters(), Adapters::default(), "device closed");
        }
        if presented.is_empty() {
            let required =
                std::env::var("ASCIIMURAL_REQUIRE_GPU_TEST").as_deref() == Ok("hardware");
            assert!(!required, "no hardware presentation ({tried:?} tried)");
            eprintln!("hardware presentation: skipped, no DirectX 12 or Vulkan hardware presented");
        }
    }
}
