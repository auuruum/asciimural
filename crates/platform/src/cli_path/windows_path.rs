//! Windows PATH text, edited without disturbing anything else in it.
//!
//! Segments are separated by `;`, and double quotes protect a `;` inside
//! one. Empty segments, `%VARIABLE%` references, quotes, spelling and order
//! are kept exactly: only one whole segment is ever added or taken out.

use std::ops::Range;

/// Where each segment is in `text`, empty ones included.
pub fn segments(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    for (i, c) in text.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => {
                out.push(start..i);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(start..text.len());
    out
}

/// How Windows compares folders: no quotes, one kind of separator, no
/// trailing separator (except on a drive root) and no case.
pub fn key(segment: &str) -> String {
    let mut s: String = segment
        .chars()
        .filter(|&c| c != '"')
        .map(|c| if c == '/' { '\\' } else { c })
        .collect();
    while s.ends_with('\\') && s.len() > 3 {
        s.pop();
    }
    s.to_lowercase()
}

/// The segments of `text` that name `folder`, with `%VARIABLE%`s expanded
/// for the comparison only.
pub fn matches(text: &str, folder: &str, expand: &dyn Fn(&str) -> String) -> Vec<Range<usize>> {
    let want = key(&expand(folder));
    segments(text)
        .into_iter()
        .filter(|r| !text[r.clone()].is_empty() && key(&expand(&text[r.clone()])) == want)
        .collect()
}

/// `text` with `segment` added last. A trailing `;` stays last, so
/// [`remove`] gives back exactly `text`.
pub fn append(text: &str, segment: &str) -> String {
    match text.strip_suffix(';') {
        Some(base) => format!("{base};{segment};"),
        None if text.is_empty() => segment.to_owned(),
        None => format!("{text};{segment}"),
    }
}

/// `text` without the segment at `range` and one separator next to it.
pub fn remove(text: &str, range: Range<usize>) -> String {
    let (start, end) = if range.start > 0 {
        (range.start - 1, range.end)
    } else if range.end < text.len() {
        (range.start, range.end + 1)
    } else {
        (range.start, range.end)
    };
    format!("{}{}", &text[..start], &text[end..])
}

/// UTF-16 units Windows allows in one environment variable, without the
/// terminator.
pub const MAX_UNITS: usize = 32_766;

#[cfg(test)]
mod tests {
    use super::*;

    fn none(s: &str) -> String {
        s.to_owned()
    }

    fn texts(text: &str) -> Vec<&str> {
        segments(text).into_iter().map(|r| &text[r]).collect()
    }

    #[test]
    fn segments_keep_empty_ones_and_quoted_separators() {
        assert_eq!(texts(""), [""]);
        assert_eq!(texts("A;;B;"), ["A", "", "B", ""]);
        assert_eq!(
            texts(r#"C:\a;"D:\b;c";%X%\bin"#),
            [r"C:\a", r#""D:\b;c""#, r"%X%\bin"]
        );
    }

    #[test]
    fn appending_then_removing_gives_back_the_exact_text() {
        let ours = r"C:\Users\Zoë\AppData\Local\Programs\asciimural 日本";
        for text in [
            "",
            ";",
            "A",
            "A;",
            "A;;",
            ";;A",
            r"%USERPROFILE%\bin;;C:\x;",
            r#""C:\semi;colon";%LOCALAPPDATA%\Microsoft\WindowsApps"#,
        ] {
            let added = append(text, ours);
            let found = matches(&added, ours, &none);
            assert_eq!(found.len(), 1, "{added:?}");
            assert_eq!(&added[found[0].clone()], ours);
            assert_eq!(remove(&added, found[0].clone()), text, "{added:?}");
        }
        assert_eq!(append("A;B;", "C"), "A;B;C;");
        assert_eq!(append("A", "C"), "A;C");
    }

    #[test]
    fn removal_after_external_edits_keeps_them() {
        // The user moved our entry first and added their own around it.
        let text = r"C:\ours;C:\Tools;%GOPATH%\bin;;D:\Later";
        let found = matches(text, r"C:\ours", &none);
        assert_eq!(
            remove(text, found[0].clone()),
            r"C:\Tools;%GOPATH%\bin;;D:\Later"
        );
        let text = r"C:\Tools;C:\ours;D:\Later";
        let found = matches(text, r"C:\ours", &none);
        assert_eq!(remove(text, found[0].clone()), r"C:\Tools;D:\Later");
    }

    #[test]
    fn folders_compare_like_windows_does() {
        let expand = |s: &str| s.replace("%LOCALAPPDATA%", r"C:\Users\Zoë\AppData\Local");
        let text = r#"C:/USERS/ZOË/appdata/local/Programs/asciimural\;"%LOCALAPPDATA%\Programs\asciimural";C:\Other"#;
        let ours = r"C:\Users\Zoë\AppData\Local\Programs\asciimural";
        assert_eq!(matches(text, ours, &expand).len(), 2);
        assert_eq!(key(r"C:\"), r"c:\");
        assert!(matches(";;", ours, &expand).is_empty());
    }
}
