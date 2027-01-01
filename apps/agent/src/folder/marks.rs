//! By what something in the folder is known again. A command can move a folder out to where nothing is shut,
//! change what lies in it and move it back: it's the same folder then, and only what's in there tells.

use std::collections::BTreeSet;
use std::fs;
use std::io::{ErrorKind, Read as _};
use std::path::{Path, PathBuf};
use std::time::Instant;

use ring::digest::{Context, SHA256};
use serde::{Deserialize, Serialize};

use super::{TooLong, changed_at, is_a_folder, is_there, looks_like_git, number, open_plain};
use crate::settings::GIT_STEERS;

/// What it is, and when it last changed, or what it says where only some of that counts.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) struct Mark {
    name: PathBuf,
    changed: Option<(i64, i64)>,
    #[serde(default)]
    says: Option<String>,
}

impl Mark {
    fn of(name: &Path) -> Mark {
        Mark {
            name: name.to_owned(),
            changed: None,
            says: None,
        }
    }
}

/// How long all of a look may take. Every walk asks it at each entry, as a Stop waits for a
/// look to be over.
#[derive(Debug, Clone, Copy)]
pub(super) struct Until(pub Option<Instant>);

impl Until {
    pub fn goes_on(self) -> Result<(), TooLong> {
        match self.0.is_some_and(|until| Instant::now() >= until) {
            true => Err(TooLong { most: None }),
            false => Ok(()),
        }
    }
}

/// In these it's each file that counts.
const FOLDERS: [&str; 3] = ["hooks", "rebase-merge", "rebase-apply"];
/// Where git keeps repos within a repo.
const WITHIN: [&str; 2] = ["modules", "worktrees"];
/// A `.git` that's a file is one line.
const MOST_READ: u64 = 64 << 10;
/// Settings of a usual size. Of bigger ones the time counts.
const MOST_SETTINGS: u64 = 1 << 20;
const SETTINGS: [&str; 2] = ["config", "config.worktree"];

/// Another name that's never written, such as `CLAUDE.md`, and what's in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Kept")]
pub(super) struct Name {
    pub path: PathBuf,
    /// Nothing in a list from before we looked for it.
    is: Option<Is>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Is {
    on: Option<(u64, u64)>,
    changed: Option<(i64, i64)>,
    /// A mark of all that lies in a folder.
    inside: Option<String>,
}

/// As it stands in a file, where it was only the path once.
#[derive(Deserialize)]
#[serde(untagged)]
enum Kept {
    Path(PathBuf),
    Whole { path: PathBuf, is: Option<Is> },
}

impl From<Kept> for Name {
    fn from(kept: Kept) -> Name {
        match kept {
            Kept::Path(path) => Name { path, is: None },
            Kept::Whole { path, is } => Name { path, is },
        }
    }
}

impl Name {
    /// The one at `path`, if it's still there. In one that's `within` another name, that one's mark has
    /// all that's in it.
    pub fn at(path: PathBuf, within: bool, until: Until) -> Result<Option<Name>, TooLong> {
        let Ok(there) = fs::symlink_metadata(&path) else {
            return Ok(None);
        };
        // Of a link, what it leads to is what's read.
        let end = fs::metadata(&path).ok();
        let inside = match there.is_dir() && !within {
            true => Some(all_in(&path, until)?),
            false => None,
        };
        let is = Is {
            on: number(end.as_ref().unwrap_or(&there)),
            changed: changed_at(end.as_ref().unwrap_or(&there)),
            inside,
        };
        Ok(Some(Name { path, is: Some(is) }))
    }

