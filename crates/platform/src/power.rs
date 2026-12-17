//! Whether the computer runs on battery, for `save_battery`.
//!
//! - Linux: reads `/sys/class/power_supply`. Batteries in devices (a
//!   wireless mouse) are ignored; only the system's own battery counts.
//! - Windows: the system power source, not the Windows Battery Saver switch.
//! - macOS: not written yet; reports "not on battery".

/// True when a system battery is discharging and no charger is connected.
pub fn on_battery() -> bool {
    battery_state().unwrap_or(false)
}

/// None means the source is unknown. Watchers should retain their last
/// reliable reading rather than briefly lifting the cap on a probe failure.
pub fn battery_state() -> Option<bool> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
        let mut status = SYSTEM_POWER_STATUS::default();
        // SAFETY: the output is a writable SYSTEM_POWER_STATUS.
        if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
            return None;
        }
        windows_battery(status.ACLineStatus, status.BatteryFlag)
    }
    #[cfg(target_os = "linux")]
    {
        Some(linux::on_battery(std::path::Path::new(
            "/sys/class/power_supply",
        )))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Some(false)
    }
}

#[cfg(any(windows, test))]
fn windows_battery(ac: u8, flags: u8) -> Option<bool> {
    match (ac, flags) {
        (1, _) => Some(false),
        (0, 255) => None,
        (0, flags) => Some(flags & 128 == 0), // 128: no system battery
        _ => None,
    }
}

#[test]
fn windows_requires_a_known_offline_battery() {
    assert_eq!(windows_battery(0, 1), Some(true));
    assert_eq!(windows_battery(1, 8), Some(false));
    assert_eq!(windows_battery(0, 128), Some(false));
    assert_eq!(windows_battery(255, 1), None);
    assert_eq!(windows_battery(0, 255), None);
}

#[cfg(target_os = "linux")]
mod linux {
    use std::fs;
    use std::path::Path;

    pub fn on_battery(root: &Path) -> bool {
        let Ok(entries) = fs::read_dir(root) else {
            return false;
        };
        let read = |dir: &Path, name: &str| {
            fs::read_to_string(dir.join(name))
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        };
        let mut discharging = false;
        for entry in entries.flatten() {
            let dir = entry.path();
            match read(&dir, "type").as_str() {
                "Battery" => {
                    if read(&dir, "scope") == "Device" {
                        continue;
                    }
                    if read(&dir, "status") == "Discharging" {
                        discharging = true;
                    }
                }
                // Mains, USB, USB_C, Wireless...: a charger.
                _ => {
                    if read(&dir, "online") == "1" {
                        return false;
                    }
                }
            }
        }
        discharging
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::path::PathBuf;

        fn supply(root: &Path, name: &str, files: &[(&str, &str)]) {
            let dir = root.join(name);
            fs::create_dir_all(&dir).unwrap();
            for (f, v) in files {
                fs::write(dir.join(f), format!("{v}\n")).unwrap();
            }
        }

        fn root(test: &str) -> PathBuf {
            let dir = std::env::temp_dir()
                .join(format!("asciimural-power-{}-{test}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            dir
        }

        #[test]
        fn desktop_with_a_wireless_mouse_is_not_on_battery() {
            let r = root("mouse");
            supply(
                &r,
                "hidpp_battery_0",
                &[
                    ("type", "Battery"),
                    ("scope", "Device"),
                    ("status", "Discharging"),
                ],
            );
            assert!(!on_battery(&r));
            fs::remove_dir_all(r).unwrap();
        }

        #[test]
        fn unplugged_laptop_is_on_battery() {
            let r = root("unplugged");
            supply(&r, "AC", &[("type", "Mains"), ("online", "0")]);
            supply(
                &r,
                "BAT0",
                &[("type", "Battery"), ("status", "Discharging")],
            );
            assert!(on_battery(&r));
            fs::remove_dir_all(r).unwrap();
        }

        #[test]
        fn plugged_in_laptop_is_not_on_battery() {
            let r = root("plugged");
            supply(&r, "AC", &[("type", "Mains"), ("online", "1")]);
            supply(&r, "BAT0", &[("type", "Battery"), ("status", "Charging")]);
            assert!(!on_battery(&r));
            fs::remove_dir_all(r).unwrap();
        }

        #[test]
        fn missing_folder_is_not_on_battery() {
            assert!(!on_battery(Path::new("/nonexistent/power_supply")));
        }
    }
}
