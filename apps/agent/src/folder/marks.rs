//! By what something in the folder is known again. A command can move a folder out to where nothing is shut,
//! change what lies in it and move it back: it's the same folder then, and only what's in there tells.

use std::collections::BTreeSet;
use std::fs;
use std::io::{ErrorKind, Read as _};
use std::path::{Path, PathBuf};

use ring::digest::{Context, SHA256};
use serde::{Deserialize, Serialize};

use super::{changed_at, is_a_folder, is_there, looks_like_git, number, open_plain};
use crate::settings::GIT_STEERS;

/// What it is, and when it last changed.
pub(super) type Mark = (PathBuf, Option<(i64, i64)>);

/// In these it's each file that counts.
const FOLDERS: [&str; 3] = ["hooks", "rebase-merge", "rebase-apply"];
/// Where git keeps repos within a repo.
const WITHIN: [&str; 2] = ["modules", "worktrees"];
/// A `.git` that's a file is one line.
const MOST_READ: u64 = 64 << 10;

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
    /// The one at `path`, if it's still there.
    pub fn at(path: PathBuf) -> Option<Name> {
        let there = fs::symlink_metadata(&path).ok()?;
        // Of a link, what it leads to is what's read.
        let end = fs::metadata(&path).ok();
        let is = Is {
            on: number(end.as_ref().unwrap_or(&there)),
            changed: changed_at(end.as_ref().unwrap_or(&there)),
            inside: there.is_dir().then(|| all_in(&path)),
        };
        Some(Name { path, is: Some(is) })
    }

    pub fn is_like(&self, before: &Name) -> bool {
        self.path == before.path && (before.is.is_none() || self.is == before.is)
    }
}

/// All that lies in `folder`, each by its name, its number and its last change.
fn all_in(folder: &Path) -> String {
    let mut all = Vec::new();
    let mut to_read = vec![folder.to_owned()];
    while let Some(inside) = to_read.pop() {
        for entry in fs::read_dir(&inside).into_iter().flatten().flatten() {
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
    mark.finish()
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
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
    pub fn out_of(folder: &Path, path: PathBuf) -> Option<Link> {
        let to = path.canonicalize().ok()?;
        if to.starts_with(folder) || !to.is_dir() {
            return None;
        }
        let mut git = Vec::new();
        for above in to.ancestors() {
            let its = above.join(".git");
            if is_there(&its) {
                git.extend(of_a_git(&its));
            }
            if looks_like_git(above) {
                git.extend(of_a_git(above));
            }
        }
        let git = (!git.is_empty()).then_some(git);
        Some(Link { path, to, git })
    }

    pub fn leads_where(&self, before: &Link) -> bool {
        self.path == before.path && self.to == before.to
    }
}

/// What has git start programs by the `.git` at `path`: its own settings and hooks, those of each repo in
/// it, and where it's a file or a link, where that leads, and all of this there.
pub(super) fn of_a_git(path: &Path) -> Vec<Mark> {
    let mut all = Vec::new();
    let mut gits = vec![path.to_owned()];
    if !is_a_folder(path) {
        mark(path, Path::new(""), &mut all);
        gits = leads_to(path).into_iter().collect();
        // The words themselves, or the end of a link.
        all.extend(gits.iter().map(|to| (to.clone(), None)));
    }
    let mut seen = BTreeSet::new();
    while let Some(git) = gits.pop() {
        let there = fs::metadata(&git).ok().and_then(|there| number(&there));
        if !there.is_none_or(|there| seen.insert(there)) {
            continue;
        }
        of_one(&git, path, &mut all);
        // A linked worktree takes its settings from there.
        let common = text_of(&git.join("commondir"));
        gits.extend(common.map(|to| git.join(to.trim_end())));
        for within in WITHIN {
            gits.extend(repos_in(&git.join(within), &mut all));
        }
    }
    all.sort();
    all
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

fn of_one(git: &Path, top: &Path, all: &mut Vec<Mark>) {
    let inside = git.strip_prefix(top).unwrap_or(git);
    // That it's there says something, even if there's nothing in it yet.
    all.push((inside.to_owned(), None));
    for name in GIT_STEERS {
        mark(&git.join(name), &inside.join(name), all);
    }
    for folder in FOLDERS {
        let files = fs::read_dir(git.join(folder)).into_iter().flatten();
        for file in files.flatten() {
            let name = inside.join(folder).join(file.file_name());
            mark(&file.path(), &name, all);
        }
    }
}

/// A link, and what it leads to.
fn mark(at: &Path, name: &Path, all: &mut Vec<Mark>) {
    for there in [fs::symlink_metadata(at), fs::metadata(at)] {
        all.extend(
            there
                .ok()
                .map(|there| (name.to_owned(), changed_at(&there))),
        );
    }
}

/// The repos in `folder`, however deep: one may be called `libs/one`. Git follows links there, so those are
/// marked themselves.
fn repos_in(folder: &Path, all: &mut Vec<Mark>) -> Vec<PathBuf> {
    let mut repos = Vec::new();
    let mut to_read = vec![folder.to_owned()];
    while let Some(inside) = to_read.pop() {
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
    repos
}
