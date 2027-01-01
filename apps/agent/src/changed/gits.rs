//! Where git reads what it leaves alone, for a folder, from outside of it: the person's own files,
//! that of the repository, and those in the folders above. Read as they are, without git.
//!
//! **Never a guess** here either. Which of several settings counts can depend on what we don't see:
//! how git was built, or in which folder it's started. So every file that any of them names counts,
//! and none of those takes something back. If one can't be read or understood, there's no telling.

use std::ffi::OsString;
use std::io::Read as _;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use nix::fcntl::OFlag;

use super::ignored::{RULES_BYTES, Rules};

/// Settings that name others: so many files in all.
const SETTINGS: usize = 32;
/// Where git has the settings for a whole computer, beside those next to the programs in `PATH`.
const FOR_ALL: [&str; 6] = [
    "/etc/gitconfig",
    "/usr/local/etc/gitconfig",
    "/opt/homebrew/etc/gitconfig",
    "/Library/Developer/CommandLineTools/usr/share/git-core/gitconfig",
    "/Applications/Xcode.app/Contents/Developer/usr/share/git-core/gitconfig",
    "/Applications/Xcode.app/Contents/Developer/usr/etc/gitconfig",
];

/// Rules, and where the agent's folder is from the folder they're for.
pub type Above = Vec<(Rules, String)>;

/// What git goes by for all folders of a person.
#[derive(Debug, Clone, Default)]
pub struct Person {
    home: PathBuf,
    settings: Vec<PathBuf>,
    rules: Vec<PathBuf>,
    /// Something is set that we don't go by.
    is_unclear: bool,
}

impl Person {
    /// Who has this `home`, with what `set` says is set for programs.
    pub fn at(home: &Path, set: impl Fn(&str) -> Option<OsString>) -> Person {
        let place = |name: &str| set(name).filter(|at| !at.is_empty()).map(PathBuf::from);
        let xdg = place("XDG_CONFIG_HOME");
        let named = [place("GIT_CONFIG_GLOBAL"), place("GIT_CONFIG_SYSTEM")];
        let is_relative = |at: &PathBuf| !at.is_absolute();
        let is_unclear = xdg.iter().chain(named.iter().flatten()).any(is_relative)
            || ["GIT_CONFIG_COUNT", "GIT_CONFIG_PARAMETERS", "GIT_DIR"]
                .iter()
                .any(|name| set(name).is_some());
        let own = [Some(home.join(".config")), xdg];
        let own: Vec<_> = own.into_iter().flatten().map(|at| at.join("git")).collect();
        let programs = set("PATH").unwrap_or_default();
        let beside = std::env::split_paths(&programs).filter_map(|at| {
            let git = at.join("git").canonicalize().ok()?;
            Some(git.parent()?.parent()?.join("etc/gitconfig"))
        });
        let mut settings: Vec<_> = FOR_ALL.iter().map(PathBuf::from).chain(beside).collect();
        settings.extend(own.iter().map(|at| at.join("config")));
        settings.push(home.join(".gitconfig"));
        settings.extend(named.into_iter().flatten());
        Person {
            home: home.to_owned(),
            settings,
            rules: own.iter().map(|at| at.join("ignore")).collect(),
            is_unclear,
        }
    }

    /// What git goes by for `folder` from outside of it, the weakest first. Nothing if there's no
    /// telling.
    pub fn above(&self, folder: &Path) -> Option<Above> {
        if self.is_unclear {
            return None;
        }
        let mut above = folder.ancestors();
        let repository = above.find(|at| at.join(".git").symlink_metadata().is_ok());
        let git = match repository {
            Some(at) => Some(Git::of(&at.join(".git"))?),
            None => None,
        };
        let mut settings = self.settings.clone();
        settings.extend(git.iter().flat_map(|git| {
            let of_all = git.shared.join("config");
            [of_all, git.own.join("config.worktree")]
        }));
        // Rules for all repositories are read from the top of each.
        let from_there = match repository {
            Some(at) => folder.strip_prefix(at).ok()?.to_str()?,
            None => "",
        };
        let mut all = Vec::new();
        for file in self.rules.iter().chain(&self.named_in(settings)?) {
            if let Some(bytes) = bytes_of(file).ok()? {
                all.push((Rules::read(&bytes)?.only_hiding(), from_there.to_owned()));
            }
        }
        let (Some(repository), Some(git)) = (repository, git) else {
            return Some(all);
        };
        let mut add = |file: PathBuf, at: &Path| {
            let from_there = folder.strip_prefix(at).ok()?.to_str()?.to_owned();
            if let Some(bytes) = bytes_of(&file).ok()? {
                all.push((Rules::read(&bytes)?, from_there));
            }
            Some(())
        };
        add(git.shared.join("info/exclude"), repository)?;
        let between = folder.ancestors().skip(1);
        let between: Vec<_> = between
            .take_while(|at| at.starts_with(repository))
            .collect();
        for at in between.into_iter().rev() {
            let rules = at.join(".gitignore");
            // An old git follows a link there, and a new one doesn't.
            if rules.is_symlink() {
                return None;
            }
            add(rules, at)?;
        }
        Some(all)
    }

