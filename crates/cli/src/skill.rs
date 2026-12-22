//! The `asciimural-wallpaper` skill for coding agents (ADR 0025), compiled
//! into the binary so it always matches the installed version. Its source
//! is `skills/asciimural-wallpaper/`.

use std::path::{Path, PathBuf};

use crate::BoxError;

pub const NAME: &str = "asciimural-wallpaper";

macro_rules! skill_files {
    ($($path:literal),* $(,)?) => {
        /// Every file of the skill: path inside the skill folder, text.
        pub const FILES: &[(&str, &str)] = &[
            $(($path, include_str!(concat!("../../../skills/asciimural-wallpaper/", $path)))),*
        ];
    };
}

skill_files!(
    "SKILL.md",
    "references/shader-api.md",
    "references/asc-format.md",
    "references/script-abi.md",
    "references/performance.md",
    "gallery/plasma.asc",
    "gallery/rain.asc",
    "gallery/stars.asc",
    "gallery/tunnel.asc",
    "gallery/fire.asc",
    "gallery/planet.asc",
    "gallery/ouranos.asc",
    "gallery/earth.asc",
    "gallery/life.asc",
    "gallery/ripples.asc",
);

/// Writes the skill into `dir/asciimural-wallpaper`, replacing an older
/// copy of it.
pub fn write(dir: &Path) -> Result<PathBuf, BoxError> {
    let target = dir.join(NAME);
    let ours = std::fs::read_to_string(target.join("SKILL.md"))
        .is_ok_and(|s| s.contains(&format!("name: {NAME}")));
    if target.exists() && !ours {
        return Err(format!(
            "{} is not an installed {NAME} skill; refusing to overwrite",
            target.display()
        )
        .into());
    }
    for (path, text) in FILES {
        let file = target.join(path);
        std::fs::create_dir_all(file.parent().expect("inside the skill"))
            .map_err(|e| format!("{}: {e}", file.display()))?;
        std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))?;
    }
    Ok(target)
}

pub fn install(print: bool, dir: Option<&Path>) -> Result<(), BoxError> {
    if print {
        print!("{}", FILES[0].1);
        return Ok(());
    }
    let dirs: Vec<PathBuf> = match dir {
        Some(d) => vec![d.to_path_buf()],
        None => {
            let home = directories::BaseDirs::new()
                .ok_or("can't find the home folder")?
                .home_dir()
                .to_path_buf();
            vec![home.join(".agents/skills"), home.join(".claude/skills")]
        }
    };
    for d in dirs {
        let at = write(&d)?;
        println!("installed {}", at.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// The skill folder holds exactly the embedded files, and its copies
    /// of the docs and the gallery are current. Refresh them with
    /// `ASCIIMURAL_UPDATE_SKILL=1 cargo test -p asciimural-cli skill`.
    #[test]
    fn skill_is_complete_and_current() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let skill = root.join("skills/asciimural-wallpaper");
        let update = std::env::var_os("ASCIIMURAL_UPDATE_SKILL").is_some();
        let sources = [
            ("references/shader-api.md", root.join("docs/shader-api.md")),
            ("references/asc-format.md", root.join("docs/asc-format.md")),
            ("references/script-abi.md", root.join("docs/script-abi.md")),
        ];
        let mut expected: Vec<(String, std::path::PathBuf)> = sources
            .iter()
            .map(|(p, s)| (p.to_string(), s.clone()))
            .collect();
        for entry in std::fs::read_dir(root.join("examples/shaders")).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "asc") {
                let name = path.file_name().unwrap().to_str().unwrap();
                expected.push((format!("gallery/{name}"), path.clone()));
            }
        }
        for (copy, source) in &expected {
            let want = std::fs::read_to_string(source).unwrap();
            let at = skill.join(copy);
            if update {
                std::fs::write(&at, &want).unwrap();
            }
            let have = std::fs::read_to_string(&at).unwrap_or_default();
            assert!(
                have == want,
                "{copy} is out of date with {}; run ASCIIMURAL_UPDATE_SKILL=1 cargo test -p asciimural-cli skill",
                source.display()
            );
            assert!(
                super::FILES.iter().any(|(p, _)| p == copy),
                "{copy} is not embedded in crates/cli/src/skill.rs"
            );
        }
        for (path, _) in super::FILES {
            assert!(skill.join(path).is_file(), "{path} is embedded but missing");
        }
    }

    #[test]
    fn writes_and_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let at = super::write(dir.path()).unwrap();
        std::fs::write(at.join("old.md"), "stale").unwrap();
        super::write(dir.path()).unwrap();
        assert!(at.join("SKILL.md").is_file());
        assert!(at.join("gallery/life.asc").is_file());
        assert!(at.join("old.md").exists(), "leave user files alone");
    }
}