    pub fn is_like(&self, before: &Name) -> bool {
        self.path == before.path && (before.is.is_none() || self.is == before.is)
    }
}

/// All that lies in `folder`, each by its name, its number and its last change.
fn all_in(folder: &Path, until: Until) -> Result<String, TooLong> {
    let mut all = Vec::new();
    let mut to_read = vec![folder.to_owned()];
    while let Some(inside) = to_read.pop() {
        for entry in fs::read_dir(&inside).into_iter().flatten().flatten() {
            until.goes_on()?;
            let (path, there) = (entry.path(), entry.metadata().ok());
            if there.as_ref().is_some_and(fs::Metadata::is_dir) {
                to_read.push(path.clone());
            }
            all.push((
                path,
                there.map(|there| (number(&there), changed_at(&there))),
            ));
        }
    }
    all.sort();
    let mut mark = Context::new(&SHA256);
    for one in all {
        mark.update(format!("{one:?}\n").as_bytes());
    }
    Ok(in_letters(mark.finish().as_ref()))
}

fn in_letters(mark: &[u8]) -> String {
    mark.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A link that leads out of the folder to another one. Git follows it, and no look of ours does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Link {
    pub path: PathBuf,
    to: PathBuf,
    /// What git goes by if it's asked there, as it also looks above. Nothing if it finds none.
    pub git: Option<Vec<Mark>>,
}

impl Link {
    /// The link at `path`, if it leads to a folder that isn't in `folder`, a real path.
    pub fn out_of(folder: &Path, path: PathBuf, until: Until) -> Result<Option<Link>, TooLong> {
        let to = path.canonicalize().ok();
        let Some(to) = to.filter(|to| !to.starts_with(folder) && to.is_dir()) else {
            return Ok(None);
        };
        let mut git = Vec::new();
        for above in to.ancestors() {
            let its = above.join(".git");
            if is_there(&its) {
                git.extend(of_a_git(&its, until)?);
            }
            if looks_like_git(above) {
                git.extend(of_a_git(above, until)?);
            }
        }
        let git = (!git.is_empty()).then_some(git);
        Ok(Some(Link { path, to, git }))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The same one, whatever is there by now, or another to the same place.
    pub fn is_about(&self, other: &Link) -> bool {
        self.path == other.path || self.to == other.to
    }

    pub fn leads_where(&self, before: &Link) -> bool {
        self.path == before.path && self.to == before.to
    }
}

/// What has git start programs by the `.git` at `path`: its own settings and hooks, those of each repo in
/// it, and where it's a file or a link, where that leads, and all of this there.
pub(super) fn of_a_git(path: &Path, until: Until) -> Result<Vec<Mark>, TooLong> {
    let mut all = Vec::new();
    let mut gits = vec![path.to_owned()];
    if !is_a_folder(path) {
        mark(path, Path::new(""), &mut all);
        gits = leads_to(path).into_iter().collect();
        // The words themselves, or the end of a link.
        all.extend(gits.iter().map(|to| Mark::of(to)));
    }
    let mut seen = BTreeSet::new();
    while let Some(git) = gits.pop() {
        let there = fs::metadata(&git).ok().and_then(|there| number(&there));
        if !there.is_none_or(|there| seen.insert(there)) {
            continue;
        }
        of_one(&git, path, until, &mut all)?;
        // A linked worktree takes its settings from there.
        let common = text_of(&git.join("commondir"));
        gits.extend(common.map(|to| git.join(to.trim_end())));
        for within in WITHIN {
            gits.extend(repos_in(&git.join(within), until, &mut all)?);
        }
    }
    all.sort();
    Ok(all)
}

/// Where the file or link `path` leads git.
fn leads_to(path: &Path) -> Option<PathBuf> {
    if fs::metadata(path).is_ok_and(|there| there.is_dir()) {
        return path.canonicalize().ok();
    }
    let text = text_of(path)?;
    let to = text.strip_prefix("gitdir:")?.trim();
    Some(path.parent()?.join(to))
}

fn text_of(file: &Path) -> Option<String> {
    let mut text = Vec::new();
    let file = open_plain(file)?;
    file.take(MOST_READ).read_to_end(&mut text).ok()?;
    Some(String::from_utf8_lossy(&text).into_owned())
}

fn of_one(git: &Path, top: &Path, until: Until, all: &mut Vec<Mark>) -> Result<(), TooLong> {
    let inside = git.strip_prefix(top).unwrap_or(git);
    // That it's there says something, even if there's nothing in it yet.
    all.push(Mark::of(inside));
    for name in GIT_STEERS {
        let (at, name_in) = (git.join(name), inside.join(name));
        let says = SETTINGS.contains(&name).then(|| what_settings_say(&at));
        match says.flatten() {
            Some(says) => all.push(Mark {
                says: Some(says),
                ..Mark::of(&name_in)
            }),
            None => mark(&at, &name_in, all),
        }
    }
    for folder in FOLDERS {
        let files = fs::read_dir(git.join(folder)).into_iter().flatten();
        for file in files.flatten() {
            until.goes_on()?;
            let name = inside.join(folder).join(file.file_name());
            mark(&file.path(), &name, all);
        }
    }
    Ok(())
}

/// A mark of all that the settings at `file` say, without what each new branch writes there. Nothing for a
/// file that isn't a usual one.
fn what_settings_say(file: &Path) -> Option<String> {
    let mut text = Vec::new();
    let open = open_plain(file)?.take(MOST_SETTINGS + 1);
    { open }.read_to_end(&mut text).ok()?;
    let fits = u64::try_from(text.len()).is_ok_and(|long| long <= MOST_SETTINGS);
    let text = String::from_utf8(text).ok().filter(|_| fits)?;
    let mut mark = Context::new(&SHA256);
    mark.update(without_branches(&text).as_bytes());
    Some(in_letters(mark.finish().as_ref()))
}

/// `text` without the parts that only say which branch goes with which: they start nothing. One with any other
/// line in it stays as a whole, and so does all of it if a line could go on in the next.
fn without_branches(text: &str) -> String {
    if text.contains(['\\', '\r']) {
        return text.to_owned();
    }
    let mut parts = vec![Vec::new()];
    for line in text.lines() {
        if line.trim_start().starts_with('[') {
            parts.push(Vec::new());
        }
        if let Some(part) = parts.last_mut() {
            part.push(line);
        }
    }
    let stays = parts.into_iter().filter(|part| !is_a_branch(part));
    stays.flatten().flat_map(|line| [line, "\n"]).collect()
}

fn is_a_branch(part: &[&str]) -> bool {
    let plain = |text: &str| {
        let is_plain = |c: char| c.is_ascii_alphanumeric() || "-_./".contains(c);
        !text.is_empty() && text.chars().all(is_plain)
    };
    let Some((head, lines)) = part.split_first() else {
        return false;
    };
    let name = head.strip_prefix("[branch \"");
    let name = name.and_then(|rest| rest.strip_suffix("\"]"));
    name.is_some_and(plain)
        && lines
            .iter()
            .all(|line| match line.trim().split_once(" = ") {
                // A name, and no way to another place. A dot alone is this repo.
                Some(("remote", value)) => {
                    value == "." || plain(value) && !value.contains(['/', '.'])
                }
                Some(("merge", value)) => value.starts_with("refs/heads/") && plain(value),
                Some(("rebase", value)) => ["true", "false"].contains(&value),
                _ => false,
            })
}

/// A link, and what it leads to.
fn mark(at: &Path, name: &Path, all: &mut Vec<Mark>) {
    for there in [fs::symlink_metadata(at), fs::metadata(at)] {
        all.extend(there.ok().map(|there| Mark {
            changed: changed_at(&there),
            ..Mark::of(name)
        }));
    }
}

/// The repos in `folder`, however deep: one may be called `libs/one`. Git follows links there, so those are
/// marked themselves.
fn repos_in(folder: &Path, until: Until, all: &mut Vec<Mark>) -> Result<Vec<PathBuf>, TooLong> {
    let mut repos = Vec::new();
    let mut to_read = vec![folder.to_owned()];
    while let Some(inside) = to_read.pop() {
        until.goes_on()?;
        let entries = match fs::read_dir(&inside) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            // Git could go in there all the same.
            Err(_) => {
                mark(&inside, &inside, all);
                continue;
            }
        };
        for entry in entries.flatten() {
            until.goes_on()?;
            let path = entry.path();
            let kind = entry.file_type().ok();
            if kind.is_some_and(|kind| kind.is_symlink()) {
                mark(&path, &path, all);
            }
            if looks_like_git(&path) {
                repos.push(path);
            } else if kind.is_some_and(|kind| kind.is_dir()) {
                to_read.push(path);
            }
        }
    }
    Ok(repos)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Each of these walks is one of its own, so each has to end.
    #[test]
    fn every_walk_ends_in_time() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        fs::create_dir_all(top.join(".github/deep")).unwrap();
        fs::create_dir_all(top.join("out/.git/modules/x")).unwrap();
        fs::create_dir(top.join("shop")).unwrap();
        // One that git takes for its own folder.
        fs::create_dir_all(top.join("bare/refs")).unwrap();
        fs::create_dir_all(top.join("bare/objects")).unwrap();
        fs::create_dir_all(top.join("bare/modules/x")).unwrap();
        fs::write(top.join("bare/HEAD"), "ref: refs/heads/main").unwrap();
        std::os::unix::fs::symlink("../out", top.join("shop/link")).unwrap();
        std::os::unix::fs::symlink("../bare", top.join("shop/bare")).unwrap();
        let late = Until(Some(Instant::now()));
        for (until, ends) in [(Until(None), false), (late, true)] {
            let name = Name::at(top.join(".github"), false, until);
            let link = Link::out_of(&top.join("shop"), top.join("shop/link"), until);
            let bare = Link::out_of(&top.join("shop"), top.join("shop/bare"), until);
            let git = of_a_git(&top.join("out/.git"), until);
            let ended = [name.is_err(), link.is_err(), bare.is_err(), git.is_err()];
            assert_eq!(ended, [ends; 4]);
        }
        fs::create_dir(top.join("out/.git/hooks")).unwrap();
        fs::write(top.join("out/.git/hooks/one"), "").unwrap();
        let git = top.join("out/.git");
        assert!(of_one(&git, &git, late, &mut Vec::new()).is_err(), "hooks");
        let within = Name::at(top.join(".github"), true, late).unwrap().unwrap();
        assert_eq!(within.is.unwrap().inside, None, "it isn't read twice");
    }

    #[test]
    fn a_new_branch_is_nothing_in_gits_settings() {
        let core = "[core]\n\tbare = false\n";
        let same = |more: &str| without_branches(&format!("{core}{more}")) == core;
        assert!(same(
            "[branch \"a/b-1\"]\n\tremote = origin\n\tmerge = refs/heads/a/b-1\n"
        ));
        assert!(same(
            "[branch \"a\"]\n\tremote = .\n\tmerge = refs/heads/b\n\trebase = true\n"
        ));
        for more in [
            "\tfsmonitor = ./x\n",
            "[branch \"a\"]\n\tremote = ../evil\n",
            "[branch \"a\"]\n\tremote = ext::sh\n",
            "[branch \"a\"]\n\tremote = origin\n\tfsmonitor = ./x\n",
            "[branch \"a\"]\n\tremote = origin \\\n\tfsmonitor = ./x\n",
            "[branch \"a\"] remote = origin\n",
            "[branch \"a\"]\n[core]\n\tfsmonitor = ./x\n",
            "[branch \"a\"]\n\t[core] fsmonitor = ./x\n",
            "[remote \"a\"]\n\turl = b\n",
        ] {
            assert!(!same(more), "{more}");
        }
        // Without its head the line below would be one of `core`.
        let in_a_branch = format!("{core}[branch \"a\"]\n\tfsmonitor = ./x\n");
        let in_core = format!("{core}\tfsmonitor = ./x\n");
        assert_ne!(without_branches(&in_a_branch), without_branches(&in_core));
    }
}
