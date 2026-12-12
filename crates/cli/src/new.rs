//! `asciimural new NAME`: a folder with a working shader wallpaper and
//! everything a coding agent needs to work on it (ADR 0025).

use std::path::Path;

use crate::{BoxError, skill};

const TEMPLATE: &str = include_str!("new/template.asc");
const AGENTS: &str = include_str!("new/AGENTS.md");

pub fn run(name: &str) -> Result<(), BoxError> {
    let dir = Path::new(name);
    let title = dir
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.trim().is_empty())
        .ok_or("give the new wallpaper a name, for example `asciimural new rain`")?;
    if title.chars().count() > 64
        || title.contains(['"', '\\', '{', '}'])
        || title.chars().any(char::is_control)
    {
        return Err("the name must be at most 64 characters, without quotes, braces, control characters or backslashes".into());
    }
    if dir.exists() && dir.read_dir().map_or(true, |mut d| d.next().is_some()) {
        return Err(format!("{} already exists and isn't empty", dir.display()).into());
    }
    let file = format!("{title}.asc");
    let fill = |text: &str| {
        text.replace("{{name}}", title)
            .replace("{{file}}", &file)
            .replace("{{stem}}", title)
            .replace("{{file_arg}}", &shell_arg(&file))
    };
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    std::fs::write(dir.join(&file), fill(TEMPLATE))?;
    std::fs::write(dir.join("AGENTS.md"), fill(AGENTS))?;
    std::fs::write(dir.join("CLAUDE.md"), "@AGENTS.md\n")?;
    skill::write(&dir.join(".agents/skills"))?;
    skill::write(&dir.join(".claude/skills"))?;
    println!("made {}/", dir.display());
    println!("  {file}  a working shader wallpaper to edit");
    println!("  AGENTS.md, CLAUDE.md and the asciimural-wallpaper skill for coding agents");
    println!();
    println!(
        "next: cd {} && asciimural check {}",
        shell_arg(&dir.display().to_string()),
        shell_arg(&file)
    );
    Ok(())
}

/// `arg` as one shell word: quoted when it holds anything but plain
/// characters. Names never hold `"` (see [`run`]), so double quotes work
/// for Windows shells.
fn shell_arg(arg: &str) -> String {
    let plain = !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:+,@%".contains(c));
    if plain {
        arg.to_owned()
    } else if cfg!(windows) {
        format!("\"{arg}\"")
    } else {
        format!("'{}'", arg.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use asciimural_core::Wallpaper;

    #[test]
    fn makes_a_valid_wallpaper_and_the_skill() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("soft waves");
        super::run(target.to_str().unwrap()).unwrap();
        let text = std::fs::read_to_string(target.join("soft waves.asc")).unwrap();
        let w = Wallpaper::parse(&text).unwrap();
        assert!(w.warnings.is_empty(), "{:?}", w.warnings);
        assert_eq!(w.wallpaper.meta.name, "soft waves");
        assert_eq!(w.wallpaper.to_asc().unwrap(), text, "canonical");
        asciimural_shader::Program::compile(&w.wallpaper).unwrap();
        assert!(
            target
                .join(".claude/skills/asciimural-wallpaper/SKILL.md")
                .is_file()
        );
        assert!(
            target
                .join(".agents/skills/asciimural-wallpaper/gallery/fire.asc")
                .is_file()
        );
        assert_eq!(
            std::fs::read_to_string(target.join("CLAUDE.md")).unwrap(),
            "@AGENTS.md\n"
        );
        assert!(super::run(target.to_str().unwrap()).is_err(), "not twice");
        let agents = std::fs::read_to_string(target.join("AGENTS.md")).unwrap();
        if cfg!(unix) {
            assert!(
                agents.contains("asciimural check 'soft waves.asc' --json"),
                "{agents}"
            );
        }
    }

    #[test]
    fn shell_words() {
        use super::shell_arg;
        assert_eq!(shell_arg("rain.asc"), "rain.asc");
        if cfg!(unix) {
            assert_eq!(shell_arg("soft waves"), "'soft waves'");
            assert_eq!(shell_arg("it's"), r"'it'\''s'");
            assert_eq!(shell_arg("$x"), "'$x'");
        }
    }
}
