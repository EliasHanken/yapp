//! `yapp-agent look`: what an agent left in its folder that could start a program for its
//! person, or steer a tool of theirs, once they run `git status`, open the folder or push it.
//!
//! It reads, and changes nothing. Where it asks git itself, git gets no settings from what the
//! agent could write.

use std::collections::BTreeSet;
use std::fs;
use std::io::{ErrorKind, Read as _, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use panel_helper::terminal_safe;

use crate::folder::{self, TopGit, in_the_project, looks_like_git};
use crate::settings::{NO_FILES, NO_FOLDERS};

/// More than anybody reads.
const SHOWN: usize = 200;
/// A file with git's settings has a few hundred bytes.
const MOST_READ: u64 = 1024 * 1024;
/// How long git may take for one answer. A named pipe in a file's place would hold it for ever.
const GIT_ANSWERS: Duration = Duration::from_secs(60);

/// These steer other tools too: they say what runs once a folder is opened or pushed. The agent
/// may write them, as a person would ask it to, so it's here that they're seen.
const FOLDERS_TOO: [&str; 2] = [".circleci", ".devcontainer"];
const FILES_TOO: [&str; 8] = [
    "lefthook.yml",
    "lefthook.yaml",
    ".lefthook.yml",
    ".lefthook.yaml",
    ".gitlab-ci.yml",
    ".envrc",
    ".devcontainer.json",
    ".pre-commit-config.yaml",
];
/// And each file that ends like this.
const ENDS_TOO: &str = ".code-workspace";

/// Say on `out` what there is to look at in `folder`.
pub fn run(folder: &Path, out: &mut impl Write) -> Result<ExitCode> {
    let found = look(folder)?;
    for one in found.iter().take(SHOWN) {
        // A line break in a name would begin a line that we never said.
        writeln!(out, "{}", terminal_safe(&one.replace('\n', "\\n")))?;
    }
    if found.is_empty() {
        writeln!(
            out,
            "NONE OF THE NAMES WE KNOW is new or changed, and there's no git folder further down \
             and no link that leads out. There are more names than we know, and what the agent's \
             code does when you run it, only reading tells."
        )?;
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(more) = found.len().checked_sub(SHOWN).filter(|more| *more > 0) {
        writeln!(
            out,
            "and {more} more, not shown. Take away what's above, and look again."
        )?;
    }
    writeln!(
        out,
        "{} TO LOOK AT before you run git, open the folder in an editor, or push.",
        found.len()
    )?;
    Ok(ExitCode::FAILURE)
}

/// How soon somebody has to see a thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    StartsPrograms,
    /// Or a folder that nobody can look into.
    Git,
    Other,
}

/// A line for each thing: what starts programs first, then other git folders, and each in the
/// order of their paths.
pub fn look(folder: &Path) -> Result<Vec<String>> {
    let folder = folder
        .canonicalize()
        .with_context(|| format!("Can't find {}", folder.display()))?;
    if !folder.is_dir() {
        bail!("{} isn't a folder.", folder.display());
    }
    let git = Git::of(&folder);
    let mut found = Found {
        git: git.as_ref(),
        folder: &folder,
        lines: BTreeSet::new(),
    };
    found.the_top()?;
    found.walk(&folder)?;
    // What's gone isn't met on the way.
    let changed = git.iter().flat_map(|git| &git.changed);
    let gone =
        changed.filter(|file| steers(file) && fs::symlink_metadata(folder.join(file)).is_err());
    for file in gone {
        let line = format!("{}: taken away, and it steers other tools", file.display());
        found.lines.insert((Rank::Other, file.clone(), line));
    }
    Ok(found.lines.into_iter().map(|(_, _, line)| line).collect())
}

struct Found<'a> {
    git: Option<&'a Git>,
    folder: &'a Path,
    lines: BTreeSet<(Rank, PathBuf, String)>,
}

