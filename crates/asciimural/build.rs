fn main() {
    println!("cargo:rerun-if-changed=asciimural.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // /MANIFEST is link.exe syntax, and Rust's GNU toolchain ships no
        // resource compiler to embed the file another way.
        if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
            println!(
                "cargo:warning=built without asciimural.manifest; ship the windows-msvc build"
            );
            return;
        }
        // Keep the console subsystem so cmd and PowerShell wait and preserve
        // exit status. Only the allocation policy changes on Windows 11 24H2+.
        let manifest = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("asciimural.manifest");
        println!("cargo:rustc-link-arg-bin=asciimural=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=asciimural=/MANIFESTINPUT:{}",
            manifest.display()
        );
    }
}
