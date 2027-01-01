//! What git leaves alone in a folder, read from its files as git does, without git: a program of the
//! folder's could be started by it. **And what holds secrets, which nothing leaves out of that.**
//!
//! **Never a guess.** A file of rules with one that we can't read for certain counts as none that can
//! be read ([`Rules::read`]): what's beside it isn't shown. And where git itself takes a rule one way
//! or another, by the computer it's on, a file is hidden if either way hides it: a rule counts for
//! capitals and small letters alike, and one that takes a file back only if both ways do.

use std::cell::Cell;
use std::collections::HashMap;
use std::time::Instant;

use crate::settings::{ENVIRONMENT, KEYS};

/// More than that in one file, and what's beside it isn't shown.
pub const RULES_BYTES: u64 = 128 * 1024;
/// In one file, and in all of them together.
const RULES: usize = 2000;
const ALL_RULES: usize = 10_000;
/// In one rule.
const RULE_BYTES: usize = 400;
const PARTS: usize = 24;
/// After so many rules it's asked whether there's time left.
const AT_ONCE: u32 = 16;

/// Files and folders that aren't read for the agent either ([`ENVIRONMENT`], [`KEYS`]), and some more: here
/// nobody has to be able to work with them.
const SECRETS: [&str; 19] = [
    ".env*",
    "*secret*",
    "*credential*",
    "*password*",
    "*private*key*",
    "*.gpg",
    "*.asc",
    "*.kdbx",
    "*.keychain",
    "*.keychain-db",
    "*.ovpn",
    "_netrc",
    ".vault-token",
    "kubeconfig*",
    ".kube",
    ".ssh",
    ".gnupg",
    ".aws",
    ".git",
];

/// The rules for one folder and all below it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rules(Vec<Rule>);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Rule {
    /// Between slashes. `**` is any number of them.
    parts: Vec<Vec<u8>>,
    takes_back: bool,
    only_folders: bool,
}

/// A rule that we don't read as git does, for certain.
struct NotSure;

impl Rules {
    /// Nothing if there are more than anybody writes, or one that we aren't sure of.
    pub fn read(bytes: &[u8]) -> Option<Rules> {
        // Git leaves this mark out, too.
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        let mut rules = Vec::new();
        for line in bytes.split_inclusive(|byte| *byte == b'\n') {
            let line = match line.strip_suffix(b"\n") {
                Some(line) => line.strip_suffix(b"\r").unwrap_or(line),
                None => line,
            };
            rules.extend(Rule::read(line).ok()?);
            if rules.len() > RULES {
                return None;
            }
        }
        Some(Rules(rules))
    }

    /// The same without those that take something back: for a file of which it isn't sure whether git
    /// reads it.
    pub fn only_hiding(mut self) -> Rules {
        self.0.retain(|rule| !rule.takes_back);
        self
    }

    /// What the last rule for `path` says, seen from the folder of these rules: hidden or taken back.
    fn say(&self, path: &str, is_folder: bool, time: &Time) -> Option<bool> {
        let path: Vec<&[u8]> = path.as_bytes().split(|byte| *byte == b'/').collect();
        for rule in self.0.iter().rev() {
            if time.is_over() {
                return Some(true);
            }
            if (is_folder || !rule.only_folders) && rule.fits(&path) {
                return Some(!rule.takes_back);
            }
        }
        None
    }
}

impl Rule {
    fn read(line: &[u8]) -> Result<Option<Rule>, NotSure> {
        if line.starts_with(b"#") {
            return Ok(None);
        }
        let line = without_spaces_at_the_end(line);
        let (takes_back, line) = match line.strip_prefix(b"!") {
            Some(line) => (true, line),
            None => (false, line),
        };
        let (only_folders, line) = match line.strip_suffix(b"/") {
            Some(line) => (true, line),
            None => (false, line),
        };
        let is_anywhere = !line.contains(&b'/');
        let line = line.strip_prefix(b"/").unwrap_or(line);
        if line.is_empty() {
            return Ok(None);
        }
        if line.len() > RULE_BYTES || !is_plain(line, takes_back) {
            return Err(NotSure);
        }
        let anywhere = is_anywhere.then(|| b"**".to_vec());
        let parts = line.split(|byte| *byte == b'/').map(<[u8]>::to_vec);
        let parts: Vec<_> = anywhere.into_iter().chain(parts).collect();
        // Not every git reads `a**` alike.
        let is_odd = |part: &Vec<u8>| part != b"**" && part.windows(2).any(|two| two == b"**");
        if parts.len() > PARTS || parts.iter().any(is_odd) {
            return Err(NotSure);
        }
        Ok(Some(Rule {
            parts,
            takes_back,
            only_folders,
        }))
    }

