//! `MTLDevice.currentAllocatedSize`. Metal returns the same device object
//! for a GPU everywhere in a process, so this includes what wgpu allocated.
//! It doesn't say which kind of memory a discrete GPU used.

use objc2_metal::{MTLCopyAllDevices, MTLDevice};

use super::{AdapterMemory, Segment, VideoMemory};

pub fn own() -> VideoMemory {
    let devices = MTLCopyAllDevices();
    let readings = devices.iter().map(|device| AdapterMemory {
        id: format!("registry:{:x}", device.registryID()),
        name: device.name().to_string(),
        source: "metal",
        local: Some(Segment {
            used: device.currentAllocatedSize() as u64,
            budget: Some(device.recommendedMaxWorkingSetSize()).filter(|&b| b > 0),
        }),
        non_local: device.hasUnifiedMemory().then_some(Segment {
            used: 0,
            budget: None,
        }),
    });
    VideoMemory::from_readings(readings.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Also checks that a device opened elsewhere in the process, here by
    /// wgpu, is the one this module reads.
    #[test]
    fn memory_of_a_wgpu_device_in_this_process_is_counted() {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::METAL));
        let Some(adapter) = adapters.first() else {
            assert_eq!(own().local(), Some(0));
            eprintln!("Metal memory: skipped, no Metal device");
            return;
        };
        let (device, _queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
        let before = own().local().unwrap();
        let size = 64 << 20;
        let _buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let after = own();
        eprintln!("Metal memory: {before} bytes, then {after:?}");
        assert!(after.local().unwrap() >= before + size);
    }
}