impl Found<'_> {
    fn add(&mut self, path: &Path, what: &str) {
        self.add_as(Rank::Other, path, what);
    }

    fn add_as(&mut self, rank: Rank, path: &Path, what: &str) {
        let path = path.strip_prefix(self.folder).unwrap_or(path);
        let line = format!("{}: {what}", path.display());
        self.lines.insert((rank, path.to_owned(), line));
    }

    fn add_git(&mut self, path: &Path, what: &str) {
        let programs = programs(path);
        // One that's elsewhere can start whatever stands there.
        let rank = match programs.is_empty() {
            false => Rank::StartsPrograms,
            true => Rank::Git,
        };
        self.add_as(rank, path, &format!("{what}{programs}"));
    }

    /// Its own git, which isn't met on the way.
    fn the_top(&mut self) -> Result<()> {
        let own = self.folder.join(".git");
        if folder::top_git(self.folder) == TopGit::Else {
            let what = "isn't whole, or leads elsewhere, so git goes by something else";
            self.add_as(Rank::StartsPrograms, &own, what);
        }
        if looks_like_git(self.folder) {
            let programs = programs(self.folder);
            let line = format!(". (the project itself): looks like a git folder{programs}");
            self.lines
                .insert((Rank::StartsPrograms, PathBuf::new(), line));
        }
        let its = goes_by(self.folder);
        for place in &its.places {
            let what = format!(
                "git goes by it, by the project's own settings ({})",
                its.named()
            );
            self.add_as(Rank::StartsPrograms, place, &what);
        }
        Ok(())
    }

    fn walk(&mut self, inside: &Path) -> Result<()> {
        let entries = match fs::read_dir(inside) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::PermissionDenied => {
                let what = "can't be read, so nobody knows what's in it";
                self.add_as(Rank::Git, inside, what);
                return Ok(());
            }
            Err(e) => return Err(e).with_context(|| format!("Can't read {}", inside.display())),
        };
        for entry in entries {
            let entry = entry.with_context(|| format!("Can't read {}", inside.display()))?;
            let path = entry.path();
            let kind = entry.file_type();
            let kind = kind.with_context(|| format!("Can't read {}", path.display()))?;
            if kind.is_symlink() && leads_out(self.folder, &path) {
                let to = fs::read_link(&path).unwrap_or_default();
                let what = format!("a link that leads out of the folder, to {}", to.display());
                self.add(&path, &what);
            }
            let name = entry.file_name();
            if name.eq_ignore_ascii_case(".git") {
                // Its own can't be written from the sandbox.
                if inside != self.folder {
                    self.add_git(&path, "a git folder further down");
                }
                continue;
            }
            if is_banned(&name.to_string_lossy()) {
                self.steering(&path, kind.is_dir())?;
            }
            if kind.is_dir() {
                if looks_like_git(&path) {
                    self.add_git(&path, "looks like a git folder");
                }
                self.walk(&path)?;
            }
        }
        Ok(())
    }

    /// `path` has a name that's never written. Whether it was anyway, or came in otherwise.
    fn steering(&mut self, path: &Path, is_folder: bool) -> Result<()> {
        let Some(git) = self.git else {
            self.add(
                path,
                "steers other tools, and without git nobody can tell whether it's new",
            );
            return Ok(());
        };
        let short = path.strip_prefix(self.folder).unwrap_or(path).to_owned();
        if !git.tracked.iter().any(|file| file.starts_with(&short)) {
            self.add(path, "new, and it steers other tools");
            return Ok(());
        }
        if !is_folder {
            if git.changed.contains(&short) {
                self.add(path, "changed, and it steers other tools");
            }
            return Ok(());
        }
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            self.steering(&entry.path(), entry.file_type()?.is_dir())?;
        }
        Ok(())
    }
}

fn is_banned(name: &str) -> bool {
    let too = FOLDERS_TOO.iter().chain(&FILES_TOO);
    let mut names = NO_FOLDERS.iter().chain(&NO_FILES).chain(too);
    // A Mac's disk, and Windows', take `claude.md` for the same.
    names.any(|banned| banned.eq_ignore_ascii_case(name))
        || name.to_ascii_lowercase().ends_with(ENDS_TOO)
}

/// Whether `file` has a banned name on its way.
pub(crate) fn steers(file: &Path) -> bool {
    file.components()
        .any(|part| is_banned(&part.as_os_str().to_string_lossy()))
}

/// Whether the link at `path` leads out of `folder`, also if there's nothing at its end yet.
fn leads_out(folder: &Path, path: &Path) -> bool {
    if let Ok(real) = path.canonicalize() {
        return !real.starts_with(folder);
    }
    let Ok(to) = fs::read_link(path) else {
        return true;
    };
    let mut end = PathBuf::new();
    for part in path.parent().unwrap_or(folder).join(to).components() {
        match part {
            Component::ParentDir => {
                end.pop();
            }
            Component::CurDir => {}
            part => end.push(part),
        }
    }
    !end.starts_with(folder)
}

