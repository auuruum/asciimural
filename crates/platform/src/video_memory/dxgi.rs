//! `IDXGIAdapter3::QueryVideoMemoryInfo`. The Windows video memory manager
//! counts per process and adapter, so DirectX 12, Vulkan and OpenGL devices
//! of this process are all in it, and no other process is.

use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND,
    DXGI_MEMORY_SEGMENT_GROUP, DXGI_MEMORY_SEGMENT_GROUP_LOCAL,
    DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3,
    IDXGIFactory1,
};
use windows::core::Interface;

use super::{AdapterMemory, Segment, VideoMemory};

/// The Basic Render Driver (WARP) isn't flagged as software everywhere. Its
/// memory is ordinary memory, already in the working set.
const MICROSOFT: u32 = 0x1414;
const BASIC_RENDER: u32 = 0x8c;

pub fn own() -> VideoMemory {
    let failed = |what: &str, e: windows::core::Error| {
        VideoMemory::Unavailable(format!("DXGI can't {what}: {}", e.message()))
    };
    // A new factory every time: an old one keeps listing removed adapters.
    // SAFETY: no arguments; the result is checked.
    let factory: IDXGIFactory1 = match unsafe { CreateDXGIFactory1() } {
        Ok(factory) => factory,
        Err(e) => return failed("start", e),
    };
    let mut readings = Vec::new();
    for index in 0.. {
        // SAFETY: any index is allowed; the list ends with an error.
        let adapter = match unsafe { factory.EnumAdapters1(index) } {
            Ok(adapter) => adapter,
            Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(e) => return failed("list adapters", e),
        };
        // SAFETY: a live adapter; the result is checked.
        let desc = match unsafe { adapter.GetDesc1() } {
            Ok(desc) => desc,
            Err(e) => return failed("describe an adapter", e),
        };
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0
            || (desc.VendorId, desc.DeviceId) == (MICROSOFT, BASIC_RENDER)
        {
            continue;
        }
        let len = desc.Description.iter().position(|&c| c == 0);
        let name = &desc.Description[..len.unwrap_or(desc.Description.len())];
        let adapter = adapter.cast::<IDXGIAdapter3>().ok();
        let read = |group| adapter.as_ref().and_then(|a| segment(a, group));
        readings.push(AdapterMemory {
            id: format!(
                "luid:{:08x}{:08x}",
                desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart
            ),
            name: String::from_utf16_lossy(name),
            source: "dxgi",
            local: read(DXGI_MEMORY_SEGMENT_GROUP_LOCAL),
            non_local: read(DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL),
        });
    }
    VideoMemory::from_readings(readings)
}

/// Node 0 only: wgpu never uses the other GPUs of a linked adapter.
fn segment(adapter: &IDXGIAdapter3, group: DXGI_MEMORY_SEGMENT_GROUP) -> Option<Segment> {
    let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    // SAFETY: `info` is a valid structure to write into.
    unsafe { adapter.QueryVideoMemoryInfo(0, group, &mut info) }.ok()?;
    Some(Segment {
        used: info.CurrentUsage,
        budget: Some(info.Budget),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A committed resource of this process appears in its own counters.
    /// Needs hardware; says so and passes without.
    #[test]
    fn memory_of_a_device_in_this_process_is_counted() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12,
            ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
        });
        let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::DX12));
        let hardware = adapters
            .iter()
            .find(|a| a.get_info().device_type != wgpu::DeviceType::Cpu);
        let Some(adapter) = hardware else {
            let memory = own();
            assert_eq!(memory.local(), Some(0), "no hardware: {memory:?}");
            eprintln!("DXGI memory: no hardware GPU, only checked that WARP is left out");
            return;
        };
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
        let before = own();
        let size = 64 << 20;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&buffer, 0, &[1; 1024]);
        queue.submit([]);
        let after = own();
        eprintln!("DXGI memory: {before:?} then {after:?}");
        let total = |m: &VideoMemory| m.local().unwrap() + m.non_local().unwrap();
        assert!(total(&after) >= total(&before) + size / 2);
    }
}
