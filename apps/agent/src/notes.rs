//! Files that the notes for AIs take in: Claude Code reads `@docs/style.md` in a `CLAUDE.md` as if it stood
//! there. So whoever writes that file writes the notes.

use std::io::Read as _;
use std::path::{Path, PathBuf};

use crate::folder::{in_the_project, open_plain};
use crate::settings::NOTES;

/// So far one file leads to the next, as Claude Code's docs say.
const STEPS: usize = 5;
const MOST_READ: u64 = 1024 * 1024;

/// Those in `folder`, a real path, that its own notes and the ones `below` name, and the ones that these
/// name. By a link too.
pub fn taken_in(folder: &Path, below: &[PathBuf]) -> Vec<PathBuf> {
    let mut from: Vec<_> = NOTES.map(|name| folder.join(name)).into();
    from.extend_from_slice(below);
    // One of them can be a link, and then it's the file there that's read.
    let links = from
        .iter()
        .filter_map(|note| Some((note, note.canonicalize().ok()?)));
    let links = links.filter(|(note, real)| *note != real);
    let mut all: Vec<_> = links
        .filter_map(|(_, real)| in_the_project(folder, &real))
        .collect();
    for _ in 0..STEPS {
        let named = from.iter().flat_map(|note| named_in(note, folder));
        let mut new: Vec<_> = named.filter(|file| !all.contains(file)).collect();
        new.sort();
        new.dedup();
        all.extend(new.iter().cloned());
        from = new;
    }
    all
}

fn named_in(note: &Path, folder: &Path) -> Vec<PathBuf> {
    let mut text = Vec::new();
    let Some(file) = open_plain(note) else {
        return Vec::new();
    };
    // What can't be read to its end names what it named so far.
    let _ = file.take(MOST_READ).read_to_end(&mut text);
    let text = String::from_utf8_lossy(&text);
    let beside = note.parent().unwrap_or(folder);
    let words = text.split_whitespace();
    let names = words.filter_map(|word| {
        word.trim_start_matches(['(', '"', '\'', '`'])
            .strip_prefix('@')
    });
    let names = names.map(|name| name.trim_end_matches([',', '.', ';', ':', ')', '"', '\'', '`']));
    let files = names.filter(|name| !name.is_empty()).flat_map(|name| {
        let named = in_the_project(folder, &beside.join(name));
        let named =
            named.filter(|file| file.is_file() || file.extension().is_some_and(|it| it == "md"));
        let real = named.as_ref().and_then(|file| file.canonicalize().ok());
        let real = real.and_then(|real| in_the_project(folder, &real));
        named.into_iter().chain(real)
    });
    files.collect()
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn what_the_notes_take_in_is_found_to_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap();
        fs::create_dir_all(folder.join("docs")).unwrap();
        let put = |file: &str, text: &str| fs::write(folder.join(file), text).unwrap();
        put(
            "CLAUDE.md",
            "See @docs/style.md, and (@docs/none.md). Ask @mira. @../out.md @README",
        );
        put(
            "docs/style.md",
            "@more.txt @style.md @/etc/hosts @~/x.md @linked.md",
        );
        put("docs/more.txt", "@../../x.md");
        put("README", "");
        put("docs/real", "");
        std::os::unix::fs::symlink("real", folder.join("docs/linked.md")).unwrap();
        put("docs/for-others", "");
        std::os::unix::fs::symlink("docs/for-others", folder.join("AGENTS.md")).unwrap();
        put("docs/AGENTS.md", "@deep.md");
        let deep = folder.join("docs/deep.md");
        assert!(!taken_in(&folder, &[]).contains(&deep));
        assert!(taken_in(&folder, &[folder.join("docs/AGENTS.md")]).contains(&deep));
        let mut named = taken_in(&folder, &[]);
        named.sort();
        let like_this = [
            "README",
            "docs/for-others",
            "docs/linked.md",
            "docs/more.txt",
            "docs/none.md",
            "docs/real",
            "docs/style.md",
        ];
        let like_this = like_this.map(|name| folder.join(name));
        // Its own folder may have a tilde for a name, and then it's that one.
        named.retain(|file| !file.starts_with(folder.join("docs/~")));
        assert_eq!(named, like_this);
    }
}
