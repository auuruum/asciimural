//! Caller-visible Windows login behavior; never opens a real registry key.
use asciimural_platform::login::{RunEntry, RunStore, State, WindowsStartup};
use std::io;

#[derive(Default)]
struct Registry {
    entry: Option<RunEntry>,
    blocked: bool,
}

impl RunStore for Registry {
    fn read(&self) -> io::Result<Option<RunEntry>> {
        Ok(self.entry.clone())
    }

    fn write(&mut self, command: &str) -> io::Result<()> {
        self.entry = Some(RunEntry::Command(command.into()));
        Ok(())
    }

    fn remove(&mut self) -> io::Result<()> {
        self.entry = None;
        Ok(())
    }

    fn blocked(&self) -> io::Result<bool> {
        Ok(self.blocked)
    }
}

#[test]
fn native_failures_are_reported_and_repeat_enable_needs_no_write_access() {
    struct Denied {
        entry: Option<RunEntry>,
        read_denied: bool,
    }
    impl RunStore for Denied {
        fn read(&self) -> io::Result<Option<RunEntry>> {
            if self.read_denied {
                Err(io::Error::from(io::ErrorKind::PermissionDenied))
            } else {
                Ok(self.entry.clone())
            }
        }
        fn write(&mut self, _: &str) -> io::Result<()> {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        }
        fn remove(&mut self) -> io::Result<()> {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        }
    }
    let startup = WindowsStartup::new(r"C:\Apps\asciimural.exe", false);
    let mut registry = Denied {
        entry: None,
        read_denied: true,
    };
    assert_eq!(
        startup.state(&registry).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    assert!(startup.set(&mut registry, true).is_err());
    registry.read_denied = false;
    assert!(startup.set(&mut registry, true).is_err());
    assert_eq!(startup.state(&registry).unwrap(), State::Off);
    registry.entry = Some(RunEntry::Command(
        r#""C:\Apps\asciimural.exe" daemon --login"#.into(),
    ));
    startup.set(&mut registry, true).unwrap();
    assert!(startup.set(&mut registry, false).is_err());
    assert_eq!(startup.state(&registry).unwrap(), State::On);
}

#[test]
fn windows_disabled_startup_is_reported_without_bypassing_the_os_choice() {
    let startup = WindowsStartup::new(r"C:\Apps\asciimural.exe", false);
    let mut registry = Registry::default();
    startup.set(&mut registry, true).unwrap();
    registry.blocked = true;
    assert_eq!(startup.state(&registry).unwrap(), State::Blocked);
    let original = registry.entry.clone();
    assert!(startup.set(&mut registry, true).is_err());
    assert_eq!(registry.entry, original);
    startup.set(&mut registry, false).unwrap();
    assert_eq!(startup.state(&registry).unwrap(), State::Off);
    assert!(
        registry.blocked,
        "disabling must not rewrite Windows' approval data"
    );
    assert!(startup.set(&mut registry, true).is_err());
    assert_eq!(startup.state(&registry).unwrap(), State::Blocked);
}

#[test]
fn invalid_or_overlong_commands_are_rejected_without_registration() {
    // Run's documented 260-character maximum is measured in Windows UTF-16.
    for exe in [
        "relative.exe".to_owned(),
        "C:\\bad\"path.exe".to_owned(),
        "C:\\bad\0path.exe".to_owned(),
        format!("C:\\{}\\asciimural.exe", "x".repeat(245)),
        format!("C:\\{}\\asciimural.exe", "🦀".repeat(120)),
    ] {
        let startup = WindowsStartup::new(&exe, false);
        let mut registry = Registry::default();
        assert!(
            startup.set(&mut registry, true).is_err(),
            "accepted {exe:?}"
        );
        assert_eq!(registry.entry, None);
    }
}

#[test]
fn portable_cannot_even_read_the_installed_registration() {
    struct Inaccessible;
    impl RunStore for Inaccessible {
        fn read(&self) -> io::Result<Option<RunEntry>> {
            panic!("portable read installed startup")
        }
        fn write(&mut self, _: &str) -> io::Result<()> {
            panic!("portable wrote installed startup")
        }
        fn remove(&mut self) -> io::Result<()> {
            panic!("portable removed installed startup")
        }
    }
    let startup = WindowsStartup::new(r"D:\Portable\asciimural.exe", true);
    let mut registry = Inaccessible;
    assert_eq!(startup.state(&registry).unwrap(), State::Portable);
    assert!(startup.set(&mut registry, true).is_err());
    assert!(startup.set(&mut registry, false).is_err());
}

#[test]
fn foreign_stale_and_malformed_entries_are_never_claimed_or_removed() {
    let startup = WindowsStartup::new(r"C:\Apps\asciimural.exe", false);
    for entry in [
        RunEntry::Command(r#""C:\Old Copy\asciimural.exe" daemon --login"#.into()),
        RunEntry::Command(r#""C:\Apps\asciimural.exe" --other-command"#.into()),
        RunEntry::Other,
    ] {
        let mut registry = Registry {
            entry: Some(entry.clone()),
            ..Registry::default()
        };
        assert_eq!(startup.state(&registry).unwrap(), State::Foreign);
        assert!(startup.set(&mut registry, true).is_err());
        assert!(startup.set(&mut registry, false).is_err());
        assert_eq!(registry.entry, Some(entry));
    }
}

#[test]
fn login_is_opt_in_and_repeat_enable_starts_only_this_daemon() {
    let startup = WindowsStartup::new(r"C:\Users\Zoë\My Apps\asciimural.exe", false);
    let mut registry = Registry::default();
    assert_eq!(startup.state(&registry).unwrap(), State::Off);
    startup.set(&mut registry, true).unwrap();
    assert_eq!(startup.state(&registry).unwrap(), State::On);
    assert_eq!(
        registry.entry,
        Some(RunEntry::Command(
            r#""C:\Users\Zoë\My Apps\asciimural.exe" daemon --login"#.into()
        ))
    );
    startup.set(&mut registry, true).unwrap();
    assert_eq!(startup.state(&registry).unwrap(), State::On);
    startup.set(&mut registry, false).unwrap();
    assert_eq!(startup.state(&registry).unwrap(), State::Off);
    startup.set(&mut registry, false).unwrap();
}
