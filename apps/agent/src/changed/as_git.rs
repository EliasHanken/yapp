//! Where git hides one of many made-up names, so do we: with rules in every place that git reads them
//! from, each written over by one nearer by. The other way round is allowed: it's what we do when a
//! Mac and a Linux computer differ.

use std::collections::HashSet;
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

use super::gits::Person;
use super::ignored::{Hidden, Rules};

const ROUNDS: usize = 400;
/// The weakest first. Beside the last four lie folders and files.
const PLACES: [&str; 6] = [
    "home/.config/git/ignore",
    "shop/.git/info/exclude",
    "shop/.gitignore",
    "shop/a/.gitignore",
    "shop/a/b/.gitignore",
    "shop/a/b/c/.gitignore",
];
const FOLDERS: [&str; 4] = ["", "a", "a/b", "a/b/c"];
const BITS: [&str; 25] = [
    "a", "b", "c", "A", ".", "*", "**", "?", "/", "/", "[ab]", "[!a]", "[a-c]", "\\*", "\\ ", " ",
    "-", "**/", "/**", "[A]", "[Bb]", "[A-C]", "\\-", "a/b", "b/c",
];
const NAMES: [&str; 11] = [
    "a", "b", "c", "A", "ab", "ba", ".a", "a b", "a-b", "*", "aB",
];

/// The same numbers each time.
struct Numbers(u64);

impl Numbers {
    fn upto(&mut self, most: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        usize::try_from(self.0 >> 33).unwrap() % most
    }

    fn of<'a>(&mut self, these: &[&'a str]) -> &'a str {
        these[self.upto(these.len())]
    }

    /// A file of rules that we're sure of, often an empty one.
    fn rules(&mut self) -> String {
        loop {
            let mut rules = self.of(&["", "", "\u{feff}"]).to_owned();
            for _ in 0..self.upto(4) {
                rules += self.of(&["", "", "!", "/", "!/"]);
                for _ in 0..=self.upto(4) {
                    rules += self.of(&BITS);
                }
                rules += self.of(&["\n", "\n", "/\n", "\r\n", " \n"]);
            }
            if Rules::read(rules.as_bytes()).is_some() {
                return rules;
            }
        }
    }

    fn path(&mut self) -> String {
        let parts: Vec<_> = (0..=self.upto(4)).map(|_| self.of(&NAMES)).collect();
        parts.join("/")
    }
}

fn git(all: &Path) -> Command {
    let mut git = Command::new("git");
    git.current_dir(all.join("shop"))
        .env("HOME", all.join("home"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GIT_CONFIG_GLOBAL")
        .env_remove("XDG_CONFIG_HOME");
    git
}

/// Which of `paths` git hides, where capitals are `as_small` letters or not.
fn hidden_by_git(all: &Path, paths: &[String], as_small: bool) -> Vec<String> {
    let as_small = format!("core.ignoreCase={as_small}");
    let mut asks = git(all)
        .args([
            "-c",
            &as_small,
            "check-ignore",
            "--no-index",
            "-z",
            "--stdin",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut to_it = asks.stdin.take().unwrap();
    to_it.write_all(paths.join("\0").as_bytes()).unwrap();
    drop(to_it);
    let said = String::from_utf8(asks.wait_with_output().unwrap().stdout).unwrap();
    let said = said.split('\0').filter(|path| !path.is_empty());
    said.map(str::to_owned).collect()
}

/// Whether git can be asked about `path`: it isn't one of the folders that are there, nor in one by
/// another spelling. A Mac opens that one's rules then.
fn is_clear(path: &str) -> bool {
    !FOLDERS[1..].iter().any(|folder| {
        let begins = path.get(..folder.len());
        let is_in = begins.is_some_and(|begins| begins.eq_ignore_ascii_case(folder));
        let is_it = is_in && path.len() == folder.len();
        let is_inside = is_in && path[folder.len()..].starts_with('/');
        is_it || is_inside && !path.starts_with(folder)
    })
}

#[test]
fn it_never_shows_what_git_hides() {
    let all = tempfile::tempdir().unwrap();
    let all = all.path().canonicalize().unwrap();
    std::fs::create_dir_all(all.join("home/.config/git")).unwrap();
    std::fs::create_dir_all(all.join("shop/a/b/c")).unwrap();
    let made = git(&all).args(["init", "-q"]).status();
    if !made.is_ok_and(|made| made.success()) {
        return;
    }
    let mut some = Numbers(7);
    let mut hidden = [0; FOLDERS.len()];
    for _ in 0..ROUNDS {
        let rules = PLACES.map(|_| some.rules());
        for (place, rules) in PLACES.iter().zip(&rules) {
            std::fs::write(all.join(place), rules).unwrap();
        }
        // The agent's folder is the repository, or one in it.
        let n = some.upto(FOLDERS.len());
        let folder = all.join("shop").join(FOLDERS[n]);
        let person = Person::at(&all.join("home"), |_| None);
        let mut ours = Hidden::under(person.above(&folder).unwrap());
        for (at, rules) in FOLDERS.iter().zip(&rules[2..]) {
            if let Ok(inside) = Path::new(at).strip_prefix(FOLDERS[n]) {
                let rules = Rules::read(rules.as_bytes()).unwrap();
                ours.add(inside.to_str().unwrap(), rules);
            }
        }
        let inside = |path: String| match FOLDERS[n] {
            "" => path,
            at => format!("{at}/{path}"),
        };
        let paths: HashSet<_> = (0..25).map(|_| inside(some.path())).collect();
        let paths: Vec<_> = paths.into_iter().filter(|path| is_clear(path)).collect();
        for as_small in [true, false] {
            for path in hidden_by_git(&all, &paths, as_small) {
                hidden[n] += 1;
                let from_there = Path::new(&path).strip_prefix(FOLDERS[n]).unwrap();
                let is_hidden = ours.hides_file(from_there.to_str().unwrap());
                assert!(is_hidden, "{path:?} from {:?}: {rules:?}", FOLDERS[n]);
            }
        }
    }
    assert!(hidden.iter().all(|hidden| *hidden > 500), "{hidden:?}");
}