    fn fits(&self, path: &[&[u8]]) -> bool {
        // Which ends of the path the rest of the rule fits, from its last part on.
        let mut fits = vec![false; path.len() + 1];
        fits[path.len()] = true;
        for (n, part) in self.parts.iter().enumerate().rev() {
            let mut next = vec![false; path.len() + 1];
            if part == b"**" {
                // At the end it's everything inside, and not the folder itself.
                let is_last = n + 1 == self.parts.len();
                let mut any = false;
                for at in (0..=path.len()).rev() {
                    let inside = !is_last || at < path.len();
                    any |= fits[at];
                    next[at] = any && inside;
                }
            } else {
                for at in 0..path.len() {
                    next[at] = fits[at + 1] && self.takes(part, path[at]);
                }
            }
            fits = next;
        }
        fits[0]
    }

    /// Whether `part` means `name`, as far as that hides more rather than less.
    fn takes(&self, part: &[u8], name: &[u8]) -> bool {
        let of_any_letters = part.iter().all(|byte| *byte == b'*');
        if !name.is_ascii() && !of_any_letters {
            // Git goes by bytes, and a Mac may write one letter in two ways.
            return !self.takes_back
                && (part.iter().any(|byte| b"?[".contains(byte)) || is_like(part, name, true));
        }
        match self.takes_back {
            true => is_like(part, name, false) && is_like(part, name, true),
            false => is_like(part, name, false) || is_like(part, name, true),
        }
    }
}

/// Whether we read this rule as git does: signs that everybody reads alike, `*`, `?`, one of them in
/// `[a-z0-9_.]`, and `\` before a sign that's no letter.
fn is_plain(line: &[u8], takes_back: bool) -> bool {
    let mut rest = line;
    while let [byte, after @ ..] = rest {
        rest = match byte {
            b'\\' => match after {
                [sign @ b' '..=b'~', after @ ..]
                    if *sign != b'/' && !sign.is_ascii_alphanumeric() =>
                {
                    after
                }
                _ => return false,
            },
            b'[' => match after.iter().position(|byte| *byte == b']') {
                Some(end) if is_plain_choice(&after[..end], takes_back) => &after[end + 1..],
                _ => return false,
            },
            b' '..=b'~' => after,
            _ => return false,
        };
    }
    true
}

/// What stands between `[` and `]`: letters, digits, `_` and `.`, or from one of a kind to another.
/// Where capitals are as small letters, git has it that `[A]` is no letter at all. So a capital has to
/// have its small letter beside it where that could show more.
fn is_plain_choice(choice: &[u8], takes_back: bool) -> bool {
    let (not, mut rest) = match choice {
        [b'!' | b'^', rest @ ..] => (true, rest),
        choice => (false, choice),
    };
    let is_alone = |byte: &u8| {
        byte.is_ascii_uppercase() && (not || !choice.contains(&byte.to_ascii_lowercase()))
    };
    if rest.is_empty() || ((not || takes_back) && choice.iter().any(is_alone)) {
        return false;
    }
    let is_one = |byte: &u8| byte.is_ascii_alphanumeric() || b"_.".contains(byte);
    let of_a_kind = |from: &u8, to: &u8| {
        from <= to
            && [
                u8::is_ascii_digit,
                u8::is_ascii_lowercase,
                u8::is_ascii_uppercase,
            ]
            .iter()
            .any(|kind| kind(from) && kind(to))
    };
    while !rest.is_empty() {
        rest = match rest {
            [from, b'-', to, rest @ ..] if of_a_kind(from, to) => rest,
            [_, b'-', ..] => return false,
            [one, rest @ ..] if is_one(one) => rest,
            _ => return false,
        };
    }
    true
}

