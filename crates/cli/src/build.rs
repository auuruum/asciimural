//! Compile trusted local Rust source with Cargo, then pack the portable module.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use asciimural_core::Wallpaper;
use asciimural_core::asc::{
    Content, MAX_FILE_BYTES, MAX_WASM_BYTES, Meta, SCRIPT_ABI, Script, SourceFile,
};
use asciimural_script::{Engine, Instance, Limits};
use serde_json::Value;

use crate::BoxError;

const TARGET: &str = "wasm32-unknown-unknown";

pub fn pack(path: &Path, out: Option<&Path>, include_source: bool) -> Result<(), BoxError> {
    let path = path
        .canonicalize()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let is_rust_file = path.extension().is_some_and(|ext| ext == "rs");
    let temporary = is_rust_file.then(tempfile::tempdir).transpose()?;
    let (manifest, default_out, name) = if let Some(dir) = &temporary {
        let manifest = wrap_source(&path, dir.path())?;
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Wallpaper");
        (manifest, path.with_extension("asc"), Some(name))
    } else {
        let manifest = if path.is_dir() {
            path.join("Cargo.toml")
        } else {
            path
        };
        if !manifest.ends_with("Cargo.toml") {
            return Err("pass a .rs file, script crate folder, or Cargo.toml".into());
        }
        let out = parent(&manifest)?.with_extension("asc");
        (manifest, out, None)
    };
    let meta = metadata(&manifest, name)?;
    let artifact = compile(&manifest)?;
    if fs::metadata(&artifact)?.len() > MAX_WASM_BYTES as u64 {
        return Err(format!(
            "the compiled module exceeds the {} MiB .asc limit",
            MAX_WASM_BYTES / 1024 / 1024
        )
        .into());
    }
    let wasm = fs::read(&artifact)?;
    let program = Engine::new()?.compile(&wasm)?;
    // Verify the SDK exports before writing a wallpaper that won't start.
    Instance::start(&program, 0, Limits::default())?;

    let mut sources = Vec::new();
    if include_source {
        let root = parent(&manifest)?;
        sources.push(SourceFile {
            path: "Cargo.toml".into(),
            text: fs::read_to_string(&manifest)?,
        });
        let src = root.join("src");
        if src.is_dir() {
            collect_sources(root, &src, &mut sources)?;
        }
        sources.sort_by(|a, b| a.path.cmp(&b.path));
    }
    let wallpaper = Wallpaper {
        meta,
        content: Content::Script(Script {
            abi: SCRIPT_ABI,
            wasm,
            sources,
        }),
    };
    let text = wallpaper.to_asc()?;
    if text.len() > MAX_FILE_BYTES {
        return Err("the .asc file is too large; try --no-source".into());
    }
    let out = out.unwrap_or(&default_out);
    fs::write(out, text).map_err(|e| format!("{}: {e}", out.display()))?;
    println!("{}", out.display());
    Ok(())
}

fn parent(path: &Path) -> Result<&Path, BoxError> {
    path.parent()
        .ok_or_else(|| format!("{}: no parent folder", path.display()).into())
}

fn metadata(manifest: &Path, fallback: Option<&str>) -> Result<Meta, BoxError> {
    let doc: toml::Table = fs::read_to_string(manifest)
        .map_err(|e| format!("{}: {e}", manifest.display()))?
        .parse()?;
    let package = doc
        .get("package")
        .and_then(toml::Value::as_table)
        .ok_or("the script manifest must have a [package] section")?;
    let mut table = match package.get("metadata").and_then(|v| v.get("asciimural")) {
        Some(v) => v
            .as_table()
            .ok_or("package.metadata.asciimural must be a table")?
            .clone(),
        None => toml::Table::new(),
    };
    if let Some(key) = table.keys().find(|k| {
        !matches!(
            k.as_str(),
            "name" | "author" | "description" | "accent" | "fps" | "input" | "fg" | "bg"
        )
    }) {
        return Err(format!("unknown package.metadata.asciimural field: {key}").into());
    }
    let name = fallback
        .or_else(|| package.get("name").and_then(toml::Value::as_str))
        .unwrap_or("Wallpaper");
    table
        .entry("name")
        .or_insert_with(|| toml::Value::String(name.into()));
    table.insert("kind".into(), toml::Value::String("script".into()));
    table.insert("abi".into(), toml::Value::Integer(i64::from(SCRIPT_ABI)));
    // Use the same validation as the loader. This module is just the wasm header.
    let header = format!(
        "asciimural 1\n{}---\n@wasm\nAGFzbQEAAAA=\n",
        toml::to_string(&table)?
    );
    Ok(Wallpaper::parse(&header)
        .map_err(|e| format!("{}: script metadata: {e}", manifest.display()))?
        .wallpaper
        .meta)
}

