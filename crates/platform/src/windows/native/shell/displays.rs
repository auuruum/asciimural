//! CCD active paths. A source is in physical desktop pixels: its position is
//! final, but its size is from before the path's rotation. Never use the
//! target's signal size.

use std::ptr::{null, null_mut};

use windows_sys::Win32::Devices::Display::*;
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, HWND, WIN32_ERROR};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

use super::{Area, DisplayPath, Result};

const QUERY_FAILED: &str = "Can't read the active displays. Check Windows display settings.";

pub(super) fn query() -> Result<Vec<DisplayPath>> {
    let (paths, modes) = active_paths().map_err(|_| QUERY_FAILED)?;
    if paths.is_empty() {
        return Err(QUERY_FAILED);
    }
    paths.into_iter().map(|path| read(path, &modes)).collect()
}

type Paths = (Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>);

pub(super) fn active_paths() -> std::result::Result<Paths, WIN32_ERROR> {
    // Don't request virtual modes: modeInfoIdx is a full 32-bit index.
    const FLAGS: u32 = QDC_ONLY_ACTIVE_PATHS;
    for _ in 0..3 {
        let (mut n, mut m) = (0, 0);
        // SAFETY: both counts are writable. Allocate the reported number of
        // elements, retrying a concurrent hotplug with fresh buffer sizes.
        unsafe {
            let status = GetDisplayConfigBufferSizes(FLAGS, &mut n, &mut m);
            if status != ERROR_SUCCESS {
                return Err(status);
            }
            if n == 0 {
                return Ok((Vec::new(), Vec::new()));
            }
            let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); n as usize];
            let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); m as usize];
            match QueryDisplayConfig(
                FLAGS,
                &mut n,
                paths.as_mut_ptr(),
                &mut m,
                modes.as_mut_ptr(),
                null_mut(),
            ) {
                ERROR_INSUFFICIENT_BUFFER => continue,
                ERROR_SUCCESS => (),
                status => return Err(status),
            }
            paths.truncate(n as usize);
            modes.truncate(m as usize);
            return Ok((paths, modes));
        }
    }
    Err(ERROR_INSUFFICIENT_BUFFER)
}

fn string(units: &[u16]) -> String {
    let n = units.iter().position(|u| *u == 0).unwrap_or(0);
    String::from_utf16(&units[..n]).unwrap_or_default()
}

fn oriented(width: u32, height: u32, rotation: DISPLAYCONFIG_ROTATION) -> (u32, u32) {
    match rotation {
        DISPLAYCONFIG_ROTATION_ROTATE90 | DISPLAYCONFIG_ROTATION_ROTATE270 => (height, width),
        _ => (width, height),
    }
}

fn read(path: DISPLAYCONFIG_PATH_INFO, modes: &[DISPLAYCONFIG_MODE_INFO]) -> Result<DisplayPath> {
    // SAFETY: legacy query above; check the discriminant before reading the union.
    let index = unsafe { path.sourceInfo.Anonymous.modeInfoIdx };
    let mode = modes
        .get(index as usize)
        .filter(|m| m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)
        .ok_or(QUERY_FAILED)?;
    let source = unsafe { mode.Anonymous.sourceMode };
    let (width, height) = oriented(source.width, source.height, path.targetInfo.rotation);
    let pixels = Area {
        x: source.position.x,
        y: source.position.y,
        width,
        height,
    };
    if pixels.width == 0 || pixels.height == 0 {
        return Err(QUERY_FAILED);
    }
    let target = path.targetInfo;
    let mut device = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
            adapterId: target.adapterId,
            id: target.id,
        },
        ..Default::default()
    };
    // SAFETY: header is the first field of the matching full output packet.
    if unsafe { DisplayConfigGetDeviceInfo(&mut device.header) } != 0 {
        // A missing target identity does not invalidate source geometry.
        // Discard any partial result; this view must run with defaults.
        device = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
    }
    let rate = target.refreshRate;
    let refresh_mhz = (rate.Numerator != 0 && rate.Denominator != 0)
        .then(|| (f64::from(rate.Numerator) * 1000.0 / f64::from(rate.Denominator)).round() as u32);
    Ok(DisplayPath {
        target: string(&device.monitorDevicePath),
        model: string(&device.monitorFriendlyDeviceName),
        pixels,
        dpi: dpi(pixels)?,
        refresh_mhz,
    })
}

fn dpi(pixels: Area) -> Result<u32> {
    // SAFETY: a hidden PMv2 top-level probe on the source, not a wallpaper
    // child (which inherits the shell parent's DPI even on a second monitor).
    unsafe {
        let probe: HWND = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            w!("STATIC"),
            null(),
            WS_POPUP,
            pixels.x,
            pixels.y,
            1,
            1,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        );
        if probe.is_null() {
            return Err(QUERY_FAILED);
        }
        let dpi = GetDpiForWindow(probe);
        DestroyWindow(probe);
        (dpi != 0).then_some(dpi).ok_or(QUERY_FAILED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quarter_turns_swap_the_source_size() {
        for (rotation, size) in [
            (DISPLAYCONFIG_ROTATION_IDENTITY, (1920, 1080)),
            (DISPLAYCONFIG_ROTATION_ROTATE90, (1080, 1920)),
            (DISPLAYCONFIG_ROTATION_ROTATE180, (1920, 1080)),
            (DISPLAYCONFIG_ROTATION_ROTATE270, (1080, 1920)),
        ] {
            assert_eq!(oriented(1920, 1080, rotation), size);
        }
    }
}
