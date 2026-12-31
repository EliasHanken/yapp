//! Whether a command deletes a whole folder: in Auto its person is asked first.
//!
//! **It's a help against mistakes, and no wall.** It reads the command and doesn't run it, so a
//! script, a program of the project or a name put together at run time gets by. What it does
//! read and can't be sure of, it asks about.

use std::fs;
use std::io::{ErrorKind, Read as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// Commands that delete, and a folder only if they're told to.
const DELETERS: [&str; 4] = ["rm", "grm", "srm", "rimraf"];
/// Those that hand names on to another command: which ones, only running them tells.
const HAND_ON: [&str; 7] = [
    "xargs", "gxargs", "parallel", "find", "gfind", "fd", "fdfind",
];
/// What runs the text it's given as a command.
const SHELLS: [&str; 8] = ["sh", "bash", "zsh", "dash", "ksh", "fish", "eval", "ssh"];
/// Languages whose code can stand in the command, with or without a version.
const LANGUAGES: [&str; 9] = [
    "python",
    "node",
    "perl",
    "ruby",
    "php",
    "deno",
    "bun",
    "osascript",
    "pwsh",
];
/// How a folder is deleted in one of those.
const CALLS: [&str; 9] = [
    "rmtree",
    "rmSync",
    "rimraf",
    "rm_rf",
    "rm_r",
    "remove_tree",
    "rmdirSync",
    ".rm(",
    "-Recurse",
];
/// Made anew from what else is there, by whoever made them.
const BUILT: [&str; 2] = ["node_modules", "__pycache__"];
/// What a program puts into a folder of its own that can be made anew: `target` has one.
const TAG: (&str, &[u8]) = (
    "CACHEDIR.TAG",
    b"Signature: 8a477f597d28d172789f06886806bc55",
);
/// How deep commands in commands are read.
const DEEP: u8 = 4;
/// How much of a folder is looked at to tell whether all in it is new.
const MOST: usize = 20_000;
const LOOKS: Duration = Duration::from_millis(500);
/// How long something counts as new.
const DAY: Duration = Duration::from_hours(24);
/// How many folders a question names.
const MOST_NAMED: usize = 3;

/// Where a command runs.
#[derive(Debug, Clone, Copy)]
pub struct At<'a> {
    /// The agent's, by its real path.
    pub folder: &'a Path,
    /// The one the console is in now.
    pub cwd: &'a Path,
    /// When the console was started, if that's known.
    pub since: Option<SystemTime>,
}

/// What a command deletes that its person should be asked about.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Deletes {
    /// The folders that go, by their names.
    pub whole: Vec<String>,
    /// Those that something in them goes from.
    pub part: Vec<String>,
    /// There's more, or there could be, and it has no name that can be said.
    pub more: bool,
}

impl Deletes {
    /// In words, as in "the folder a, in b, and more that I can't name". `name` says how one is
    /// called, or that it can't be said. Nothing if none can.
    pub fn says(&self, mut name: impl FnMut(&str) -> Option<String>) -> Option<String> {
        let whole = self.whole.iter().map(|one| ("the folder", one));
        let all = whole.chain(self.part.iter().map(|one| ("in", one)));
        let all: Vec<_> = all.collect();
        let named = all.iter().take(MOST_NAMED);
        let named: Vec<_> = named
            .filter_map(|(what, one)| Some(format!("{what} {}", name(one)?)))
            .collect();
        let more = match self.more || named.len() < all.len() {
            true => ", and more that I can't name",
            false => "",
        };
        (!named.is_empty()).then(|| format!("{}{more}", named.join(", ")))
    }
}

/// What `command` deletes that's to be asked about. Nothing if there's nothing to ask.
pub fn asks_about(command: &str, at: At<'_>) -> Option<Deletes> {
    let mut found = Found {
        until: Instant::now() + LOOKS,
        asks: false,
        deletes: Deletes::default(),
    };
    found.look(command, at, true, DEEP);
    found.asks.then_some(found.deletes)
}

struct Found {
    /// What isn't known by then is asked about.
    until: Instant,
    asks: bool,
    deletes: Deletes,
}

/// How much of a folder goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Much {
    Whole,
    Part,
}

impl Found {
    /// Nobody can tell what `text` does. If it may delete, it's asked about.
    fn ask_if_it_could(&mut self, text: &str) {
        let mut words = text.split(|c: char| !c.is_ascii_alphanumeric());
        let could = ["rm", "grm", "srm", "rimraf", "find", "fd", "rsync", "clean"];
        if words.any(|word| could.contains(&word)) {
            self.ask(Much::Part, None);
        }
    }

    fn ask(&mut self, much: Much, folder: Option<String>) {
        self.asks = true;
        let all = match much {
            Much::Whole => &mut self.deletes.whole,
            Much::Part => &mut self.deletes.part,
        };
        match folder {
            None => self.deletes.more = true,
            Some(folder) if !all.contains(&folder) => all.push(folder),
            Some(_) => {}
        }
    }