fn compile(manifest: &Path) -> Result<PathBuf, BoxError> {
    let canonical_manifest = manifest.canonicalize()?;
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(cargo);
    // Scripts run every frame: optimize across crates (fire draws 26%
    // faster with these). The script's own environment still wins.
    for (key, value) in [
        ("CARGO_PROFILE_RELEASE_LTO", "true"),
        ("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", "1"),
    ] {
        if std::env::var_os(key).is_none() {
            command.env(key, value);
        }
    }
    let result = command
        .current_dir(parent(manifest)?)
        .args([
            "build",
            "--release",
            "--target",
            TARGET,
            "--lib",
            "--message-format=json-render-diagnostics",
        ])
        .arg("--manifest-path")
        .arg(manifest)
        .stderr(std::process::Stdio::inherit())
        .output()
        .map_err(|e| {
            format!("can't run cargo: {e}; install Rust and run rustup target add {TARGET}")
        })?;
    let mut artifact = None;
    for line in String::from_utf8_lossy(&result.stdout).lines() {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match message["reason"].as_str() {
            Some("compiler-message") => {
                if let Some(rendered) = message["message"]["rendered"].as_str() {
                    eprint!("{rendered}");
                }
            }
            Some("compiler-artifact") => {
                let same_manifest = message["manifest_path"]
                    .as_str()
                    .and_then(|s| Path::new(s).canonicalize().ok())
                    .is_some_and(|p| p == canonical_manifest);
                if same_manifest && let Some(files) = message["filenames"].as_array() {
                    artifact = files
                        .iter()
                        .filter_map(Value::as_str)
                        .map(PathBuf::from)
                        .find(|p| p.extension().is_some_and(|ext| ext == "wasm"));
                }
            }
            _ => {}
        }
    }
    if !result.status.success() {
        return Err(format!(
            "cargo failed to build {} for {TARGET} ({})",
            manifest.display(),
            result.status
        )
        .into());
    }
    artifact.ok_or_else(|| {
        "no .wasm from Cargo; set [lib] crate-type = [\"cdylib\"] and use wallpaper!(YourType)"
            .into()
    })
}

fn collect_sources(root: &Path, dir: &Path, out: &mut Vec<SourceFile>) -> Result<(), BoxError> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            collect_sources(root, &path, out)?;
        } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "rs") {
            let rel = path.strip_prefix(root)?;
            let parts = rel
                .iter()
                .map(|p| p.to_str().ok_or("source paths must be UTF-8"))
                .collect::<Result<Vec<_>, _>>()?;
            out.push(SourceFile {
                path: parts.join("/"),
                text: fs::read_to_string(path)?,
            });
        }
    }
    Ok(())
}

// A loose .rs file is built with the SDK source that matches this binary.
fn wrap_source(file: &Path, dir: &Path) -> Result<PathBuf, BoxError> {
    let manifest = dir.join("Cargo.toml");
    fs::write(
        &manifest,
        r#"[package]
name = "wallpaper"
version = "0.0.0"
edition = "2024"
publish = false

[lib]
crate-type = ["cdylib"]

[dependencies]
asciimural-sdk = { path = "sdk" }

[workspace]
"#,
    )?;
    fs::create_dir(dir.join("src"))?;
    fs::copy(file, dir.join("src/lib.rs"))?;
    fs::create_dir_all(dir.join("sdk/src"))?;
    fs::write(
        dir.join("sdk/Cargo.toml"),
        format!(
            "[package]\nname = \"asciimural-sdk\"\nversion = \"{}\"\nedition = \"2024\"\npublish = false\n",
            env!("CARGO_PKG_VERSION")
        ),
    )?;
    for (name, source) in [
        ("lib.rs", include_str!("../../sdk/src/lib.rs")),
        ("abi.rs", include_str!("../../sdk/src/abi.rs")),
        ("math.rs", include_str!("../../sdk/src/math.rs")),
        ("rt.rs", include_str!("../../sdk/src/rt.rs")),
    ] {
        fs::write(dir.join("sdk/src").join(name), source)?;
    }
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_uses_the_asc_rules() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Cargo.toml");
        fs::write(&file, "[package]\nname = 'demo'\n[package.metadata.asciimural]\nname = 'Demo'\ninput = ['mouse']\nfps = 12\n").unwrap();
        let meta = metadata(&file, None).unwrap();
        assert_eq!(meta.name, "Demo");
        assert_eq!(meta.fps, Some(12.0));
        assert_eq!(meta.input, [asciimural_core::asc::Input::Mouse]);
        fs::write(
            &file,
            "[package]\nname = 'demo'\n[package.metadata.asciimural]\nfps = 9999\n",
        )
        .unwrap();
        assert!(
            metadata(&file, None)
                .unwrap_err()
                .to_string()
                .contains("fps")
        );
    }
}