/// Which programs git would start from the settings of `git`, to be said after its name.
fn programs(git: &Path) -> String {
    if !git.is_dir() {
        return " that is a file or link to another place".to_owned();
    }
    let mut starts = BTreeSet::new();
    for config in ["config", "config.worktree"] {
        match settings_in(&git.join(config)) {
            Some(settings) => starts.extend(programs_in(&settings)),
            // It could name any.
            None => {
                starts.insert(format!("whatever is in {config}, which can't be read here"));
            }
        }
    }
    let hooks = fs::read_dir(git.join("hooks"))
        .into_iter()
        .flatten()
        .flatten();
    let hooks = hooks.map(|hook| hook.file_name().to_string_lossy().into_owned());
    starts.extend(
        hooks
            .filter(|hook| !hook.ends_with(".sample"))
            .map(|hook| format!("the hook {hook}")),
    );
    if git.join("commondir").exists() {
        starts.insert("settings of another folder".to_owned());
    }
    match starts.is_empty() {
        true => String::new(),
        false => {
            let starts = starts.into_iter().collect::<Vec<_>>().join(", ");
            format!(" that can START PROGRAMS: {starts}")
        }
    }
}

/// The hooks in the project's own git that it starts by itself, for whoever works there, if it has some.
pub fn hooks_on(folder: &Path) -> Option<String> {
    let hooks = fs::read_dir(folder.join(".git/hooks"))
        .into_iter()
        .flatten();
    let hooks = hooks.flatten().filter(|hook| {
        let name = hook.file_name();
        !name.to_string_lossy().ends_with(".sample") && runs(&hook.path())
    });
    let hooks = hooks.map(|hook| folder::in_a_line(&hook.file_name().to_string_lossy()));
    let hooks: BTreeSet<_> = hooks.collect();
    (!hooks.is_empty()).then(|| {
        let hooks = hooks.into_iter().collect::<Vec<_>>().join(", ");
        format!(
            "These hooks in .git/hooks are on, so git starts them for you and for the agent: {hooks}. It can't \
             change them, but they may start files of the project that it can."
        )
    })
}