    /// `settled`: nothing ran before `command` that could have moved something.
    fn look(&mut self, command: &str, at: At<'_>, mut settled: bool, deep: u8) {
        let looks = deep > 0 && Instant::now() < self.until;
        let read = looks.then(|| read(command)).flatten();
        let Some(Line {
            commands,
            bodies,
            inner,
        }) = read
        else {
            return self.ask_if_it_could(command);
        };
        for inner in &inner {
            self.look(inner, at, false, deep - 1);
            settled = false;
        }
        // In these the shell runs what's in `$(…)`, whoever reads them.
        for body in bodies.iter().filter(|body| !body.as_it_stands) {
            if body.text.contains("$(") || body.text.contains('`') {
                self.ask_if_it_could(&body.text);
            }
        }
        let mut cwd = at.cwd.to_owned();
        let has = |all: &[&str]| {
            commands
                .iter()
                .any(|one| one.names().iter().any(|name| all.contains(name)))
        };
        // Its text can come from anywhere in the line: `echo "…" | sh`.
        if has(&SHELLS) || has(&HAND_ON) {
            let words = commands.iter().flat_map(|one| &one.words);
            let texts = words
                .map(|word| &word.text)
                .filter(|text| text.contains(char::is_whitespace));
            for text in texts.chain(bodies.iter().map(|body| &body.text)) {
                self.look(text, at, false, deep - 1);
            }
        }
        let language = |name: &&str| {
            // Also `python3.12`, and not `node_modules`.
            let version = |rest: &str| rest.chars().all(|c| c.is_ascii_digit() || c == '.');
            LANGUAGES
                .iter()
                .any(|one| name.strip_prefix(one).is_some_and(version))
        };
        if commands.iter().any(|one| one.names().iter().any(&language))
            && (CALLS.iter().any(|call| command.contains(call))
                // Also `os.system('rm …')` and `['rm', …]`.
                || command.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| word == "rm"))
        {
            self.ask(Much::Part, None);
        }
        for one in &commands {
            for inner in one.words.iter().flat_map(|word| &word.inner) {
                self.look(inner, at, false, deep - 1);
                settled = false;
            }
            let here = At { cwd: &cwd, ..at };
            let deleted = self.deletes(one, here, settled);
            settled &= match &one.words[..] {
                [cd, to] if cd.text == "cd" && to.sure && to.text != "-" => {
                    cwd = cwd.join(&to.text);
                    // If that didn't work, what's looked at from there isn't found, and it asks.
                    one.next != Next::Elsewhere
                }
                _ => deleted && one.next != Next::Elsewhere,
            };
        }
    }

    /// Whether `one` deletes, and so moves nothing.
    fn deletes(&mut self, one: &Command, at: At<'_>, settled: bool) -> bool {
        let names = one.names();
        let place = |all: &[&str]| names.iter().position(|name| all.contains(name));
        let after = |n: usize| &one.words[n + 1..];

        let handed = place(&HAND_ON);
        let by_a_variable = one
            .words
            .first()
            .is_some_and(|first| first.text.starts_with('$'));
        let deleter = place(&DELETERS).or(by_a_variable.then_some(0));
        if let Some(n) = deleter {
            let (whole, targets) = targets(after(n));
            let whole = whole || names[n] == "rimraf";
            if handed.is_some_and(|handed| handed < n) {
                self.ask(Much::Part, None);
                return false;
            }
            for target in targets {
                if (whole || target.is_all_in_it())
                    && target.is_asked_about(at, settled, self.until)
                {
                    let much = if target.sure { Much::Whole } else { Much::Part };
                    self.ask(much, target.folder(at));
                }
            }
            return !by_a_variable;
        }
        if let Some(n) = place(&["find", "gfind"])
            && after(n).iter().any(|word| word.text == "-delete")
        {
            let from = after(n)
                .iter()
                .take_while(|word| !word.text.starts_with('-'));
            let from: Vec<_> = from.collect();
            // Anything else says which of them.
            let all = after(n).len() == from.len() + 1;
            let much = if all { Much::Whole } else { Much::Part };
            for from in &from {
                self.ask(much, from.folder(at));
            }
            if from.is_empty() {
                self.ask(much, None);
            }
        }
        if let Some(n) = place(&["rsync"])
            && after(n).iter().any(|word| word.text.starts_with("--del"))
        {
            let to = after(n).iter().rfind(|word| !word.text.starts_with('-'));
            self.ask(Much::Part, to.and_then(|to| to.folder(at)));
        }
        if let Some(n) = place(&["git"])
            && cleans(after(n))
        {
            self.ask(Much::Part, None);
        }
        false
    }
}

