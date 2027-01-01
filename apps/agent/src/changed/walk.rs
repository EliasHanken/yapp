//! Going through the agent's folder, one open folder at a time.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{CStr, CString};
use std::fs::File;
use std::hash::RandomState;
use std::io::Read as _;
use std::os::fd::AsFd;
use std::path::Path;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use nix::dir::Dir;
use nix::errno::Errno;
use nix::fcntl::{AtFlags, OFlag, openat};
use nix::sys::stat::{FileStat, Mode, SFlag, fstat, fstatat};

use super::gits::{Above, Person};
use super::ignored::{Hidden, RULES_BYTES, Rules};
use super::lines::Lines;
use super::{Changed, Found, Is, Look, Most};

/// How exactly a disk says when something changed, at worst.
const COARSE: i64 = 2;
/// All the files of rules in the folder together.
const ALL_RULES_BYTES: u64 = 4 * 1024 * 1024;

/// Which file it is and when it was last written. If that's the same, so is what's in it: nobody can
/// set the last of these times.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    number: u64,
    size: i64,
    written: (i64, i64),
    changed: (i64, i64),
}

impl Stamp {
    #[allow(clippy::unnecessary_cast)] // Not on every system.
    fn of(stat: &FileStat) -> Stamp {
        Stamp {
            number: stat.st_ino as u64,
            size: stat.st_size as i64,
            written: (stat.st_mtime as i64, stat.st_mtime_nsec as i64),
            changed: (stat.st_ctime as i64, stat.st_ctime_nsec as i64),
        }
    }
}

/// A file, and its lines if they could be read.
#[derive(Debug, Clone)]
struct Seen {
    stamp: Stamp,
    lines: Option<Lines>,
}

/// What's in the folder.
struct Folder {
    hidden: Hidden,
    /// Folders in it that couldn't be looked into, or where it isn't sure what git leaves alone.
    shut: HashSet<String>,
    files: BTreeMap<String, Seen>,
}

/// How the folder was when the job began.
pub struct Before {
    root: Dir,
    device: u64,
    /// The rules of git's from around the folder. They're read once, before the AI runs.
    above: Above,
    most: Most,
    numbers: RandomState,
    then: Folder,
    /// When we began to look, in seconds.
    since: i64,
    /// What came of the files that were looked at since.
    known: HashMap<String, (Stamp, Option<Changed>)>,
}

/// One time through.
struct Walk<'a> {
    before: &'a Shared<'a>,
    ends: Instant,
    names: usize,
    bytes: u64,
    rules_bytes: u64,
    found: Folder,
}

/// What every walk goes by.
struct Shared<'a> {
    device: u64,
    most: Most,
    numbers: &'a RandomState,
    /// Files that don't have to be read again.
    known: &'a dyn Fn(&str, Stamp) -> bool,
}

/// There's too much to look at, or it takes too long.
struct TooMuch;

impl Before {
    pub fn at(folder: &Path, person: &Person, most: Most) -> Option<Before> {
        let since = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
        let since = i64::try_from(since.as_secs()).ok()?;
        let flags = OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
        let mut root = Dir::open(folder, flags, Mode::empty()).ok()?;
        let device = device(&fstat(&root).ok()?);
        let (above, numbers) = (person.above(folder)?, RandomState::new());
        let shared = Shared {
            device,
            most,
            numbers: &numbers,
            known: &|_, _| false,
        };
        let then = Walk::through(&mut root, &shared, Hidden::under(above.clone())).ok()?;
        Some(Before {
            root,
            device,
            above,
            most,
            numbers,
            then,
            since,
            known: HashMap::new(),
        })
    }