    /// All the files of rules that these settings name, and the settings that they name.
    fn named_in(&self, mut settings: Vec<PathBuf>) -> Option<Vec<PathBuf>> {
        let mut rules = Vec::new();
        let mut at = 0;
        while let Some(file) = settings.get(at).cloned() {
            at += 1;
            if settings[..at - 1].contains(&file) {
                continue;
            }
            let Some(bytes) = bytes_of(&file).ok()? else {
                continue;
            };
            for named in named_in(std::str::from_utf8(&bytes).ok()?)? {
                match named {
                    Named::Rules(path) => rules.push(self.place(&path, None)?),
                    Named::Settings(path) => settings.push(self.place(&path, file.parent())?),
                }
            }
            if settings.len() > SETTINGS + self.settings.len() {
                return None;
            }
        }
        Some(rules)
    }

    /// The file `path` as git's settings name it, `near` other settings.
    fn place(&self, path: &str, near: Option<&Path>) -> Option<PathBuf> {
        if let Some(rest) = path.strip_prefix("~/") {
            return Some(self.home.join(rest));
        }
        if path.starts_with(['~', '%', ':']) {
            return None;
        }
        let path = Path::new(path);
        match path.is_absolute() {
            true => Some(path.to_owned()),
            false => near.map(|near| near.join(path)),
        }
    }
}

/// Where a repository keeps its own files.
struct Git {
    own: PathBuf,
    /// For all its folders, if it has several.
    shared: PathBuf,
}