/// Whether a folder goes with what's in it, and what's deleted, of the words after `rm`.
fn targets(words: &[Word]) -> (bool, Vec<&Word>) {
    let mut whole = false;
    let mut targets = Vec::new();
    let mut flags = true;
    // A variable can be the `-r` itself.
    let mut maybe = false;
    let mut alone = true;
    for word in words {
        let text = word.text.as_str();
        match text.strip_prefix("--") {
            Some("") if flags => flags = false,
            // Any beginning of it does.
            Some(long) if flags => whole |= "recursive".starts_with(long),
            _ if flags && text.starts_with('-') && text.len() > 1 => {
                whole |= text.contains(['r', 'R']);
            }
            _ => {
                maybe |= flags && text.starts_with('$');
                alone &= word.quoted && !word.bare;
                targets.push(word);
            }
        }
    }
    // `rm -f "$tmp"` is one name, so there's no other that it could be a flag for.
    maybe &= targets.len() > 1 || !alone || targets.iter().any(|word| word.several);
    (whole || maybe, targets)
}

/// Whether `git` with these words after it deletes what it doesn't know.
fn cleans(words: &[Word]) -> bool {
    let mut words = words.iter().map(|word| word.text.as_str());
    let does = loop {
        match words.next() {
            Some("-C" | "-c" | "--git-dir" | "--work-tree") => drop(words.next()),
            Some(flag) if flag.starts_with('-') => {}
            does => break does,
        }
    };
    let only_says = |flag: &str| {
        // What comes after an `e` in the same word is what it leaves alone.
        let mut letters = flag.chars().take_while(|c| *c != 'e');
        let short = flag.starts_with('-') && !flag.starts_with("--") && letters.any(|c| c == 'n');
        short || flag == "--dry-run"
    };
    does == Some("clean") && !words.any(only_says)
}

/// A word of a command, without its quotes.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Word {
    text: String,
    /// It's this text and no other: no variable, and no sign that stands for several names.
    sure: bool,
    /// A part of it was in quotes.
    quoted: bool,
    /// And a part wasn't.
    bare: bool,
    /// It can be several words, also in quotes.
    several: bool,
    /// The commands in it, as in `$(…)`.
    inner: Vec<String>,
}

impl Word {
    /// Without the folder that a program lies in.
    fn name(&self) -> &str {
        self.text.rsplit('/').next().unwrap_or_default()
    }

    /// `photos/*` and `photos/*.*`: the folder stays, and nothing or little in it.
    fn is_all_in_it(&self) -> bool {
        let name = self.name();
        !self.sure && name.contains('*') && name.chars().all(|c| "*?.".contains(c))
    }

    /// The name of the folder it means, or that what it means is in. Only of one that's there, and
    /// the agent's: everybody in the channel reads it, and any other word could be of its choice.
    fn folder(&self, at: At<'_>) -> Option<String> {
        let stands_for_more = |part: &&str| part.contains(['*', '?', '[', '{', '~', '$']);
        let parts = self.text.split('/');
        let plain: Vec<_> = parts.take_while(|part| !stands_for_more(part)).collect();
        // One that begins with such a sign isn't where we are, but anywhere.
        let there = plain.first().map(|_| at.cwd.join(plain.join("/")))?;
        let real = there.canonicalize().ok()?;
        let ours = real.is_dir() && real.starts_with(at.folder) && real != at.folder;
        ours.then(|| real.file_name()?.to_str().map(str::to_owned))?
    }

    /// Whether its person is asked before the folder of this name goes.
    fn is_asked_about(&self, at: At<'_>, settled: bool, until: Instant) -> bool {
        if !self.sure {
            return true;
        }
        let path = Path::new(&self.text);
        let (Some(name), Some(parent)) = (path.file_name(), path.parent()) else {
            return true;
        };
        // `photos/.` is all that's in it, and Rust reads it as `photos`.
        if self.text.trim_end_matches('/').ends_with("/.") {
            return true;
        }
        // From here on it goes by what's on the disk, and that may be another by then.
        if !settled {
            return true;
        }
        // By what it is, and never what a link or `..` leads to.
        let itself = || {
            let there = at
                .cwd
                .canonicalize()?
                .join(path)
                .components()
                .collect::<PathBuf>();
            Ok::<_, std::io::Error>(there.canonicalize()? == there && there.starts_with(at.folder))
        };
        if BUILT.iter().any(|built| name == *built) && itself().is_ok_and(|is| is) {
            return false;
        }
        let parent = match at.cwd.join(parent).canonicalize() {
            // It may be there from where the shell really is.
            Err(_) => return true,
            Ok(parent) => parent,
        };
        let real = parent.join(name);
        if !real.starts_with(at.folder) || real == at.folder {
            return true;
        }
        match fs::symlink_metadata(&real) {
            Err(e) if e.kind() == ErrorKind::NotFound => false,
            Err(_) => true,
            // A link goes by itself, but with a slash behind it what it leads to does.
            Ok(there) if !there.is_dir() => self.text.ends_with('/'),
            Ok(_) => {
                let Some(since) = at.since else { return true };
                !is_tagged(&real, since) && !is_new(&real, since, until)
            }
        }
    }
}

/// Whether `folder` says of itself that it can be made anew, and did so before `since`: the agent
/// can write that too.
fn is_tagged(folder: &Path, since: SystemTime) -> bool {
    let (name, says) = TAG;
    let tag = folder.join(name);
    let there = fs::symlink_metadata(&tag);
    if !there.is_ok_and(|there| there.is_file() && is_from_before(&there, since)) {
        return false;
    }
    let mut begins = Vec::new();
    let read =
        fs::File::open(tag).and_then(|tag| tag.take(says.len() as u64).read_to_end(&mut begins));
    read.is_ok() && begins == says
}