/// As git does it: a space after `\` stays, and all before it.
fn without_spaces_at_the_end(line: &[u8]) -> &[u8] {
    let mut end = 0;
    let mut at = 0;
    while at < line.len() {
        match line[at] {
            b' ' => at += 1,
            b'\\' => {
                at = (at + 2).min(line.len());
                end = at;
            }
            _ => {
                at += 1;
                end = at;
            }
        }
    }
    &line[..end]
}

/// Whether `name` is one that `pattern` means: `*`, `?`, `[a-z]` and `\` as in a shell. In a time that
/// grows with both, whatever they are.
fn is_like(pattern: &[u8], name: &[u8], any_case: bool) -> bool {
    let of = |text: &[u8]| match any_case {
        true => text.to_ascii_lowercase(),
        false => text.to_vec(),
    };
    let (pattern, name) = (of(pattern), of(name));
    let (mut p, mut n) = (0, 0);
    // Where the last star was, and how much it took.
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        if pattern.get(p) == Some(&b'*') {
            star = Some((p + 1, n));
            p += 1;
            continue;
        }
        if let Some(next) = one(&pattern, p, name[n]) {
            (p, n) = (next, n + 1);
            continue;
        }
        let Some((after, took)) = star else {
            return false;
        };
        star = Some((after, took + 1));
        (p, n) = (after, took + 1);
    }
    pattern[p..].iter().all(|byte| *byte == b'*')
}

/// Where the pattern goes on after `byte`, if its part at `p` takes it.
fn one(pattern: &[u8], p: usize, byte: u8) -> Option<usize> {
    match *pattern.get(p)? {
        b'?' => Some(p + 1),
        b'\\' => (*pattern.get(p + 1)? == byte).then_some(p + 2),
        b'[' => {
            let end = p + pattern[p..].iter().position(|byte| *byte == b']')?;
            let (not, mut rest) = match &pattern[p + 1..end] {
                [b'!' | b'^', rest @ ..] => (true, rest),
                rest => (false, rest),
            };
            let mut is_in = false;
            while !rest.is_empty() {
                (is_in, rest) = match rest {
                    [from, b'-', to, rest @ ..] => (is_in || (*from..=*to).contains(&byte), rest),
                    [one, rest @ ..] => (is_in || *one == byte, rest),
                    [] => break,
                };
            }
            (is_in != not).then_some(end + 1)
        }
        exactly => (exactly == byte).then_some(p + 1),
    }
}

/// Until when it may be looked through the rules. Whoever writes them could make that long.
#[derive(Debug, Clone, Default)]
struct Time {
    ends: Cell<Option<Instant>>,
    asked: Cell<u32>,
    ran_out: Cell<bool>,
}

impl Time {
    fn is_over(&self) -> bool {
        self.asked.set(self.asked.get().wrapping_add(1));
        let asks = self.asked.get().is_multiple_of(AT_ONCE);
        if asks && self.ends.get().is_some_and(|ends| Instant::now() > ends) {
            self.ran_out.set(true);
        }
        self.ran_out.get()
    }
}

/// What's hidden in the agent's folder.
#[derive(Debug, Clone, Default)]
pub struct Hidden {
    /// From around it, the weakest first: the rules, and where the agent's folder is from there.
    above: Vec<(Rules, String)>,
    /// Those of its own folders. The folder itself is the empty path.
    inside: HashMap<String, Rules>,
    rules: usize,
    /// Those from around it mean the folder itself, or one that it's in: git looks no further.
    is_all: bool,
    time: Time,
}

impl Hidden {
    pub fn under(above: Vec<(Rules, String)>) -> Hidden {
        Hidden {
            rules: above.iter().map(|(rules, _)| rules.0.len()).sum(),
            is_all: mean_the_folder(&above),
            above,
            ..Hidden::default()
        }
    }

    /// It's asked until then. After that all is hidden, and [`Self::ran_out`] says so.
    pub fn until(&self, ends: Instant) {
        self.time.ends.set(Some(ends));
    }

    pub fn is_all(&self) -> bool {
        self.is_all
    }

