//! The example wallpapers load without warnings and are in canonical form.

use std::path::PathBuf;

use asciimural_core::Wallpaper;

#[test]
fn examples_are_valid_and_canonical() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut seen = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "asc") {
            continue;
        }
        seen += 1;
        let text = std::fs::read_to_string(&path).unwrap();
        let parsed = Wallpaper::parse(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert!(
            parsed.warnings.is_empty(),
            "{}: {:?}",
            path.display(),
            parsed.warnings
        );
        assert_eq!(
            parsed.wallpaper.to_asc().unwrap(),
            text,
            "{} is not in canonical form",
            path.display()
        );
    }
    assert!(
        seen >= 3,
        "expected the example wallpapers in {}",
        dir.display()
    );
}
