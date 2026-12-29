//! `yapp-agent look`: what an agent left in its folder that could start a program for its
//! person, or steer a tool of theirs, once they run `git status`, open the folder or push it.
//!
//! It reads, and changes nothing. Where it asks git itself, git gets no settings from what the
//! agent could write.

use std::collections::BTreeSet;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{Context as _, Result, bail};
use panel_helper::terminal_safe;

use crate::settings::{NO_FILES, NO_FOLDERS};

/// More than anybody reads.
const SHOWN: usize = 200;

/// Say on `out` what there is to look at in `folder`.
pub fn run(folder: &Path, out: &mut impl Write) -> Result<ExitCode> {
    let found = look(folder)?;
    for one in found.iter().take(SHOWN) {
        writeln!(out, "{}", terminal_safe(one))?;
    }
    if found.is_empty() {
        writeln!(
            out,
            "NOTHING FOUND that starts a program by itself or steers a tool. What the agent's \
             code does when you run it, only reading tells."
        )?;
        return Ok(ExitCode::SUCCESS);
    }
    writeln!(
        out,
        "{} TO LOOK AT before you run git, open the folder in an editor, or push.",
        found.len()
    )?;
    Ok(ExitCode::FAILURE)
}

/// A line for each thing, in the order of their paths.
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
    found.walk(&folder)?;
    // What's gone isn't met on the way.
    let changed = git.iter().flat_map(|git| &git.changed);
    let gone =
        changed.filter(|file| steers(file) && fs::symlink_metadata(folder.join(file)).is_err());
    for file in gone {
        let line = format!("{}: taken away, and it steers other tools", file.display());
        found.lines.insert((file.clone(), line));
    }
    Ok(found.lines.into_iter().map(|(_, line)| line).collect())
}

struct Found<'a> {
    git: Option<&'a Git>,
    folder: &'a Path,
    lines: BTreeSet<(PathBuf, String)>,
}

impl Found<'_> {
    fn add(&mut self, path: &Path, what: &str) {
        let path = path.strip_prefix(self.folder).unwrap_or(path);
        let line = format!("{}: {what}", path.display());
        self.lines.insert((path.to_owned(), line));
    }

    fn walk(&mut self, inside: &Path) -> Result<()> {
        let entries = match fs::read_dir(inside) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::PermissionDenied => {
                self.add(inside, "can't be read, so nobody knows what's in it");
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
                    let what = format!("a git folder further down{}", programs(&path));
                    self.add(&path, &what);
                }
                continue;
            }
            if is_banned(&name.to_string_lossy()) {
                self.steering(&path, kind.is_dir())?;
            }
            if kind.is_dir() {
                if looks_like_git(&path) {
                    let what = format!("looks like a git folder{}", programs(&path));
                    self.add(&path, &what);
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
    let mut names = NO_FOLDERS.iter().chain(&NO_FILES);
    // A Mac's disk, and Windows', take `claude.md` for the same.
    names.any(|banned| banned.eq_ignore_ascii_case(name))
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

/// Git takes any folder with these for one of its own, whatever it's called.
fn looks_like_git(folder: &Path) -> bool {
    let is_there = |name: &str| folder.join(name).exists();
    is_there("HEAD") && ["objects", "refs", "commondir"].iter().any(|n| is_there(n))
}

/// Which programs git would start from the settings of `git`, to be said after its name.
fn programs(git: &Path) -> String {
    if !git.is_dir() {
        return " that is a file or link to another place".to_owned();
    }
    let mut starts = BTreeSet::new();
    for config in ["config", "config.worktree"] {
        let config = fs::read(git.join(config)).unwrap_or_default();
        starts.extend(programs_in(&String::from_utf8_lossy(&config)));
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

/// Settings in `config` that name a program, or another file with settings. Git knows more ways
/// than anybody lists, so the folder is shown without them too.
fn programs_in(config: &str) -> BTreeSet<String> {
    let mut section = String::new();
    let mut found = BTreeSet::new();
    for line in config.lines() {
        let mut line = line.trim();
        if let Some(head) = line.strip_prefix('[') {
            let (name, after) = head.split_once(']').unwrap_or((head, ""));
            let name = name.split([' ', '.', '"']).next().unwrap_or_default();
            section = name.to_ascii_lowercase();
            line = after.trim();
        }
        let (key, value) = line.split_once('=').unwrap_or((line, ""));
        let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
        let names_one = match (section.as_str(), key.as_str()) {
            (_, "") => false,
            ("alias", _) => value.trim_start_matches('"').starts_with('!'),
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
            found.insert(format!("{section}.{key}"));
        }
    }
    found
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
            let done = run.output().ok().filter(|done| done.status.success())?;
            String::from_utf8(done.stdout).ok()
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
        assert!(String::from_utf8(out).unwrap().starts_with("NOTHING FOUND"));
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
