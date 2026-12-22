//! Inspect the shipped image, not a second GUI-subsystem launcher.
#![cfg(windows)]

#[test]
fn executable_preserves_shell_waiting_and_requests_detached_allocation() {
    let image = std::fs::read(env!("CARGO_BIN_EXE_asciimural")).unwrap();
    let pe = u32::from_le_bytes(image[0x3c..0x40].try_into().unwrap()) as usize;
    assert_eq!(&image[pe..pe + 4], b"PE\0\0");
    let subsystem = u16::from_le_bytes(image[pe + 24 + 68..pe + 24 + 70].try_into().unwrap());
    assert_eq!(subsystem, 3, "must remain a console-subsystem executable");
    // build.rs embeds the manifest only with the MSVC linker.
    if !cfg!(target_env = "msvc") {
        return;
    }
    for declaration in [
        ">PerMonitorV2</",
        "http://schemas.microsoft.com/SMI/2016/WindowsSettings",
        "{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}",
    ] {
        assert!(
            image
                .windows(declaration.len())
                .any(|w| w == declaration.as_bytes()),
            "missing desktop manifest declaration: {declaration}"
        );
    }
    assert!(
        image
            .windows(b">detached</".len())
            .any(|w| w == b">detached</"),
        "the shipped executable must embed the detached console allocation manifest"
    );
    assert!(
        image
            .windows(b"http://schemas.microsoft.com/SMI/2024/WindowsSettings".len())
            .any(|w| w == b"http://schemas.microsoft.com/SMI/2024/WindowsSettings")
    );
}
