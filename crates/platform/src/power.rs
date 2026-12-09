//! Whether the computer runs on battery, for `save_battery`.
//!
//! - Linux: reads `/sys/class/power_supply`. Batteries in devices (a
//!   wireless mouse) are ignored; only the system's own battery counts.
//! - Windows and macOS: not written yet; reports "not on battery".

/// True when a system battery is discharging and no charger is connected.
pub fn on_battery() -> bool {
    #[cfg(target_os = "linux")]
    {
        linux::on_battery(std::path::Path::new("/sys/class/power_supply"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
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