    pub fn ran_out(&self) -> bool {
        self.time.ran_out.get()
    }

    /// The folder `at` has these rules. False if that's more in all than we go through.
    pub fn add(&mut self, at: &str, rules: Rules) -> bool {
        self.rules += rules.0.len();
        self.inside.insert(at.to_owned(), rules);
        self.rules <= ALL_RULES
    }

    /// Whether `path` is hidden, if none of the folders it's in is.
    pub fn hides(&self, path: &str, is_folder: bool) -> bool {
        let name = path.rsplit('/').next().unwrap_or(path);
        if self.is_all || is_secret(name) {
            return true;
        }
        let mut folder = Some(path);
        while let Some(at) = folder.filter(|at| !at.is_empty()) {
            let (parent, from_there) = match at.rsplit_once('/') {
                Some((parent, _)) => (parent, &path[parent.len() + 1..]),
                None => ("", path),
            };
            let rules = self.inside.get(parent);
            if let Some(hidden) =
                rules.and_then(|rules| rules.say(from_there, is_folder, &self.time))
            {
                return hidden;
            }
            folder = Some(parent);
        }
        let mut above = self.above.iter().rev();
        let says = above.find_map(|(rules, at)| match at.as_str() {
            "" => rules.say(path, is_folder, &self.time),
            at => rules.say(&format!("{at}/{path}"), is_folder, &self.time),
        });
        says == Some(true)
    }

    /// Whether the file `path` is hidden, by itself or by a folder it's in.
    pub fn hides_file(&self, path: &str) -> bool {
        let folders = path.match_indices('/').map(|(end, _)| &path[..end]);
        folders.into_iter().any(|folder| self.hides(folder, true)) || self.hides(path, false)
    }
}

/// Whether the rules `above` hide the agent's folder, or one between it and the repository.
fn mean_the_folder(above: &[(Rules, String)]) -> bool {
    let mut on_the_way: Vec<_> = above
        .iter()
        .map(|(rules, at)| (rules, at.as_str()))
        .collect();
    // First the folder itself, and then one further up each time.
    while !on_the_way.is_empty() {
        on_the_way.retain(|(_, at)| !at.is_empty());
        let mut nearest = on_the_way.iter().rev();
        let says = nearest.find_map(|(rules, at)| rules.say(at, true, &Time::default()));
        if says == Some(true) {
            return true;
        }
        for (_, at) in &mut on_the_way {
            *at = at.rsplit_once('/').map_or("", |(further_up, _)| further_up);
        }
    }
    false
}

