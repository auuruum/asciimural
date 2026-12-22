//! Wallpapers that ship inside the binary, so asciimural shows something
//! before the user picks anything. Their sources are in `examples/`.

use crate::Wallpaper;

/// Name and `.asc` text of every built-in wallpaper.
pub const ALL: &[(&str, &str)] = &[
    ("fire", include_str!("../../../examples/fire.asc")),
    ("moon", include_str!("../../../examples/moon.asc")),
    ("donut", include_str!("../../../examples/donut.asc")),
    // The original frame animation is distinct from the live fire.
    (
        "fire-shader",
        include_str!("../../../examples/shaders/fire.asc"),
    ),
    (
        "planet",
        include_str!("../../../examples/shaders/planet.asc"),
    ),
    ("earth", include_str!("../../../examples/shaders/earth.asc")),
    (
        "ouranos",
        include_str!("../../../examples/shaders/ouranos.asc"),
    ),
];

/// The names, for messages and listings.
pub fn names() -> impl Iterator<Item = &'static str> {
    ALL.iter().map(|(name, _)| *name)
}

/// The built-in wallpaper called `name`.
pub fn get(name: &str) -> Option<Wallpaper> {
    let (_, text) = ALL.iter().find(|(n, _)| *n == name)?;
    let parsed = Wallpaper::parse(text).expect("built-in wallpapers are valid");
    Some(parsed.wallpaper)
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_builtin_parses() {
        for name in super::names() {
            assert!(super::get(name).is_some(), "{name}");
        }
        assert!(super::get("nope").is_none());
    }
}