    pub fn changed(&mut self) -> Found {
        let known = |path: &str, stamp: Stamp| {
            let before = self.then.files.get(path).map(|seen| seen.stamp);
            let since = self.known.get(path).map(|(stamp, _)| *stamp);
            before == Some(stamp) || since == Some(stamp)
        };
        let shared = Shared {
            device: self.device,
            most: self.most,
            numbers: &self.numbers,
            known: &known,
        };
        let hidden = Hidden::under(self.above.clone());
        let folder = Walk::through(&mut self.root, &shared, hidden).ok()?;

        let ends = Instant::now() + self.most.time;
        self.then.hidden.until(ends);
        folder.hidden.until(ends);
        let mut changed = Vec::new();
        for (path, now) in &folder.files {
            // By the rules from before too, and what's in a folder that was shut then isn't new.
            if self.then.hidden.hides_file(path) || is_in(&self.then.shut, path) {
                continue;
            }
            let was = self.then.files.get(path);
            if was.is_some_and(|was| was.stamp == now.stamp) {
                self.known.remove(path);
                continue;
            }
            let is_known = self.known.get(path);
            let is_known = is_known.filter(|(stamp, _)| *stamp == now.stamp);
            let found = match is_known {
                Some((_, found)) => found.clone(),
                None => self.compare(path, was, now),
            };
            changed.extend(found.clone());
            self.known.insert(path.clone(), (now.stamp, found));
        }
        for path in self.then.files.keys() {
            let is_gone = !folder.files.contains_key(path) && !is_in(&folder.shut, path);
            if is_gone && !folder.hidden.hides_file(path) {
                changed.push(Changed {
                    path: path.clone(),
                    is: Is::Deleted,
                    lines: None,
                });
            }
        }
        changed.sort_by(|a, b| a.path.cmp(&b.path));
        let is_sure = !self.then.hidden.ran_out() && !folder.hidden.ran_out();
        is_sure.then_some(Look {
            changed,
            // Of a folder that git leaves alone as a whole nothing is told, not even that nothing
            // changed.
            others: folder.hidden.is_all()
                || !(self.then.shut.is_empty() && folder.shut.is_empty()),
        })
    }

    fn compare(&self, path: &str, was: Option<&Seen>, now: &Seen) -> Option<Changed> {
        let changed = |is, lines| {
            let path = path.to_owned();
            Some(Changed { path, is, lines })
        };
        let Some(was) = was else {
            let nothing = Lines::of(b"", &self.numbers)?;
            let lines = now.lines.as_ref().map(|lines| lines.since(&nothing));
            return changed(Is::New, lines);
        };
        // The AI may have been quicker than our first look, so what we read then isn't how it was.
        if was.stamp.changed.0 >= self.since - COARSE {
            return changed(Is::Changed, None);
        }
        match (&was.lines, &now.lines) {
            (Some(was), Some(now)) if was == now => None,
            (Some(was), Some(now)) => changed(Is::Changed, Some(now.since(was))),
            _ => changed(Is::Changed, None),
        }
    }
}

impl<'a> Walk<'a> {
    fn through(root: &mut Dir, before: &'a Shared<'a>, hidden: Hidden) -> Result<Folder, TooMuch> {
        let ends = Instant::now() + before.most.time;
        hidden.until(ends);
        let mut walk = Walk {
            before,
            ends,
            names: 0,
            bytes: 0,
            rules_bytes: 0,
            found: Folder {
                hidden,
                shut: HashSet::new(),
                files: BTreeMap::new(),
            },
        };
        walk.folder(root, "", 0)?;
        // Nothing can be said if the folder itself is shut.
        match walk.found.shut.contains("") || walk.found.hidden.ran_out() {
            true => Err(TooMuch),
            false => Ok(walk.found),
        }
    }

    fn folder(&mut self, dir: &mut Dir, at: &str, deep: usize) -> Result<(), TooMuch> {
        if deep > self.before.most.deep {
            return Err(TooMuch);
        }
        match rules_in(dir, c".gitignore") {
            Ok(Some((rules, bytes))) => {
                self.rules_bytes += bytes;
                let fits = self.found.hidden.add(at, rules);
                if !fits || self.rules_bytes > ALL_RULES_BYTES {
                    return Err(TooMuch);
                }
            }
            Ok(None) => {}
            // We can't tell what it would hide.
            Err(()) => {
                self.found.shut.insert(at.to_owned());
                return Ok(());
            }
        }
        let mut names: Vec<CString> = Vec::new();
        for entry in dir.iter() {
            let Ok(entry) = entry else {
                self.found.shut.insert(at.to_owned());
                return Ok(());
            };
            let name = entry.file_name();
            if name != c"." && name != c".." {
                self.counts()?;
                names.push(name.to_owned());
            }
        }
        // Another repository has rules of its own.
        let is_git = |name: &CString| name.as_bytes().eq_ignore_ascii_case(b".git");
        if !at.is_empty() && names.iter().any(is_git) {
            self.found.shut.insert(at.to_owned());
            return Ok(());
        }
        for name in names {
            self.one(dir, at, &name, deep)?;
        }
        Ok(())
    }