/// Whether nothing about it changed after `since`. That time nobody can set, as they can the others.
#[cfg(unix)]
fn is_from_before(there: &fs::Metadata, since: SystemTime) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let since = since.duration_since(SystemTime::UNIX_EPOCH);
    since.is_ok_and(|since| i64::try_from(since.as_secs()).is_ok_and(|since| there.ctime() < since))
}

// Agents aren't set up on Windows itself.
#[cfg(not(unix))]
fn is_from_before(_: &fs::Metadata, _: SystemTime) -> bool {
    false
}

/// Whether `folder` and all that's in it was made after `since` and within a day: a console can be
/// open for weeks. What was moved there is as old as it was. If that can't be told, or takes
/// longer than `until`, it isn't.
fn is_new(folder: &Path, since: SystemTime, until: Instant) -> bool {
    let Some(yesterday) = SystemTime::now().checked_sub(DAY) else {
        return false;
    };
    let since = since.max(yesterday);
    let made = |path: &Path| fs::symlink_metadata(path).and_then(|there| there.created());
    let mut to_look: Vec<PathBuf> = vec![folder.to_owned()];
    let mut seen = 0;
    while let Some(path) = to_look.pop() {
        seen += 1;
        if seen > MOST || Instant::now() > until || !made(&path).is_ok_and(|made| made >= since) {
            return false;
        }
        if fs::symlink_metadata(&path).is_ok_and(|there| there.is_dir()) {
            let Ok(entries) = fs::read_dir(&path) else {
                return false;
            };
            for entry in entries {
                let Ok(entry) = entry else { return false };
                to_look.push(entry.path());
            }
        }
    }
    true
}

/// One command of a line.
#[derive(Debug, Default)]
struct Command {
    words: Vec<Word>,
    next: Next,
}

/// How the next command is joined to one.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// It runs after it, in the same shell.
    #[default]
    After,
    /// Beside it, in another, or only if it didn't work.
    Elsewhere,
}

impl Command {
    fn names(&self) -> Vec<&str> {
        self.words.iter().map(Word::name).collect()
    }
}

struct Line {
    commands: Vec<Command>,
    /// What's written below a command for it to read.
    bodies: Vec<Body>,
    /// The commands in `$(…)` that are no part of a command's words.
    inner: Vec<String>,
}

struct Body {
    text: String,
    /// The shell changes nothing in it.
    as_it_stands: bool,
}

/// The commands in `text`, as far as a shell's rules are needed for that. Nothing if a quote or a
/// bracket doesn't end.
fn read(text: &str) -> Option<Line> {
    let mut signs = Signs(text.chars().peekable());
    let mut line = Line {
        commands: Vec::new(),
        bodies: Vec::new(),
        inner: Vec::new(),
    };
    let mut now = Command::default();
    let mut word: Option<Word> = None;
    // The next word is a file to write or read, and none of the command's.
    let mut file = false;
    // The words that end what's written below.
    let mut ends: Vec<Word> = Vec::new();
    // The next word is one of those.
    let mut end = false;
    let new = || Word {
        sure: true,
        ..Word::default()
    };
    loop {
        let sign = signs.0.next();
        let is_over = sign.is_none_or(|c| c.is_whitespace() || ";&|()<>".contains(c));
        if is_over && let Some(word) = word.take() {
            // The number of what's sent elsewhere, as in `2>`.
            let number =
                matches!(sign, Some('<' | '>')) && word.text.chars().all(|c| c.is_ascii_digit());
            if end {
                ends.push(word);
            } else if file {
                // What's read from `<<<` is all the text there is.
                line.inner.extend(word.inner);
                line.bodies.push(Body {
                    text: word.text,
                    as_it_stands: true,
                });
            } else if !number {
                now.words.push(word);
            }
            (end, file) = (false, false);
        }
        let Some(sign) = sign else { break };
        let mut next = None;
        match sign {
            '\n' => {
                for end in std::mem::take(&mut ends) {
                    line.bodies.push(Body {
                        text: signs.below(&end.text)?,
                        as_it_stands: end.quoted,
                    });
                }
                next = Some(Next::After);
            }
            ';' => next = Some(Next::After),
            '&' if signs.eats('&') => next = Some(Next::After),
            '&' if signs.eats('>') => {
                signs.eats('>');
                file = true;
            }
            '|' => {
                signs.eats('|');
                next = Some(Next::Elsewhere);
            }
            '&' | '(' | ')' => next = Some(Next::Elsewhere),
            '<' if signs.eats('<') => {
                if signs.eats('<') {
                    file = true;
                } else {
                    signs.eats('-');
                    end = true;
                }
            }
            '<' | '>' => {
                // `>>`, `>|` and `>&`.
                let _ = signs.eats('>') || signs.eats('|') || signs.eats('&');
                // In `<(…)` it's a command like any other.
                file = signs.0.peek() != Some(&'(');
            }
            '#' if word.is_none() => signs.leaves_the_line(),
            c if c.is_whitespace() => {}
            c => {
                let word = word.get_or_insert_with(new);
                signs.adds(c, word)?;
            }
        }
        if let Some(next) = next {
            now.next = next;
            line.commands.push(std::mem::take(&mut now));
        }
    }
    if !ends.is_empty() {
        return None;
    }
    line.commands.push(now);
    line.commands
        .retain(|one| !one.words.is_empty() || one.next == Next::Elsewhere);
    Some(line)
}

