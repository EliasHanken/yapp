//! Names of entries in an export's zip. Parts of them come from what people typed
//! (workspace and channel names, usernames, file names), so each part is cut down to
//! letters, digits and a few marks: never a `/` or `\`, never `.` or `..`, never a
//! control or bidirectional character, never a name Windows reserves. Unzipping it
//! anywhere writes only inside the folder it's unzipped into.

use std::collections::HashSet;

/// The most characters one part of a name keeps.
const MAX_PART: usize = 60;

/// Names Windows won't create a file under, whatever their extension.
const RESERVED: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// `raw` as one safe part of a path: no separators, nothing hidden, never empty.
pub(super) fn part(raw: &str) -> String {
    let kept: String = raw
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '(' | ')' | ',') {
                c
            } else {
                '_'
            }
        })
        .take(MAX_PART)
        .collect();
    // Leading dots would hide it, or make `.`/`..`; trailing dots and spaces Windows
    // drops, so two names could become one.
    let trimmed = kept.trim_matches(|c: char| c == '.' || c == ' ');
    if trimmed.is_empty() {
        return "_".to_owned();
    }
    let stem = trimmed.split('.').next().unwrap_or_default().to_lowercase();
    if RESERVED.contains(&stem.trim_end()) {
        format!("_{trimmed}")
    } else {
        trimmed.to_owned()
    }
}

/// The entry names given out so far, so no two are the same (in any case: macOS and
/// Windows don't tell `General.md` from `general.md`).
#[derive(Default)]
pub(super) struct Names {
    taken: HashSet<String>,
}

impl Names {
    /// A name under `dir` (already safe: made of [`part`]s and `/`) for `raw` with
    /// `ext`, unique in this zip: a second `general.md` is `general (2).md`.
    pub(super) fn claim(&mut self, dir: &str, raw: &str, ext: &str) -> String {
        let stem = part(raw);
        let mut n = 1;
        loop {
            let name = match n {
                1 => format!("{dir}/{stem}{ext}"),
                _ => format!("{dir}/{stem} ({n}){ext}"),
            };
            if self.taken.insert(name.to_lowercase()) {
                return name;
            }
            n += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_never_leaves_its_folder() {
        for raw in [
            "..",
            ".",
            "../../etc/passwd",
            "..\\..\\boot.ini",
            "/abs",
            "C:\\Windows",
            "a/b",
            "",
            "   ",
            "...",
            "\u{202e}gnp.exe",
            "nul\0byte",
        ] {
            let p = part(raw);
            assert!(!p.is_empty(), "{raw:?}");
            assert!(
                !p.contains(['/', '\\', '\0', '\u{202e}', ':']),
                "{raw:?} -> {p:?}"
            );
            assert!(!p.starts_with('.') && !p.ends_with('.'), "{raw:?} -> {p:?}");
            assert_ne!(p, "..");
        }
    }

    #[test]
    fn a_part_keeps_readable_names() {
        assert_eq!(part("general"), "general");
        assert_eq!(part("Café chat"), "Café chat");
        assert_eq!(part("notes.txt"), "notes.txt");
        assert_eq!(part("a".repeat(200).as_str()).len(), MAX_PART);
    }

    #[test]
    fn windows_reserved_names_are_changed() {
        assert_eq!(part("CON"), "_CON");
        assert_eq!(part("nul.txt"), "_nul.txt");
        assert_eq!(part("console"), "console");
    }

    #[test]
    fn claimed_names_are_unique_in_any_case() {
        let mut names = Names::default();
        assert_eq!(
            names.claim("markdown/w", "General", ".md"),
            "markdown/w/General.md"
        );
        assert_eq!(
            names.claim("markdown/w", "general", ".md"),
            "markdown/w/general (2).md"
        );
        assert_eq!(names.claim("markdown/w", "a/b", ".md"), "markdown/w/a_b.md");
        assert_eq!(
            names.claim("markdown/w", "a\\b", ".md"),
            "markdown/w/a_b (2).md"
        );
    }
}