    fn counts(&mut self) -> Result<(), TooMuch> {
        self.names += 1;
        let is_over = self.names > self.before.most.names || Instant::now() > self.ends;
        if is_over { Err(TooMuch) } else { Ok(()) }
    }

    fn one(&mut self, dir: &Dir, at: &str, name: &CStr, deep: usize) -> Result<(), TooMuch> {
        if Instant::now() > self.ends {
            return Err(TooMuch);
        }
        // One that's no text gets signs that are never shown.
        let shown = name.to_string_lossy();
        let path = match at {
            "" => shown.into_owned(),
            at => format!("{at}/{shown}"),
        };
        // It may be gone by now.
        let Ok(stat) = fstatat(dir, name, AtFlags::AT_SYMLINK_NOFOLLOW) else {
            return Ok(());
        };
        let kind = kind(&stat);
        if kind == SFlag::S_IFDIR {
            if device(&stat) != self.before.device || self.found.hidden.hides(&path, true) {
                return Ok(());
            }
            let flags =
                OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC;
            return match Dir::openat(dir, name, flags, Mode::empty()) {
                Ok(mut inside) => self.folder(&mut inside, &path, deep + 1),
                Err(Errno::ENOENT) => Ok(()),
                Err(_) => {
                    self.found.shut.insert(path);
                    Ok(())
                }
            };
        }
        if kind == SFlag::S_IFREG && !self.found.hidden.hides(&path, false) {
            let seen = self.file(dir, &path, name, Stamp::of(&stat));
            self.found.files.insert(path, seen);
        }
        Ok(())
    }

    fn file(&mut self, dir: &Dir, path: &str, name: &CStr, stamp: Stamp) -> Seen {
        let unread = Seen { stamp, lines: None };
        let size = u64::try_from(stamp.size).unwrap_or(u64::MAX);
        let most = self.before.most;
        if (self.before.known)(path, stamp)
            || size > most.bytes
            || self.bytes.saturating_add(size) > most.all_bytes
        {
            return unread;
        }
        self.bytes += size;
        let Some((bytes, stamp)) = read(dir, name, most.bytes) else {
            return unread;
        };
        let lines = Lines::of(&bytes, self.before.numbers);
        Seen { stamp, lines }
    }
}

/// What's in the file `name` of `dir`, if it's one, not longer than `most`, and stays as it is while
/// it's read.
fn read(dir: &Dir, name: &CStr, most: u64) -> Option<(Vec<u8>, Stamp)> {
    // A pipe that took its place would hold us up.
    let flags = OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC;
    let file = File::from(openat(dir, name, flags, Mode::empty()).ok()?);
    let before = fstat(file.as_fd()).ok()?;
    if kind(&before) != SFlag::S_IFREG {
        return None;
    }
    let mut bytes = Vec::new();
    (&file).take(most + 1).read_to_end(&mut bytes).ok()?;
    let (before, after) = (Stamp::of(&before), Stamp::of(&fstat(file.as_fd()).ok()?));
    let is_whole = u64::try_from(bytes.len()).is_ok_and(|read| read <= most);
    (before == after && is_whole).then_some((bytes, after))
}

/// The rules in the file `name` of `dir`, and how long it is. Nothing if there's none, and an error if
/// there's something that can't be read: a link, too, which only an old git follows.
fn rules_in(dir: &Dir, name: &CStr) -> Result<Option<(Rules, u64)>, ()> {
    match fstatat(dir, name, AtFlags::AT_SYMLINK_NOFOLLOW) {
        Err(Errno::ENOENT) => return Ok(None),
        Err(_) => return Err(()),
        Ok(_) => {}
    }
    let (bytes, _) = read(dir, name, RULES_BYTES).ok_or(())?;
    let rules = Rules::read(&bytes).ok_or(())?;
    Ok(Some((rules, bytes.len() as u64)))
}