struct Signs<'a>(std::iter::Peekable<std::str::Chars<'a>>);

impl Signs<'_> {
    fn eats(&mut self, sign: char) -> bool {
        self.0.next_if_eq(&sign).is_some()
    }

    /// Up to the end of this line, which stays.
    fn leaves_the_line(&mut self) {
        while self.0.next_if(|c| *c != '\n').is_some() {}
    }

    /// The lines up to one that is `end`, if there's one.
    fn below(&mut self, end: &str) -> Option<String> {
        let mut body = String::new();
        while self.0.peek().is_some() {
            let mut line = String::new();
            while let Some(c) = self.0.next_if(|c| *c != '\n') {
                line.push(c);
            }
            self.0.next();
            if line.trim_start_matches('\t') == end {
                return Some(body);
            }
            body += &line;
            body.push('\n');
        }
        None
    }

    /// `c` and what belongs to it, up to the end of a quote, goes to `word`.
    fn adds(&mut self, c: char, word: &mut Word) -> Option<()> {
        word.quoted |= matches!(c, '\\' | '\'' | '"');
        word.bare |= !matches!(c, '\'' | '"');
        match c {
            '\\' => match self.0.next() {
                // The line goes on in the next.
                Some('\n') | None => {}
                Some(c) => word.text.push(c),
            },
            '\'' => loop {
                match self.0.next()? {
                    '\'' => break,
                    c => word.text.push(c),
                }
            },
            '"' => loop {
                match self.0.next()? {
                    '"' => break,
                    '\\' => match self.0.next()? {
                        '\n' => {}
                        c if "$`\"\\".contains(c) => word.text.push(c),
                        c => word.text.extend(['\\', c]),
                    },
                    c @ ('$' | '`') => self.stands_for(c, word)?,
                    c => word.text.push(c),
                }
            },
            '$' | '`' => self.stands_for(c, word)?,
            c => {
                // A bracket or a star stands for names that are there.
                if "*?[{".contains(c) || (c == '~' && word.text.is_empty()) {
                    word.sure = false;
                }
                word.text.push(c);
            }
        }
        Some(())
    }

    /// Whether what comes after a `$` is one word in quotes: `$name`, `${name}`, `$(…)`, `$$`
    /// and a few like `${name:-text}`.
    /// Not `$@`, `${list[@]}`, or what zsh takes apart, as in `${(f)text}`.
    fn is_one_word(&self) -> bool {
        let mut after = self.0.clone();
        let is_name = |c: &char| c.is_ascii_alphanumeric() || *c == '_';
        let braces = after.next_if_eq(&'{').is_some();
        if !braces && after.peek().is_none_or(|c| "($\"".contains(*c)) {
            return true;
        }
        // Up to the bracket, and nothing in it stands for more, but for `not`.
        let is_plain = |after: &mut std::iter::Peekable<std::str::Chars<'_>>, not: &str| {
            let end = after.find(|c| "}{$`@[\"'\\".contains(*c) || not.contains(*c));
            end == Some('}')
        };
        let mut name = 0;
        while after.next_if(is_name).is_some() {
            name += 1;
        }
        let ends = !braces
            || match after.next() {
                Some('}') => true,
                // `${dir:-/tmp}`, and `${file%.txt}` with a pattern that may have a star.
                Some(':') => after.next() == Some('-') && is_plain(&mut after, "*"),
                Some('%' | '#' | '/') => is_plain(&mut after, ""),
                _ => false,
            };
        // `$list[@]` in zsh.
        name > 0 && ends && after.peek() != Some(&'[')
    }

    /// A variable, or a command whose words stand here.
    fn stands_for(&mut self, c: char, word: &mut Word) -> Option<()> {
        word.sure = false;
        word.text.push('$');
        word.several |= c == '$' && !self.is_one_word();
        // The number of the shell, and no name begins after it.
        if c == '$' && self.eats('$') {
            return Some(());
        }
        let mut inner = String::new();
        if c == '`' {
            loop {
                match self.0.next()? {
                    '`' => break,
                    '\\' => inner.push(self.0.next()?),
                    c => inner.push(c),
                }
            }
        } else if self.eats('(') {
            let mut open = 1;
            loop {
                let c = self.0.next()?;
                open += i32::from(c == '(') - i32::from(c == ')');
                if open == 0 {
                    break;
                }
                inner.push(c);
            }
        }
        if !inner.is_empty() {
            word.inner.push(inner);
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project from before the console, and what was made since.
    struct Shop {
        _dir: tempfile::TempDir,
        folder: PathBuf,
        since: SystemTime,
    }

    impl Shop {
        fn new() -> Shop {
            let dir = tempfile::tempdir().unwrap();
            let folder = dir.path().canonicalize().unwrap().join("shop");
            for old in [
                "old-photos",
                "web/pictures",
                "node_modules/x",
                "web/node_modules",
                "target",
                "bare/target",
            ] {
                fs::create_dir_all(folder.join(old)).unwrap();
            }
            fs::write(folder.join("old-photos/1.txt"), "x").unwrap();
            fs::write(folder.join("a.txt"), "x").unwrap();
            fs::write(folder.join("target/CACHEDIR.TAG"), TAG.1).unwrap();
            // A disk may keep whole seconds.
            std::thread::sleep(Duration::from_millis(1100));
            let since = SystemTime::now();
            std::thread::sleep(Duration::from_millis(20));
            fs::create_dir_all(folder.join("try/deep")).unwrap();
            fs::write(folder.join("try/deep/1.txt"), "x").unwrap();
            Shop {
                _dir: dir,
                folder,
                since,
            }
        }

        fn asks(&self, command: &str) -> Option<Deletes> {
            let at = At {
                folder: &self.folder,
                cwd: &self.folder,
                since: Some(self.since),
            };
            asks_about(command, at)
        }
    }

    #[test]
    fn deleting_a_folder_is_asked_about_however_its_written() {
        let shop = Shop::new();
        for command in [
            "rm -rf old-photos",
            "rm -r old-photos/",
            "rm -fR old-photos",
            "rm -f -r -- old-photos",
            "rm --recursive old-photos",
            "rm --rec old-photos",
            "rm old-photos -r",
            "/bin/rm -rf ./old-photos",
            "\\rm -rf old-photos",
            "r'm' -\"r\"f 'old-photos'",
            "command rm -rf old-photos",
            "X=1 nice -n 5 rm -rf old-photos",
            "rm -rf a.txt old-photos",
            "ls && rm -rf old-photos",
            "ls; rm -rf old-photos",
            "ls\nrm -rf old-photos",
            "ls | cat & rm -rf old-photos",
            "(rm -rf old-photos)",
            "{ rm -rf old-photos; }",
            "if true; then rm -rf old-photos; fi",
            "rm -rf \\\n  old-photos",
            "rm -rf old-photos 2>/dev/null",
            "rm 2>&1 -rf old-photos",
            "rm -rf old-photos # it's old",
            "sh -c 'rm -rf old-photos'",
            "bash -lc \"cd . && rm -rf old-photos\"",
            "eval 'rm -rf old-photos'",
            "echo 'rm -rf old-photos' | sh",
            "sh <<EOF\nrm -rf old-photos\nEOF",
            "sh <<< 'rm -rf old-photos'",
            "echo \"$(rm -rf old-photos)\"",
            "echo `rm -rf old-photos`",
            "cat > a.txt <<'EOF'\ndon't\nEOF\nrm -rf old-photos",
            "find old-photos -delete",
            "rsync -a --delete web/ old-photos",
            "rsync -a --del web/ old-photos/",
            "rm old-photos/*",
            "rm -rf old-photos/*",
            "npx rimraf old-photos",
            "cd web && rm -rf ../old-photos",
            "mv old-photos try/x && rm -rf old-photos",
            "rm $'-r' old-photos",
            "rm $FLAGS old-photos",
            "cat <<< \"$(rm -r old-photos)\"",
            "ls > \"$(rm -r old-photos)\"",
        ] {
            let Deletes { whole, part, .. } = shop.asks(command).expect(command);
            assert_eq!([whole, part].concat(), ["old-photos"], "{command}");
        }
    }

    #[test]
    fn what_it_cant_be_sure_of_is_asked_about_too() {
        let shop = Shop::new();
        for command in [
            "rm -rf .",
            "rm -rf *",
            "rm -rf \"$DIR\"",
            "rm -rf $(cat list)",
            "rm -r \"$@\"",
            "rm -r \"${list[@]}\"",
            // One of these can be the `-r`, and zsh takes more apart than others.
            "rm \"${(f)x}\"",
            "rm \"${(s: :)x}\"",
            "rm \"${(z)x}\"",
            "rm \"$list[@]\"",
            "rm \"${x:-$@}\"",
            "rm \"${x:-*}\"",
            "rm \"${x:-${list[@]}}\"",
            "rm \"${x%$@}\"",
            "rm \"${x:-`cat list`}\"",
            "rm \"${list[@]%.txt}\"",
            "git clean -fdx -enode_modules",
            "rm \"$@\"",
            "rm -f \"${@:2}\"",
            "rm \"${list[@]}\"",
            "rm \"${(@)list}\"",
            "rm \"${=list}\"",
            "rm \"$=list\"",
            "rm -rf /",
            "$RM -rf old-photos",
            "ls | xargs rm",
            "ls | xargs -0 rm -rf",
            "find . -name '*.txt' -exec rm {} +",
            "fd old -x rm -r",
            "git clean -fd",
            "git -C web clean -fdx",
            "python3 -c \"import shutil; shutil.rmtree('old-' + 'photos')\"",
            "python3 - <<EOF\nimport shutil\nshutil.rmtree('x')\nEOF",
            "python3 -c \"import os; os.system('rm -rf x')\"",
            "python3 -c \"import subprocess as s; s.run(['rm', '-rf', 'x'])\"",
            "node -e \"require('child_process').execSync('rm -rf x')\"",
            "rm $FLAGS",
            "rm \"$FLAG\" \"$tmp\"",
            "rm -r \"$tmp\"",
            "node -e \"fs.rmSync('x', { recursive: true })\"",
            "rm -rf 'old-photos",
            // Whichever command reads it, the shell runs what's in the brackets.
            "cat <<EOF\n$(rm -r old-photos)\nEOF",
            "cat <<EOF\n`rm -r old-photos`\nEOF",
            "cat <(rm -r old-photos)",
            "ls | tee >(rm -r old-photos)",
            "cat <<EOF\nrm -r old-photos",
            "((x = 1<<2))\nrm -r old-photos",
            // Where are we, if there's no such folder?
            "cd not-there; rm -rf x",
            "cd not-there\nrm -rf x",
            "cd not-there && rm -rf x",
            "rm -rf not-there/x",
            "sh -c \"sh -c \\\"sh -c 'sh -c \\\\\\\"rm -rf x\\\\\\\"'\\\"\"",
        ] {
            assert!(shop.asks(command).is_some(), "{command}");
        }
        // What's moved is as old as it was, also in a new folder.
        fs::rename(
            shop.folder.join("old-photos"),
            shop.folder.join("try/deep/x"),
        )
        .unwrap();
        for command in ["rm -rf try/deep/x", "rm -rf try"] {
            assert!(shop.asks(command).is_some(), "{command}");
        }
    }

    /// No less than what goes, and no more.
    #[test]
    fn it_says_how_much_goes() {
        let shop = Shop::new();
        let quoted = |name: &str| Some(format!("`{name}`"));
        for (command, says) in [
            (
                "rm -rf old-photos web",
                "the folder `old-photos`, the folder `web`",
            ),
            (
                "rm -rf old-photos /etc/other",
                "the folder `old-photos`, and more that I can't name",
            ),
            ("find old-photos -delete", "the folder `old-photos`"),
            ("find old-photos -name '*.bak' -delete", "in `old-photos`"),
            ("rm -rf old-photos/*.o", "in `old-photos`"),
            ("rm old-photos/*.*", "in `old-photos`"),
            ("rm old-photos/?*", "in `old-photos`"),
            ("rsync -a --delete web/ old-photos/", "in `old-photos`"),
            (
                "rm -rf old-photos web bare web/pictures",
                "the folder `old-photos`, the folder `web`, the folder `bare`, and more that I \
                 can't name",
            ),
        ] {
            let asks = shop.asks(command).expect(command);
            assert_eq!(asks.says(quoted).as_deref(), Some(says), "{command}");
        }
        let asks = shop.asks("rm -rf old-photos").unwrap();
        assert_eq!(asks.says(|_| None), None);
    }

    #[test]
    fn outside_its_folder_it_always_asks() {
        let shop = Shop::new();
        let beside = shop.folder.with_file_name("beside");
        for made in ["x", "node_modules"] {
            fs::create_dir_all(beside.join(made)).unwrap();
        }
        let beside = beside.display();
        for command in [
            format!("rm -rf '{beside}/x'"),
            format!("rm -rf '{beside}/node_modules'"),
            "rm -rf ../beside/x".to_owned(),
            "rm -rf ../beside/node_modules".to_owned(),
            "cd .. && rm -rf beside/node_modules".to_owned(),
        ] {
            assert!(shop.asks(&command).is_some(), "{command}");
        }
    }

    /// A console can be open for weeks.
    #[test]
    fn new_is_also_of_today() {
        let shop = Shop::new();
        let soon = Instant::now() + Duration::from_secs(60);
        let long_ago = SystemTime::now() - 9 * DAY;
        assert!(is_new(&shop.folder, long_ago, soon));
        assert!(!is_new(&shop.folder, long_ago, Instant::now()));
        // On this one something is older than a day, if its disk lets that be set.
        #[cfg(target_os = "macos")]
        {
            use std::os::macos::fs::FileTimesExt as _;
            let old = fs::FileTimes::new().set_created(SystemTime::now() - 2 * DAY);
            let file = fs::File::options()
                .write(true)
                .open(shop.folder.join("a.txt"));
            file.unwrap().set_times(old).unwrap();
            assert!(!is_new(&shop.folder, long_ago, soon));
        }
    }

    #[test]
    fn what_can_be_made_again_goes_unasked() {
        let shop = Shop::new();
        for command in [
            "rm -rf node_modules",
            "rm -rf ./web/node_modules/",
            #[cfg(unix)]
            "rm -rf target && cargo build",
            "rm -rf try",
            "cd try && rm -rf deep",
            "cd try; rm -rf deep",
            "rm -rf try node_modules",
            "rm -rf not-there && mkdir not-there",
        ] {
            assert_eq!(shop.asks(command), None, "{command}");
        }
        // Only the name of one, a way out of it, and what may have changed since we looked.
        for command in [
            "rm -rf bare/target",
            "rm -rf node_modules/../old-photos",
            "rm -rf node_modules/x",
            "mv old-photos try/y; rm -rf try",
            "cd web | rm -rf try",
            "mv old-photos node_modules/y; rm -rf node_modules",
        ] {
            assert!(shop.asks(command).is_some(), "{command}");
        }
        let at = At {
            folder: &shop.folder,
            cwd: &shop.folder,
            since: None,
        };
        for command in ["rm -rf try", "rm -rf target"] {
            assert!(asks_about(command, at).is_some(), "{command}");
        }
    }

    /// The agent can write that file as well, and `touch` makes any file look old.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_was_marked_since_isnt_a_cache() {
        let shop = Shop::new();
        let tag = shop.folder.join("old-photos/CACHEDIR.TAG");
        fs::write(&tag, TAG.1).unwrap();
        let old = SystemTime::now() - Duration::from_secs(9_000_000);
        let times = fs::FileTimes::new().set_modified(old).set_accessed(old);
        let file = fs::File::options().write(true).open(&tag).unwrap();
        file.set_times(times).unwrap();
        assert!(shop.asks("rm -rf old-photos").is_some());
        // One from before, brought here.
        fs::rename(shop.folder.join("target/CACHEDIR.TAG"), &tag).unwrap();
        assert!(shop.asks("rm -rf old-photos").is_some());
    }

    /// Everybody in the channel reads it.
    #[test]
    fn only_a_folder_that_is_there_is_named() {
        let shop = Shop::new();
        for command in [
            "ls; rm -rf the-key-is-1234",
            "ls; rm -rf old-photos/the-key-is-1234",
            "ls; rm -rf the-key-is-1234/*",
            "rm -rf $KEY/old-photos",
            "rm -rf /tmp ..",
            "find the-key-is-1234 -delete",
            "rsync --delete a the-key-is-1234",
        ] {
            let nothing = Deletes {
                more: true,
                ..Deletes::default()
            };
            assert_eq!(shop.asks(command), Some(nothing), "{command}");
        }
    }

    #[test]
    fn other_commands_go_on() {
        let shop = Shop::new();
        for command in [
            "",
            "rm a.txt",
            "rm -f a.txt b.txt",
            "rm -f \"$tmp\"",
            "rm -f \"${tmp}\"",
            "rm \"$dir/a.txt\"",
            "rm \"${name}.log\"",
            "rm \"${TMPDIR:-/tmp}/x.txt\"",
            "rm \"${f%.txt}.log\"",
            "rm \"${f%%.*}.log\"",
            "rm \"${f##*/}\"",
            "rm \"${f/ /_}\"",
            "rm \"$dir/$name-1.txt\"",
            "rm \"/tmp/x.$$.txt\"",
            "rm \"$(pwd)/`date`.txt\"",
            "rm \"$(cat name)\"",
            "python3 scripts/clean.py",
            "rm -rf a.txt",
            "rm *.log",
            "rmdir old-photos",
            "docker run --rm x",
            "git commit -m \"rm -rf old-photos\"",
            "git commit -m clean",
            "git clean -nd",
            "git clean -dne x",
            "git clean --dry-run -d",
            "echo 'rm -rf old-photos' > a.txt",
            "cat > a.txt <<EOF\nrm -rf old-photos\ndon't\nEOF",
            "cat > a.txt <<'EOF'\nWrite `rm -r x`\nEOF",
            "cat <<EOF\nIn $(date) form\nEOF",
            "grep -rn rmtree .",
            "find . -name '*.txt'",
            "rsync -a web/ old-photos/",
            "sh -c 'ls -r'",
            "grep -rn rmtree node_modules",
            "python3 -c 'print(1)'",
            "cargo test && ls",
        ] {
            assert_eq!(shop.asks(command), None, "{command}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_goes_by_itself_and_what_it_leads_to_doesnt() {
        let shop = Shop::new();
        std::os::unix::fs::symlink("old-photos", shop.folder.join("link")).unwrap();
        std::os::unix::fs::symlink("..", shop.folder.join("up")).unwrap();
        assert_eq!(shop.asks("rm -rf link"), None);
        // The name alone says nothing, if it's one of these.
        fs::create_dir(shop.folder.join("lib")).unwrap();
        std::os::unix::fs::symlink("../old-photos", shop.folder.join("lib/node_modules")).unwrap();
        std::os::unix::fs::symlink(".", shop.folder.join("here")).unwrap();
        for command in ["rm -rf lib/node_modules/", "ls; rm -rf here/node_modules"] {
            assert!(shop.asks(command).is_some(), "{command}");
        }
        for command in ["rm -rf link/", "rm -rf up/shop", "rm -rf up/other-shop/."] {
            assert!(shop.asks(command).is_some(), "{command}");
        }
    }
}