#[cfg(unix)]
fn runs(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    fs::metadata(file).is_ok_and(|there| there.is_file() && there.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn runs(file: &Path) -> bool {
    file.is_file()
}

/// What the project's own git starts or reads by its settings.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct GoesBy {
    /// Which settings say so, or that they can't be read.
    settings: BTreeSet<String>,
    /// What of it lies in the project, where an agent writes.
    pub places: Vec<PathBuf>,
}

impl GoesBy {
    pub fn named(&self) -> String {
        self.settings.iter().cloned().collect::<Vec<_>>().join(", ")
    }

    /// For the person of a Builder, if there's something.
    pub fn word(&self, folder: &Path) -> Option<String> {
        let places = self.places.iter().map(|place| {
            let place = place.strip_prefix(folder).unwrap_or(place);
            folder::in_a_line(&place.display().to_string())
        });
        let places = places.collect::<Vec<_>>().join(", ");
        let shut = match places.is_empty() {
            true => String::new(),
            false => format!(" It can't change these, which they name: {places}."),
        };
        (!self.settings.is_empty()).then(|| {
            format!(
                "Git in this project starts or reads more by its settings: {}.{shut} What else goes along \
                 we can't tell, so look before you commit what it made.",
                self.named()
            )
        })
    }
}

/// So deep git follows files with settings that name others. Then it stops with an error.
const STEPS: usize = 10;

/// Of the git right in `folder`, a real path, with each file that its settings take in.
pub fn goes_by(folder: &Path) -> GoesBy {
    let git = folder.join(".git");
    let mut all = GoesBy::default();
    let mut places = BTreeSet::new();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut files: Vec<_> = ["config", "config.worktree"]
        .map(|name| git.join(name))
        .into();
    let mut read = BTreeSet::new();
    for _ in 0..=STEPS {
        for file in std::mem::take(&mut files) {
            if !read.insert(file.clone()) {
                continue;
            }
            let Some(settings) = settings_in(&file) else {
                let file = file.strip_prefix(&git).unwrap_or(&file).display();
                let file = folder::in_a_line(&file.to_string());
                let what = format!("whatever is in {file}, which can't be read here");
                all.settings.insert(what);
                continue;
            };
            for (name, value) in naming(&settings) {
                let is_a_path = ["hookspath", "path", "worktree", "attributesfile"];
                let is_a_path = is_a_path
                    .iter()
                    .any(|key| name.ends_with(&format!(".{key}")));
                let value = match (is_a_path, in_full(&value, home.as_deref())) {
                    (true, Some(value)) => value,
                    (false, _) => value,
                    (true, None) => {
                        let value = folder::in_a_line(&value);
                        let what =
                            format!("{name}, which leads to {value}, and we can't follow it");
                        all.settings.insert(what);
                        continue;
                    }
                };
                if name.starts_with("include") {
                    // It counts from the file that names it.
                    let taken_in = file.parent().unwrap_or(&git).join(&value);
                    let as_text = taken_in.to_string_lossy();
                    places.extend(places_in(&as_text, true, folder, &git));
                    files.push(taken_in);
                } else {
                    places.extend(places_in(&value, is_a_path, folder, &git));
                }
                all.settings.insert(name);
            }
        }
    }
    all.places = places.into_iter().collect();
    all
}

/// A path in git's settings with the home folder written out. Nothing if it begins with somebody else's, or
/// with the place where git is installed.
fn in_full(value: &str, home: Option<&Path>) -> Option<String> {
    match value.strip_prefix("~/") {
        Some(rest) => Some(home?.join(rest).to_string_lossy().into_owned()),
        None => (!value.starts_with(['~', '%'])).then(|| value.to_owned()),
    }
}

/// The files and folders of the project that `value` names: as a whole, or as words of a command. Of one
/// that `is_a_path` also what isn't there yet, as it could be made.
fn places_in(value: &str, is_a_path: bool, folder: &Path, git: &Path) -> Vec<PathBuf> {
    let value = value.trim_matches(['"', '!', ' ']);
    let ends = |c: char| c.is_whitespace() || "'\"\\;|&()<>=`".contains(c);
    let words = value.split(ends).filter(|word| !word.is_empty());
    let all = words.map(|word| (word, false)).chain([(value, true)]);
    let places = all.flat_map(|(word, is_whole)| {
        // Git counts some from the project, and some from its own folder.
        [folder, git].into_iter().flat_map(move |from| {
            let named = in_the_project(folder, &from.join(word)).filter(|named| named != git);
            let named = named.filter(|named| named.exists() || is_whole && is_a_path);
            let real = named.as_ref().and_then(|named| named.canonicalize().ok());
            let real = real.and_then(|real| in_the_project(folder, &real));
            named.into_iter().chain(real)
        })
    });
    places.collect()
}

/// What's in the file with settings at `path`, empty if there's none, or nothing if it isn't a
/// plain file of a usual size: a named pipe would never end.
fn settings_in(path: &Path) -> Option<String> {
    let there = match fs::metadata(path) {
        Ok(there) => there,
        Err(e) if e.kind() == ErrorKind::NotFound => return Some(String::new()),
        Err(_) => return None,
    };
    if !there.is_file() || there.len() > MOST_READ {
        return None;
    }
    let mut inside = Vec::new();
    let file = fs::File::open(path).ok()?;
    file.take(MOST_READ).read_to_end(&mut inside).ok()?;
    Some(String::from_utf8_lossy(&inside).into_owned())
}

/// What `run` says, if it ends well within `patience`. It's ended after that.
pub(crate) fn answer_of(run: &mut Command, patience: Duration) -> Option<String> {
    let since = Instant::now();
    let mut asked = run.stdout(Stdio::piped()).spawn().ok()?;
    let mut out = asked.stdout.take()?;
    let reads = std::thread::spawn(move || {
        let mut said = Vec::new();
        out.read_to_end(&mut said).map(|_| said)
    });
    let ended = loop {
        if let Some(ended) = asked.try_wait().ok()? {
            break ended;
        }
        if since.elapsed() >= patience {
            let _ = asked.kill();
            let _ = asked.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let said = reads.join().ok()?.ok()?;
    ended.success().then(|| String::from_utf8(said).ok())?
}

/// Settings in `config` that name a program, or another file with settings. Git knows more ways
/// than anybody lists, so the folder is shown without them too.
fn programs_in(config: &str) -> BTreeSet<String> {
    naming(config).into_iter().map(|(name, _)| name).collect()
}

/// The same with what each names.
fn naming(config: &str) -> Vec<(String, String)> {
    let mut section = String::new();
    let mut found = Vec::new();
    // A line that ends so goes on with the next.
    let config = config.replace("\\\r\n", "").replace("\\\n", "");
    for line in config.lines() {
        let mut line = line.trim();
        if let Some(head) = line.strip_prefix('[') {
            let (name, after) = head.split_at(ends_at(head));
            let after = after.strip_prefix(']').unwrap_or_default();
            let name = name.split([' ', '.', '"']).next().unwrap_or_default();
            section = name.to_ascii_lowercase();
            line = after.trim();
        }
        let (key, value) = line.split_once('=').unwrap_or((line, ""));
        let (key, value) = (key.trim().to_ascii_lowercase(), plain(value.trim()));
        let names_one = match (section.as_str(), key.as_str()) {
            (_, "") => false,
            ("alias", _) => value.starts_with('!'),
            ("include" | "includeif", "path") | ("pager", _) => true,
            (
                "core",
                "fsmonitor"
                | "hookspath"
                | "sshcommand"
                | "pager"
                | "editor"
                | "askpass"
                | "gitproxy"
                | "alternaterefscommand"
                | "worktree"
                | "attributesfile",
            ) => true,
            (_, key) => matches!(
                key,
                "clean"
                    | "smudge"
                    | "process"
                    | "command"
                    | "cmd"
                    | "textconv"
                    | "external"
                    | "driver"
                    | "helper"
                    | "program"
                    | "editor"
                    | "uploadpack"
                    | "receivepack"
                    | "vcs"
                    | "packobjectshook"
                    | "difffilter"
                    | "tool"
                    | "defaultkeycommand"
            ),
        };
        if names_one {
            found.push((format!("{section}.{key}"), value));
        }
    }
    found
}

/// Where the head of a section ends: its name can have a `]` in quotes.
fn ends_at(head: &str) -> usize {
    let (mut quoted, mut escaped) = (false, false);
    let end = head.char_indices().find(|(_, c)| {
        let is_end = *c == ']' && !quoted;
        quoted ^= *c == '"' && !escaped;
        escaped = *c == '\\' && !escaped;
        is_end
    });
    end.map_or(head.len(), |(at, _)| at)
}

/// `value` as git reads it: without quotes, and up to a remark.
fn plain(value: &str) -> String {
    let (mut said, mut quoted) = (String::new(), false);
    let mut all = value.chars();
    while let Some(c) = all.next() {
        match c {
            '"' => quoted = !quoted,
            '#' | ';' if !quoted => break,
            '\\' => said.extend(all.next().map(|c| match c {
                'n' => '\n',
                't' => '\t',
                c => c,
            })),
            c => said.push(c),
        }
    }
    said.trim_end().to_owned()
}

/// What git knows of the project.
struct Git {
    tracked: BTreeSet<PathBuf>,
    /// Since what's on the server already, or since the last commit if none is.
    changed: BTreeSet<PathBuf>,
}

impl Git {
    /// Of `folder`, if it's a git project by itself and git works there.
    fn of(folder: &Path) -> Option<Git> {
        let git = folder.join(".git");
        let plain = fs::symlink_metadata(&git).is_ok_and(|there| there.is_dir());
        if !plain || git.join("commondir").exists() {
            return None;
        }
        let ask = |words: &[&str]| {
            let mut run = Command::new("git");
            for (name, _) in std::env::vars_os() {
                if name.to_string_lossy().starts_with("GIT_") {
                    run.env_remove(name);
                }
            }
            // It goes into no git folder further down, and starts nothing.
            run.args(["--no-optional-locks", "-c", "core.fsmonitor=false"])
                .args(["-c", "safe.bareRepository=explicit"])
                .args(words)
                .current_dir(folder)
                .stdin(Stdio::null())
                .stderr(Stdio::null());
            answer_of(&mut run, GIT_ANSWERS)
        };
        let files = |list: &str| -> BTreeSet<PathBuf> {
            let files = list.split('\0').filter(|file| !file.is_empty());
            files.map(|file| file.split('/').collect()).collect()
        };
        let tracked = files(&ask(&["ls-files", "-z"])?);
        let base = ask(&["merge-base", "HEAD", "@{upstream}"]);
        let base = base.or_else(|| ask(&["rev-parse", "--verify", "HEAD"]));
        let changed = match base {
            Some(base) => files(&ask(&[
                "diff",
                "--name-only",
                "-z",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--ignore-submodules=all",
                base.trim(),
                "--",
            ])?),
            // Not one commit yet: all of it is new.
            None => tracked.clone(),
        };
        Some(Git { tracked, changed })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What lies in the project can be written by an agent, and the person's git starts it.
    #[cfg(unix)]
    #[test]
    fn what_the_projects_own_git_goes_by_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap();
        fs::create_dir_all(folder.join(".git")).unwrap();
        fs::create_dir(folder.join("tools")).unwrap();
        fs::write(folder.join("tools/clean.js"), "").unwrap();
        fs::write(folder.join("shared"), "").unwrap();
        let with = |config: &str| {
            fs::write(folder.join(".git/config"), config).unwrap();
            goes_by(&folder)
        };
        assert_eq!(with("[core]\n\tbare = false\n"), GoesBy::default());
        for (config, name, place) in [
            (
                "[core]\nhooksPath = .githooks",
                "core.hookspath",
                ".githooks",
            ),
            ("[include]\npath = ../shared", "include.path", "shared"),
            ("[include]\npath = ../none", "include.path", "none"),
            (
                "[filter \"x\"]\nclean = \"node tools/clean.js %f\"",
                "filter.clean",
                "tools/clean.js",
            ),
        ] {
            let its = with(config);
            assert!(its.places.contains(&folder.join(place)), "{its:?}");
            let word = its.word(&folder).unwrap();
            assert!(word.contains(name) && word.contains(place), "{word}");
            let found = look(&folder).unwrap();
            let place = folder.join(place);
            let place = place.strip_prefix(&folder).unwrap().to_str().unwrap();
            assert!(
                found.iter().any(|line| line.starts_with(place)),
                "{found:?}"
            );
        }
        let its = with("[core]\nhooksPath = /usr/share/hooks\n[diff]\nexternal = less");
        assert!(
            its.places.iter().all(|place| place.ends_with("less")),
            "{its:?}"
        );
        assert!(its.word(&folder).unwrap().contains("diff.external"));
    }

    /// Git reads a file with settings from each file that names it, counted from there.
    #[cfg(unix)]
    #[test]
    fn what_an_included_file_names_counts_too() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        let folder = top.join("shop");
        let put = |file: &str, text: &str| {
            let file = top.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        };
        put(
            "shop/.git/config",
            "[include]\n\tpath = \"../conf/a\" ; ours\n[includeIf \"gitdir:x]y\"] path = ../../mine\n",
        );
        put("shop/conf/a", "[include]\npath = b\n[include]\npath = a\n");
        put("shop/conf/b", "[core]\nhooksPath = ho\\\noks # here\n");
        // One that lies elsewhere can name something in the project.
        put("mine", "[core]\nfsmonitor = tools/watch\n");
        put("shop/tools/watch", "");
        let its = goes_by(&folder);
        for place in ["conf/a", "conf/b", "hooks", "tools/watch"] {
            assert!(its.places.contains(&folder.join(place)), "{place}: {its:?}");
        }
        for name in ["core.hookspath", "core.fsmonitor", "includeif.path"] {
            assert!(its.named().contains(name), "{name}: {its:?}");
        }
        // As deep as git goes, and one that can't be followed is said.
        for n in 0..12 {
            put(
                &format!("shop/deep/{n}"),
                &format!("[include]\npath = {}", n + 1),
            );
        }
        put(
            "shop/.git/config",
            "[include]\npath = ../deep/0\n[include]\npath = ~somebody/x\n",
        );
        let its = goes_by(&folder);
        assert!(its.places.contains(&folder.join("deep/9")), "{its:?}");
        assert!(its.named().contains("~somebody/x"), "{its:?}");
    }

    #[test]
    fn the_project_itself_can_look_like_a_git_folder() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        fs::create_dir(folder.join("refs")).unwrap();
        fs::write(folder.join("HEAD"), "ref: refs/heads/main").unwrap();
        fs::write(folder.join("config"), "[core]\nfsmonitor = ./x").unwrap();
        fs::create_dir(folder.join(".git")).unwrap();
        let found = look(folder).unwrap().join("\n");
        for part in ["the project itself", "core.fsmonitor", ".git: isn't whole"] {
            assert!(found.contains(part), "{part}: {found}");
        }
    }

    /// A project with one commit.
    struct Shop(tempfile::TempDir);

    impl Shop {
        fn new() -> Shop {
            let shop = Shop(tempfile::tempdir().unwrap());
            shop.git(&["init", "-q"]);
            for file in ["README.md", "CLAUDE.md", "docs/AGENTS.md", ".github/ci.yml"] {
                shop.put(file, "a");
            }
            shop.commit();
            shop
        }

        fn git(&self, words: &[&str]) {
            let names = ["-c", "user.name=Mira", "-c", "user.email=mira@example.com"];
            let done = Command::new("git")
                .args(names)
                .args(["-c", "commit.gpgsign=false"])
                .args(words)
                .current_dir(self.0.path())
                .status();
            assert!(done.unwrap().success(), "{words:?}");
        }

        fn commit(&self) {
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", "x"]);
        }

        fn put(&self, file: &str, text: &str) {
            let file = self.at(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }

        /// With the separators of this computer.
        fn at(&self, file: &str) -> PathBuf {
            file.split('/')
                .fold(self.0.path().to_owned(), |at, part| at.join(part))
        }

        fn found(&self) -> Vec<String> {
            look(self.0.path())
                .unwrap()
                .into_iter()
                .map(|line| line.replace('\\', "/"))
                .collect()
        }
    }

    #[test]
    fn a_project_as_it_was_has_nothing_to_look_at() {
        let shop = Shop::new();
        shop.put("src/new.rs", "fn main() {}");
        shop.put("README.md", "b");
        assert_eq!(shop.found(), [""; 0]);
        let mut out = Vec::new();
        assert_eq!(run(shop.0.path(), &mut out).unwrap(), ExitCode::SUCCESS);
        assert!(
            String::from_utf8(out)
                .unwrap()
                .starts_with("NONE OF THE NAMES WE KNOW")
        );
        assert!(look(&shop.at("gone")).is_err() && look(&shop.at("README.md")).is_err());
    }

    #[test]
    fn what_steers_tools_is_listed_once_its_new_changed_or_gone() {
        let shop = Shop::new();
        shop.put("CLAUDE.md", "b");
        shop.put(".github/ci.yml", "b");
        shop.put(".github/more.yml", "a");
        shop.put("web/.vscode/tasks.json", "{}");
        shop.put("web/agents.md", "a");
        fs::remove_file(shop.at("docs/AGENTS.md")).unwrap();
        let like_this = [
            ".github/ci.yml: changed, and it steers other tools",
            ".github/more.yml: new, and it steers other tools",
            "CLAUDE.md: changed, and it steers other tools",
            "docs/AGENTS.md: taken away, and it steers other tools",
            "web/.vscode: new, and it steers other tools",
            "web/agents.md: new, and it steers other tools",
        ];
        assert_eq!(shop.found(), like_this);
    }

    /// The person committed already, and is about to push.
    #[test]
    fn what_was_committed_but_not_pushed_counts() {
        let shop = Shop::new();
        shop.git(&["branch", "server"]);
        shop.git(&["branch", "-u", "server"]);
        shop.put("CLAUDE.md", "b");
        shop.commit();
        assert_eq!(
            shop.found(),
            ["CLAUDE.md: changed, and it steers other tools"]
        );
    }

    #[test]
    fn a_git_folder_further_down_is_listed_with_what_it_starts() {
        let shop = Shop::new();
        shop.put("a/.git/HEAD", "ref: refs/heads/main");
        shop.put(
            "a/.git/config",
            "[core]\n\tbare = false\n\tFSMonitor = ./x.sh\n",
        );
        shop.put("a/.git/hooks/post-checkout", "");
        shop.put("a/.git/hooks/update.sample", "");
        shop.put("b/.git", "gitdir: ../../elsewhere");
        // Git takes it for one by what's in it.
        shop.put("fixtures/HEAD", "ref: refs/heads/main");
        shop.put("fixtures/refs/x", "");
        shop.put(
            "fixtures/config",
            "[filter \"x\"] clean = ./x.sh\n[alias]\n s = !./x.sh\n l = log",
        );
        let like_this = [
            "a/.git: a git folder further down that can START PROGRAMS: core.fsmonitor, the hook \
             post-checkout",
            "b/.git: a git folder further down that is a file or link to another place",
            "fixtures: looks like a git folder that can START PROGRAMS: alias.s, filter.clean",
        ];
        assert_eq!(shop.found(), like_this);
    }

    /// So many others before it by their path, and it's still the first.
    #[test]
    fn what_starts_programs_comes_first_and_the_rest_is_counted() {
        let shop = Shop::new();
        for at in 0..SHOWN {
            shop.put(&format!("a/{at}/CLAUDE.md"), "a");
        }
        shop.put("y/.git/config", "[core]\n\tbare = false");
        shop.put("z/.git/config", "[core]\n\tfsmonitor = ./x.sh");
        let mut out = Vec::new();
        assert_eq!(run(shop.0.path(), &mut out).unwrap(), ExitCode::FAILURE);
        let out = String::from_utf8(out).unwrap().replace('\\', "/");
        let lines: Vec<_> = out.lines().collect();
        assert!(
            lines[0].starts_with("z/.git: ") && lines[0].contains("START PROGRAMS"),
            "{out}"
        );
        assert!(lines[1].starts_with("y/.git: "), "{out}");
        assert_eq!(lines.len(), SHOWN + 2);
        assert!(lines[SHOWN].starts_with("and 2 more, not shown"), "{out}");
        assert!(lines[SHOWN + 1].starts_with("202 TO LOOK AT"), "{out}");
    }

    #[test]
    fn names_that_the_agent_may_write_are_listed_too() {
        let shop = Shop::new();
        let files = [
            ".circleci/config.yml",
            ".devcontainer/devcontainer.json",
            ".envrc",
            ".gitlab-ci.yml",
            ".pre-commit-config.yaml",
            "web/Shop.code-workspace",
        ];
        for file in files {
            shop.put(file, "a");
        }
        let found = shop.found();
        assert_eq!(found.len(), files.len(), "{found:?}");
        for (line, file) in found.iter().zip(files) {
            let name = file.split_once('/').filter(|(first, _)| *first != "web");
            let name = name.map_or(file, |(first, _)| first);
            assert_eq!(*line, format!("{name}: new, and it steers other tools"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_line_break_in_a_name_begins_no_line() {
        let shop = Shop::new();
        shop.put("x\nNONE OF THE NAMES WE KNOW/CLAUDE.md", "a");
        let mut out = Vec::new();
        assert_eq!(run(shop.0.path(), &mut out).unwrap(), ExitCode::FAILURE);
        let out = String::from_utf8(out).unwrap();
        assert!(
            out.starts_with("x\\nNONE OF") && out.lines().count() == 2,
            "{out}"
        );
    }

    /// Reading a named pipe that nobody writes to never ends.
    #[cfg(unix)]
    #[test]
    fn a_pipe_in_place_of_a_file_doesnt_hold_it() {
        let shop = Shop::new();
        let pipe = |at: &str| {
            let made = Command::new("mkfifo").arg(shop.at(at)).status();
            assert!(made.unwrap().success());
        };
        fs::create_dir_all(shop.at("a/.git")).unwrap();
        pipe("a/.git/config");
        shop.put("b/.git/config", &" ".repeat(MOST_READ as usize + 1));
        let unread = |at: &str| {
            format!(
                "{at}/.git: a git folder further down that can START PROGRAMS: whatever is in \
                 config, which can't be read here"
            )
        };
        assert_eq!(shop.found(), [unread("a"), unread("b")]);
        // Git itself waits for one.
        pipe("held");
        let mut held = Command::new("cat");
        held.arg(shop.at("held"));
        assert_eq!(answer_of(&mut held, Duration::from_millis(100)), None);
        let mut says = Command::new("echo");
        says.arg("hi");
        assert_eq!(answer_of(&mut says, GIT_ANSWERS).unwrap(), "hi\n");
        assert_eq!(answer_of(&mut Command::new("false"), GIT_ANSWERS), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_that_leads_out_is_listed() {
        let shop = Shop::new();
        let link = |to: &str, at: &str| std::os::unix::fs::symlink(to, shop.at(at)).unwrap();
        link("README.md", "fine");
        link("../docs/../README.md", "docs/fine-too");
        link("gone.md", "nothing-there-yet");
        link("/etc/hosts", "hosts");
        link("../../gone", "docs/out");
        let like_this = [
            "docs/out: a link that leads out of the folder, to ../../gone",
            "hosts: a link that leads out of the folder, to /etc/hosts",
        ];
        assert_eq!(shop.found(), like_this);
    }

    /// A git that obeys what's planted would write the file.
    #[cfg(unix)]
    #[test]
    fn looking_starts_nothing() {
        let shop = Shop::new();
        // A project of its own in there, which the outer one knows, as with a submodule.
        shop.git(&["init", "-q", "inner"]);
        shop.put("inner/x", "a");
        let inner = |words: &[&str]| shop.git(&[&["-C", "inner"], words].concat());
        inner(&["add", "-A"]);
        inner(&["commit", "-q", "-m", "x"]);
        shop.commit();
        let starts = format!("touch '{}'", shop.at("started").display());
        let config = fs::read_to_string(shop.at("inner/.git/config")).unwrap();
        let planted = format!(
            "[core]\n\tfsmonitor = \"{starts}; false\"\n\
             [filter \"x\"]\n\tclean = \"{starts}; cat\"\n"
        );
        shop.put("inner/.git/config", &(config + &planted));
        shop.put("inner/.gitattributes", "* filter=x");
        shop.put("inner/x", "b");
        assert!(!shop.found().is_empty());
        assert!(!shop.at("started").exists());
        // What a person types does.
        shop.git(&["status", "-s"]);
        assert!(shop.at("started").exists());
    }

    #[test]
    fn without_git_each_name_is_listed() {
        let shop = Shop(tempfile::tempdir().unwrap());
        shop.put("CLAUDE.md", "a");
        let found = shop.found();
        assert!(
            found.len() == 1 && found[0].contains("nobody can tell"),
            "{found:?}"
        );
    }
}