pub fn is_secret(name: &str) -> bool {
    let mut names = ENVIRONMENT.iter().chain(&KEYS).chain(&SECRETS);
    names.any(|secret| is_like(secret.as_bytes(), name.as_bytes(), true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hides(rules: &str, path: &str) -> bool {
        let mut hidden = Hidden::default();
        hidden.add("", Rules::read(rules.as_bytes()).unwrap());
        hidden.hides_file(path)
    }

    /// Each as `git check-ignore` says it.
    #[test]
    fn it_hides_what_git_does() {
        for (rules, path, is) in [
            ("*.log", "a/b.log", true),
            ("*.log\n!keep.log", "a/keep.log", false),
            ("/build", "build/a", true),
            ("/build", "src/build/a", false),
            ("build/", "src/build/a", true),
            ("build/", "build", false),
            ("a/b", "a/b/c", true),
            ("a/b", "x/a/b", false),
            ("**/b", "x/a/b", true),
            ("a/**", "a/b/c", true),
            ("a/**", "a", false),
            ("a/**/c", "a/c", true),
            ("a/**/c", "a/x/y/c", true),
            ("a?c", "abc", true),
            ("a?c", "a/c", false),
            ("a*c", "a/c", false),
            ("[a-c]x", "bx", true),
            ("[!a-c]x", "bx", false),
            ("# no\n\\#yes", "#yes", true),
            ("\\!yes", "!yes", true),
            ("a  ", "a", true),
            ("a\\ ", "a ", true),
            ("\u{feff}a", "a", true),
            ("a\\\\  ", "a\\", true),
            ("[!a-z]x", "Ax", true),
            ("caf?", "caf\u{e9}", true),
            // What's in a hidden folder can't be taken back.
            ("a/\n!a/b", "a/b", true),
            ("node_modules\n", "web/node_modules/x/y.js", true),
            ("", "src/settings.js", false),
        ] {
            assert_eq!(hides(rules, path), is, "{rules:?} {path}");
        }
    }

    #[test]
    fn a_folder_nearer_by_decides() {
        let mut hidden = Hidden::under(vec![(
            Rules::read(b"shop/dist\n*.tmp").unwrap(),
            "shop".into(),
        )]);
        hidden.add("web", Rules::read(b"!keep.tmp\n/out").unwrap());
        for (path, is) in [
            ("dist/a", true),
            ("web/a.tmp", true),
            ("web/deep/keep.tmp", false),
            ("keep.tmp", true),
            ("web/out/a", true),
            ("out/a", false),
        ] {
            assert_eq!(hidden.hides_file(path), is, "{path}");
        }
    }

    #[test]
    fn a_secret_is_hidden_whatever_the_rules_say() {
        for name in [
            ".env",
            ".ENV",
            ".env.example",
            "prod.env",
            "server.pem",
            "id_ed25519",
            "client_secret.json",
            "Passwords.txt",
            "Login.keychain-db",
            "_netrc",
            "KubeConfig.yaml",
        ] {
            let path = format!("config/{name}");
            assert!(hides("!*", &path), "{path}");
        }
        assert!(hides("", ".git/config") && hides("", "a/.GIT/x") && hides("", ".ssh/known"));
        assert!(!hides("", "src/environment.js"));
        // A rule in small letters hides one in capitals, and doesn't take it back.
        assert!(hides("build", "BUILD/x"));
        assert!(hides("*.log\n!a.log", "A.log"));
    }

    #[test]
    fn a_long_rule_takes_no_time() {
        let name = "a".repeat(200);
        let stars = "*a".repeat(190) + "b";
        assert!(!hides(&stars, &name));
        let deep = "a/".repeat(100) + "b";
        assert!(!hides(&("**/a/".repeat(11) + "c"), &deep));
        assert!(Rules::read("a\n".repeat(RULES + 1).as_bytes()).is_none());
    }

    /// Rules that git may read in another way than we do, or in one that we don't know.
    #[test]
    fn what_isnt_sure_isnt_read() {
        for rule in [
            "[a",
            "[]]x",
            "[[:alpha:]]x",
            "[a-]",
            "[z-a]",
            "[A-z]",
            "[a/b]",
            "[]",
            "a\\",
            "\\a",
            "a**",
            "[!A]",
            "![A]",
            "a\\/b",
            "a\tb",
            "caf\u{e9}",
            "a\0b",
        ] {
            assert!(Rules::read(rule.as_bytes()).is_none(), "{rule:?}");
            // Not in what's no rule.
            assert!(Rules::read(format!("# {rule}").as_bytes()).is_some());
        }
        assert!(Rules::read(b"![Pp]ackages\n[Bb]in/\r\n[A]").is_some());
        assert!(Rules::read(b"!a\r").is_none());
        assert!(Rules::read(b"\xff").is_none());
        assert!(Rules::read("a".repeat(RULE_BYTES + 1).as_bytes()).is_none());
        assert!(Rules::read("a/".repeat(PARTS + 1).as_bytes()).is_none());
        // Nor is one taken back whose name can be written in two ways.
        assert!(hides("*\n!caf*", "caf\u{e9}") && !hides("*\n!*", "caf\u{e9}"));
    }

    #[test]
    fn all_the_rules_together_and_the_time_have_an_end() {
        let many = Rules::read("a\n".repeat(RULES).as_bytes()).unwrap();
        let mut hidden = Hidden::default();
        for n in 0..ALL_RULES / RULES {
            assert!(hidden.add(&n.to_string(), many.clone()));
        }
        assert!(!hidden.add("one more", many.clone()));
        let mut hidden = Hidden::default();
        hidden.add("", many);
        assert!(!hidden.hides("b", false) && !hidden.ran_out());
        hidden.until(Instant::now());
        assert!(hidden.hides("b", false) && hidden.ran_out());
    }
}