fn is_in(folders: &HashSet<String>, path: &str) -> bool {
    let mut above = path.match_indices('/').map(|(end, _)| &path[..end]);
    !folders.is_empty() && above.any(|folder| folders.contains(folder))
}

fn kind(stat: &FileStat) -> SFlag {
    SFlag::from_bits_truncate(stat.st_mode) & SFlag::S_IFMT
}

#[allow(clippy::unnecessary_cast, clippy::cast_sign_loss)] // Not on every system.
fn device(stat: &FileStat) -> u64 {
    stat.st_dev as u64
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::Duration;

    use super::*;

    /// A small web shop in a folder that's gone after.
    struct Shop {
        all: tempfile::TempDir,
    }

    impl Shop {
        fn new() -> Shop {
            let shop = Shop {
                all: tempfile::tempdir().unwrap(),
            };
            shop.write("src/settings.js", "one\ntwo\nthree\n");
            shop.write("src/theme.css", "a\nb\n");
            shop.write("README.md", "The shop\n");
            shop.write(".gitignore", "node_modules\n*.log\n");
            shop
        }

        fn path(&self) -> PathBuf {
            self.all.path().join("shop")
        }

        fn write(&self, file: &str, text: &str) {
            let file = self.path().join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }

        fn at(&self, most: Most) -> Option<Before> {
            let person = Person::at(&self.all.path().join("home"), |_| None);
            Before::at(&self.path(), &person, most)
        }

        /// As if nothing in it was written just now.
        fn a_while_ago(&self) -> Before {
            let mut before = self.at(Most::default()).unwrap();
            before.since += 1000;
            before
        }
    }

    /// In short: "+" for a new file, "-" for one that's gone, and the lines.
    fn told(found: Found) -> Vec<String> {
        let one = |file: Changed| {
            let is = match file.is {
                Is::New => "+",
                Is::Changed => "",
                Is::Deleted => "-",
            };
            let lines = file.lines.map(|l| format!(" {}/{}", l.new, l.gone));
            format!("{is}{}{}", file.path, lines.unwrap_or_default())
        };
        found.unwrap().changed.into_iter().map(one).collect()
    }

    #[test]
    fn it_tells_what_changed_and_nothing_else() {
        let shop = Shop::new();
        let mut before = shop.a_while_ago();
        assert!(told(before.changed()).is_empty());
        shop.write("src/settings.js", "one\n2\nthree\nfour\n");
        shop.write("src/dark.css", "a\nb\nc\n");
        shop.write("logo.png", "a\0b");
        fs::remove_file(shop.path().join("README.md")).unwrap();
        // Written again, and the same.
        shop.write("src/theme.css", "a\nb\n");
        let is = [
            "-README.md",
            "+logo.png",
            "+src/dark.css 3/0",
            "src/settings.js 2/1",
        ];
        assert_eq!(told(before.changed()), is);
        // What's known already isn't read again, and is still told.
        assert_eq!(told(before.changed()), is);
        shop.write("src/settings.js", "one\ntwo\nthree\n");
        assert_eq!(told(before.changed()), is[..3]);
    }

    #[test]
    fn one_that_changed_before_we_could_look_has_no_numbers() {
        let shop = Shop::new();
        let mut before = shop.at(Most::default()).unwrap();
        shop.write("src/settings.js", "one\n");
        assert_eq!(told(before.changed()), ["src/settings.js"]);
    }

    #[test]
    fn what_git_leaves_alone_and_secrets_arent_there() {
        let shop = Shop::new();
        shop.write(".env", "A=1\n");
        shop.write("a.log", "1\n");
        let mut before = shop.a_while_ago();
        shop.write(".env", "A=2\n");
        shop.write("a.log", "2\n");
        shop.write("certs/server.pem", "x\n");
        shop.write("node_modules/x/y.js", "x\n");
        shop.write(".git/config", "x\n");
        assert!(told(before.changed()).is_empty());
        // The agent writes the rules anew: by those from before it's hidden still.
        shop.write(".gitignore", "!*.log\n");
        assert_eq!(told(before.changed()), [".gitignore 1/2"]);
        // And by the new ones too.
        shop.write(".gitignore", "src\n");
        fs::remove_file(shop.path().join("src/theme.css")).unwrap();
        shop.write("src/new.js", "x\n");
        assert_eq!(told(before.changed()), [".gitignore 1/2"]);
        // Rules that nobody can read hide all that's beside them.
        fs::write(shop.path().join("src/.gitignore"), vec![b'a'; 200_000]).unwrap();
        shop.write(".gitignore", "node_modules\n*.log\n");
        assert!(told(before.changed()).is_empty());
    }

    /// Where it isn't sure what's private, no name is told, and no number.
    #[test]
    fn a_folder_that_isnt_clear_is_only_said_to_be_there() {
        let shop = Shop::new();
        let before = |shop: &Shop| shop.a_while_ago().changed().unwrap().others;
        assert!(!before(&shop));
        shop.write("theirs/.git/HEAD", "x\n");
        shop.write("odd/.gitignore", "[[:alpha:]]\n");
        shop.write("cut/a.js", "x\n");
        let mut before = shop.a_while_ago();
        shop.write("theirs/new.js", "x\n");
        shop.write("odd/deep/new.js", "x\n");
        // One that turns up only now.
        shop.write("cut/.gitignore", "[a\n");
        shop.write("src/new.js", "x\n");
        let look = before.changed();
        assert!(look.as_ref().unwrap().others);
        assert_eq!(told(look), ["+src/new.js 1/0"]);
        fs::remove_file(shop.path().join("src/new.js")).unwrap();
        fs::remove_file(shop.path().join("src/theme.css")).unwrap();
        symlink("/nowhere", shop.path().join("src/.gitignore")).unwrap();
        assert!(told(before.changed()).is_empty());
        // The folder itself.
        shop.write(".gitignore", "[a\n");
        assert!(before.changed().is_none());
    }

    #[test]
    fn rules_are_counted_too() {
        let shop = Shop::new();
        let mut before = shop.a_while_ago();
        let long = "# no rule\n".repeat(12_000);
        for n in 0..=ALL_RULES_BYTES / long.len() as u64 {
            shop.write(&format!("many/{n}/.gitignore"), &long);
        }
        assert!(before.changed().is_none());
        fs::remove_dir_all(shop.path().join("many")).unwrap();
        assert!(before.changed().is_some());
        let many = "a\n".repeat(1500);
        for n in 0..7 {
            shop.write(&format!("many/{n}/.gitignore"), &many);
        }
        assert!(before.changed().is_none());
    }

    #[test]
    fn rules_from_around_the_folder_count() {
        let shop = Shop::new();
        let all = shop.all.path();
        fs::create_dir_all(all.join(".git/info")).unwrap();
        fs::create_dir_all(all.join(".git/objects")).unwrap();
        fs::write(all.join(".git/HEAD"), "x\n").unwrap();
        fs::create_dir_all(all.join("home/.config/git")).unwrap();
        fs::write(all.join(".gitignore"), "/shop/out\n").unwrap();
        fs::write(all.join(".git/info/exclude"), "*.mine\n").unwrap();
        fs::write(all.join("home/.config/git/ignore"), ".DS_Store\n").unwrap();
        let mut before = shop.a_while_ago();
        for file in ["out/a.js", "a.mine", ".DS_Store", "src/.DS_Store"] {
            shop.write(file, "x\n");
        }
        assert!(told(before.changed()).is_empty());
        fs::write(
            all.join("home/.gitconfig"),
            "[core]\n\texcludesFile = ~/theirs\n",
        )
        .unwrap();
        fs::write(all.join("home/theirs"), "*.tmp\n").unwrap();
        let mut before = shop.a_while_ago();
        shop.write("a.tmp", "x\n");
        assert!(told(before.changed()).is_empty());
    }

    /// Rules from around it may mean the folder itself, or one that it's in.
    #[test]
    fn a_folder_that_git_leaves_alone_shows_nothing() {
        let shop = Shop::new();
        let all = shop.all.path();
        fs::create_dir_all(all.join(".git/info")).unwrap();
        fs::create_dir_all(all.join(".git/objects")).unwrap();
        fs::create_dir_all(all.join("home/.config/git")).unwrap();
        fs::write(all.join(".git/HEAD"), "x\n").unwrap();
        let shows = |file: &str, rules: &str, at: &str| {
            fs::write(all.join(file), rules).unwrap();
            let person = Person::at(&all.join("home"), |_| None);
            let at = all.join(at);
            let mut before = Before::at(&at, &person, Most::default()).unwrap();
            fs::write(at.join("new.js"), "x\n").unwrap();
            let look = before.changed();
            // It doesn't say that nothing changed.
            assert_eq!(look.as_ref().unwrap().others, before.then.hidden.is_all());
            let told = told(look);
            fs::remove_file(at.join("new.js")).unwrap();
            fs::remove_file(all.join(file)).unwrap();
            !told.is_empty()
        };
        for file in [".gitignore", ".git/info/exclude", "home/.config/git/ignore"] {
            for rules in ["/shop\n", "shop/\n", "*\n", "/shop/*\n"] {
                assert!(!shows(file, rules, "shop"), "{file} {rules:?}");
            }
            for rules in ["/shop\n", "/shop/src\n", "src/\n", "shop/src/new.js\n"] {
                assert!(!shows(file, rules, "shop/src"), "{file} {rules:?}");
            }
            assert!(shows(file, "/src\nnew.js/\n", "shop"), "{file}");
        }
        assert!(shows(".gitignore", "/*\n!/shop\n", "shop"));
        assert!(!shows(".gitignore", "/shop\n!/shop/src\n", "shop/src"));
    }

    #[test]
    fn no_link_leads_it_out() {
        let shop = Shop::new();
        let outside = shop.all.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("letter.txt"), "1\n").unwrap();
        symlink(&outside, shop.path().join("a-folder")).unwrap();
        let mut before = shop.a_while_ago();
        fs::write(outside.join("letter.txt"), "2\n").unwrap();
        symlink(outside.join("letter.txt"), shop.path().join("a-file")).unwrap();
        // A folder that turned into a link.
        fs::rename(shop.path().join("src"), outside.join("src")).unwrap();
        symlink(outside.join("src"), shop.path().join("src")).unwrap();
        fs::write(outside.join("src/letter.txt"), "3\n").unwrap();
        let gone = ["-src/settings.js", "-src/theme.css"];
        assert_eq!(told(before.changed()), gone);
        // Nor does it wait at a pipe.
        let pipe = Command::new("/usr/bin/mkfifo")
            .arg(shop.path().join("pipe"))
            .status();
        assert!(pipe.unwrap().success());
        assert_eq!(told(before.changed()), gone);
    }

    #[test]
    fn a_folder_thats_too_much_is_not_compared() {
        let shop = Shop::new();
        for most in [
            Most {
                names: 4,
                ..Most::default()
            },
            Most {
                deep: 0,
                ..Most::default()
            },
            Most {
                time: Duration::ZERO,
                ..Most::default()
            },
        ] {
            assert!(shop.at(most).is_none(), "{most:?}");
        }
        let nobody = Person::default();
        assert!(Before::at(&shop.path().join("none"), &nobody, Most::default()).is_none());
        // One file that's too long is only named.
        let most = Most {
            bytes: 20,
            ..Most::default()
        };
        let mut before = shop.at(most).unwrap();
        before.since += 1000;
        shop.write("src/theme.css", &"a\n".repeat(50));
        assert_eq!(told(before.changed()), ["src/theme.css"]);
        // It grows while the job goes on.
        for n in 0..Most::default().names / 100 {
            shop.write(&format!("many/{n}"), "");
        }
        before.most.names = 100;
        assert!(before.changed().is_none());
    }

    #[test]
    fn one_whose_name_is_no_text_is_still_told() {
        let shop = Shop::new();
        let mut before = shop.a_while_ago();
        shop.write("a\u{202e}b.js", "x\n");
        assert_eq!(told(before.changed()), ["+a\u{202e}b.js 1/0"]);
    }
}