impl Git {
    fn of(git: &Path) -> Option<Git> {
        // One of several folders, or one inside another repository, only names the place.
        let own = match git.is_dir() {
            true => git.to_owned(),
            false => {
                let text = String::from_utf8(bytes_of(git).ok()??).ok()?;
                let named = text.strip_prefix("gitdir:")?.trim();
                git.parent()?.join(named)
            }
        };
        let shared = match bytes_of(&own.join("commondir")).ok()? {
            Some(named) => own.join(std::str::from_utf8(&named).ok()?.trim()),
            None => own.clone(),
        };
        // Else git looks for another one further up.
        let is_one = own.join("HEAD").symlink_metadata().is_ok() && shared.join("objects").is_dir();
        is_one.then_some(Git { own, shared })
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Named {
    Rules(String),
    Settings(String),
}

/// What git's settings `text` name. Nothing if we don't understand them. What's for some folders only
/// counts for all.
fn named_in(text: &str) -> Option<Vec<Named>> {
    let mut all = Vec::new();
    let mut section = String::new();
    let mut goes_on = false;
    for line in text.strip_prefix('\u{feff}').unwrap_or(text).lines() {
        let mut line = line.trim();
        let is_rest = std::mem::take(&mut goes_on);
        if !is_rest && line.starts_with(['#', ';']) {
            continue;
        }
        let at_its_end = line.len() - line.trim_end_matches('\\').len();
        if !at_its_end.is_multiple_of(2) {
            // After a remark it wouldn't.
            if line.contains(['#', ';']) {
                return None;
            }
            goes_on = true;
        }
        if is_rest {
            continue;
        }
        while let Some(head) = line.strip_prefix('[') {
            let end = match head.find(['"', ']'])? {
                at if head[at..].starts_with('"') => at + head[at..].find("\"]")? + 1,
                at => at,
            };
            let name = head[..end].split(['"', ' ', '\t', '.']).next()?;
            section = name.to_ascii_lowercase();
            line = head[end + 1..].trim_start();
        }
        let (name, value) = match line.split_once('=') {
            Some((name, value)) => (name.trim(), Some(value)),
            None => (line, None),
        };
        let named = match (section.as_str(), name.to_ascii_lowercase().as_str()) {
            ("core", "excludesfile") => Named::Rules,
            ("include" | "includeif", "path") => Named::Settings,
            _ => continue,
        };
        let value = value_of(value?)?;
        if !value.is_empty() {
            all.push(named(value));
        }
    }
    Some(all)
}

/// A path as it's written there, with or without signs around it.
fn value_of(text: &str) -> Option<String> {
    let text = text.trim();
    if text.contains('\\') {
        return None;
    }
    let (value, rest) = match text.strip_prefix('"') {
        Some(text) => text.split_once('"')?,
        None => {
            let end = text.find(['#', ';']).unwrap_or(text.len());
            (text[..end].trim_end(), "")
        }
    };
    let rest = rest.trim_start();
    let is_whole = !value.contains('"') && (rest.is_empty() || rest.starts_with(['#', ';']));
    is_whole.then(|| value.to_owned())
}

/// What's in `file`, if it's there.
fn bytes_of(file: &Path) -> Result<Option<Vec<u8>>, ()> {
    let opened = std::fs::OpenOptions::new()
        .read(true)
        // A pipe would hold us up.
        .custom_flags(OFlag::O_NONBLOCK.bits())
        .open(file);
    let opened = match opened {
        Ok(opened) => opened,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => return Ok(None),
        Err(_) => return Err(()),
    };
    let about = opened.metadata().map_err(drop)?;
    // `GIT_CONFIG_GLOBAL=/dev/null` is how one says that there are none.
    if file == Path::new("/dev/null") {
        return Ok(None);
    }
    if !about.is_file() || about.size() > RULES_BYTES {
        return Err(());
    }
    let mut bytes = Vec::new();
    let read = opened.take(RULES_BYTES).read_to_end(&mut bytes);
    read.map_err(drop)?;
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn rules(path: &str) -> Named {
        Named::Rules(path.into())
    }

    fn settings(path: &str) -> Named {
        Named::Settings(path.into())
    }

    #[test]
    fn it_finds_what_the_settings_name() {
        for (text, is) in [
            ("[user]\n excludesFile = /no\n", vec![]),
            (
                "[core]\n\tExcludesFile = ~/.ignore\n[x]\n",
                vec![rules("~/.ignore")],
            ),
            (
                "\u{feff}[CORE] excludesfile=\"/a b\" # mine\n",
                vec![rules("/a b")],
            ),
            (
                "[core]\nexcludesfile = /a ; mine\nexcludesfile =\n",
                vec![rules("/a")],
            ),
            ("[include]\npath = more\n", vec![settings("more")]),
            (
                "[includeIf \"gitdir:~/w]/\"]\npath = ~/w.inc\n",
                vec![settings("~/w.inc")],
            ),
            ("[difftool \"x\"]\npath = /bin/x\n", vec![]),
            // A setting over several lines, and what only looks like one.
            (
                "[core]\n[alias]\na = \"!x \\\n[core]\\\n\"\nexcludesfile = /no",
                vec![],
            ),
            ("[core]\n# a \\\nexcludesfile = /a", vec![rules("/a")]),
        ] {
            assert_eq!(named_in(text), Some(is), "{text:?}");
        }
        for text in [
            "[core]\nexcludesfile\n",
            "[core]\nexcludesfile = \"/a\n",
            "[core]\nexcludesfile = /a\\\\b\n",
            "[core]\nexcludesfile = \"/a\"b\n",
            "[core\nexcludesfile = /a\n",
            "[core]\na = b # c \\\nexcludesfile = /a\n",
        ] {
            assert_eq!(named_in(text), None, "{text:?}");
        }
    }

    /// A folder `shop` in a repository, and somebody's home beside it.
    struct Place(tempfile::TempDir);

    impl Place {
        fn new() -> Place {
            let place = Place(tempfile::tempdir().unwrap());
            place.write(".git/HEAD", "ref: refs/heads/main\n");
            fs::create_dir_all(place.at(".git/objects")).unwrap();
            fs::create_dir_all(place.at("shop")).unwrap();
            place
        }

        fn at(&self, path: &str) -> PathBuf {
            self.0.path().join(path)
        }

        fn write(&self, path: &str, text: &str) {
            fs::create_dir_all(self.at(path).parent().unwrap()).unwrap();
            fs::write(self.at(path), text).unwrap();
        }

        fn above(&self, set: &[(&str, &str)]) -> Option<Above> {
            let mut person = Person::at(&self.at("home"), |name| {
                let (_, to) = set.iter().find(|(set, _)| *set == name)?;
                Some(to.replace("HERE", self.0.path().to_str()?).into())
            });
            // Not what this computer has.
            person.settings.retain(|at| at.starts_with(self.0.path()));
            person.above(&self.at("shop"))
        }

        /// Whether the rule `line` counts.
        fn has(&self, line: &str, set: &[(&str, &str)]) -> bool {
            let rules = Rules::read(line.as_bytes()).unwrap();
            let above = self.above(set).expect("clear");
            above.iter().any(|(there, _)| *there == rules)
        }
    }

    #[test]
    fn all_that_git_may_go_by_counts() {
        let place = Place::new();
        for (file, text) in [
            ("home/.config/git/ignore", "one\n!never\n"),
            ("xdg/git/ignore", "two\n"),
            ("home/.gitconfig", "[include]\npath = more/a\n"),
            ("home/more/a", "[includeIf \"onbranch:x\"]\npath = b\n"),
            ("home/more/b", "[core]\nexcludesFile = ~/three\n"),
            ("home/three", "three\n"),
            ("usr/etc/gitconfig", "[core]\nexcludesFile = ~/four\n"),
            ("home/four", "four\n"),
            ("usr/bin/git", ""),
            (".git/info/exclude", "five\n"),
            (".gitignore", "six\n"),
        ] {
            place.write(file, text);
        }
        let set = [("XDG_CONFIG_HOME", "HERE/xdg"), ("PATH", "HERE/usr/bin")];
        // On a Mac the folder for such things is a link itself.
        let has_it = |line| place.has(line, &set);
        for line in ["one", "two", "three", "five", "six"] {
            assert!(has_it(line), "{line}");
        }
        let person = Person::at(&place.at("home"), |name| {
            (name == "PATH").then(|| place.at("usr/bin").into())
        });
        let beside = place.at("usr/etc/gitconfig");
        let is_it = |at: &PathBuf| at.canonicalize().ok() == beside.canonicalize().ok();
        assert!(person.settings.iter().any(is_it));
    }

    #[test]
    fn what_isnt_clear_isnt_guessed() {
        let place = Place::new();
        assert!(place.above(&[]).is_some());
        for set in [
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_DIR", "elsewhere"),
            ("XDG_CONFIG_HOME", "near"),
        ] {
            assert!(place.above(&[set]).is_none(), "{set:?}");
        }
        for text in [
            "[core]\nexcludesFile = near\n",
            "[core]\nexcludesFile = ~mira/x\n",
            "[core]\nexcludesFile = ~/folder\n",
            "[core]\nexcludesFile = ~/strange\n",
            "[include]\npath = %(prefix)/x\n",
        ] {
            fs::create_dir_all(place.at("home/folder")).unwrap();
            place.write("home/strange", "[[:alpha:]]\n");
            place.write("home/.gitconfig", text);
            assert!(place.above(&[]).is_none(), "{text}");
        }
        // One that names itself has an end.
        place.write("home/.gitconfig", "[include]\npath = .gitconfig\n");
        assert!(place.above(&[]).is_some());
        let many: String = (0..=SETTINGS).map(|n| format!("path = {n}\n")).collect();
        place.write("home/.gitconfig", &format!("[include]\n{many}"));
        assert!(place.above(&[]).is_none());
        place.write("home/.gitconfig", "");
        std::os::unix::fs::symlink(place.at("home/four"), place.at(".gitignore")).unwrap();
        assert!(place.above(&[]).is_none());
        fs::remove_file(place.at(".gitignore")).unwrap();
        // No repository, though it looks like one.
        fs::remove_file(place.at(".git/HEAD")).unwrap();
        assert!(place.above(&[]).is_none());
    }

    #[test]
    fn one_of_several_folders_goes_by_what_they_share() {
        let place = Place::new();
        place.write("shop/.git", "gitdir: ../.git/worktrees/shop\n");
        place.write(".git/worktrees/shop/HEAD", "x\n");
        place.write(".git/worktrees/shop/commondir", "../..\n");
        let own = "[core]\nexcludesFile = ~/own\n";
        place.write(".git/worktrees/shop/config.worktree", own);
        place.write("home/own", "own\n");
        place.write(".git/info/exclude", "shared\n");
        assert!(place.has("own", &[]) && place.has("shared", &[]));
        place.write("shop/.git", "nothing\n");
        assert!(place.above(&[]).is_none());
    }
}
