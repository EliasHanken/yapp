//! The few programs that we know, with the options that change nothing about what's said of them.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    Looks,
    Changes,
    Deletes,
}

/// The folder that the shell is in.
pub const HERE: &str = ".";

/// What comes after a program's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Takes {
    /// Any words, and none of them is a file.
    Words,
    /// Options and files.
    Files,
    /// The same, and only the last file is changed.
    FilesAndWhereTo,
    /// Options and two files, which it compares.
    TwoFiles,
    /// Options, what's looked for, and files.
    APatternAndFiles,
    /// `-i`, one script that only puts words in the place of others, and files.
    OneReplacement,
    /// A question about one file or one text, up to a `]` if it began with `[`.
    ATest { closed: bool },
}

#[derive(Debug, Clone, Copy)]
pub struct Known {
    pub does: Effect,
    takes: Takes,
    /// Options of one letter.
    plain: &'static str,
    /// Those that a number or a text comes after.
    valued: &'static str,
    /// Without a file it reads what comes in.
    reads: bool,
    /// Whether it can move a link, or copy one as it is.
    moves_links: MovesLinks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MovesLinks {
    Never,
    /// If it takes a folder whole.
    WithFolders,
    Always,
}

/// One that isn't here isn't known, and `sed` only as in [`Takes::OneReplacement`]. Left out on purpose: `find`, `sort`, `awk` and `git`, which
/// can write or start programs by an option, `uniq`, whose second file is written, and `shasum`, which
/// reads what a list names. And the options that follow links or never end: also `cp -r`, which follows
/// those inside a folder on a Mac, `diff -r`, and `diff -l`, which starts another program.
pub fn known(program: &str) -> Option<Known> {
    use Effect::{Changes, Deletes, Looks};
    use Takes::{APatternAndFiles, ATest, Files, FilesAndWhereTo, OneReplacement, TwoFiles, Words};
    let (does, takes, plain, valued) = match program {
        "echo" | "true" | "pwd" | "basename" | "dirname" => (Looks, Words, "", ""),
        "ls" => (Looks, Files, "laAhtrS1FpRdGign", ""),
        "cat" => (Looks, Files, "nbsetuv", ""),
        "head" | "tail" => (Looks, Files, "qv", "nc"),
        "wc" => (Looks, Files, "lwcm", ""),
        "cksum" => (Looks, Files, "", ""),
        "du" => (Looks, Files, "ahkmsc", "d"),
        "cmp" => (Looks, TwoFiles, "bls", ""),
        "diff" => (Looks, TwoFiles, "abBciqstuwy", "UC"),
        "comm" => (Looks, TwoFiles, "123", ""),
        // In Claude Code's shell it may be a `grep` of its own, `ugrep`. In both these say the same.
        "grep" => (Looks, APatternAndFiles, "inrlLcvwEFhHoqsx", "ABCme"),
        "test" => (Looks, ATest { closed: false }, "", ""),
        "[" => (Looks, ATest { closed: true }, "", ""),
        "mkdir" => (Changes, Files, "pv", ""),
        "touch" => (Changes, Files, "", ""),
        "cp" => (Changes, FilesAndWhereTo, "Rpanvf", ""),
        "mv" => (Changes, Files, "nvf", ""),
        "rm" => (Deletes, Files, "rRfv", ""),
        "sed" => (Changes, OneReplacement, "", ""),
        _ => return None,
    };
    Some(Known {
        does,
        takes,
        plain,
        valued,
        reads: matches!(program, "cat" | "head" | "tail" | "wc" | "cksum"),
        moves_links: match program {
            "mv" => MovesLinks::Always,
            "cp" => MovesLinks::WithFolders,
            _ => MovesLinks::Never,
        },
    })
}

impl Known {
    /// The files among `words`. Nothing if one of them isn't understood, or if it reads what comes in and
    /// isn't `fed`: then it could wait for ever.
    pub fn files(&self, words: &[String], fed: bool) -> Option<Vec<String>> {
        match self.takes {
            // Some shells make other signs of those with a `\`.
            Takes::Words => (!words.iter().any(|word| word.contains('\\'))).then(Vec::new),
            Takes::ATest { closed } => tested(words, closed),
            Takes::Files | Takes::FilesAndWhereTo => {
                let mut files = self.operands(words)?.files;
                if files.is_empty() && self.does == Effect::Looks && !self.reads {
                    files.push(HERE.to_owned());
                }
                (!files.is_empty() || fed || !self.reads).then_some(files)
            }
            Takes::TwoFiles => {
                let files = self.operands(words)?.files;
                (files.len() == 2).then_some(files)
            }
            Takes::OneReplacement => {
                let files = replaced(words)?;
                let are_files = |file: &String| !file.is_empty() && !file.starts_with('-');
                (!files.is_empty() && files.iter().all(are_files)).then(|| files.to_vec())
            }
            Takes::APatternAndFiles => {
                let mut given = self.operands(words)?;
                if !given.has_pattern {
                    (!given.files.is_empty()).then(|| given.files.remove(0))?;
                }
                // Without a file `-r` is about the whole folder, or about nothing.
                let some = !given.files.is_empty() || fed && !given.goes_down;
                some.then_some(given.files)
            }
        }
    }

    /// The last of its files can be a folder that the others go into.
    pub fn copies(&self) -> bool {
        self.takes == Takes::FilesAndWhereTo
    }

    /// Whether it's the one that we know with these `words`. Any other script of `sed` can write files
    /// and start programs.
    pub fn is_that(&self, words: Option<&[String]>) -> bool {
        self.takes != Takes::OneReplacement || words.and_then(replaced).is_some()
    }

    pub fn is_for_two(&self) -> bool {
        self.takes == Takes::TwoFiles
    }

    /// Whether a name could lead elsewhere once it ran with these `words`, if they're known.
    pub fn leads_away(&self, words: Option<&[String]>) -> bool {
        match self.moves_links {
            MovesLinks::Never => false,
            MovesLinks::Always => true,
            MovesLinks::WithFolders => words.is_none_or(takes_folders),
        }
    }

    /// Those of its `files` that it changes.
    pub fn changed(&self, mut files: Vec<String>) -> Vec<String> {
        match self.takes {
            Takes::FilesAndWhereTo => files.split_off(files.len().saturating_sub(1)),
            _ => files,
        }
    }

    /// Options, then the rest. An option after that is one for some programs, and a file for others.
    fn operands(&self, words: &[String]) -> Option<Given> {
        let mut given = Given::default();
        let mut words = words.iter();
        while let Some(word) = words.next() {
            let Some(options) = word.strip_prefix('-').filter(|_| given.files.is_empty()) else {
                // With a `+` some take it for the line to begin at.
                let is_a_file = !word.starts_with(['-', '+']);
                let is_there = !word.is_empty() || self.takes == Takes::APatternAndFiles;
                (is_a_file && is_there).then_some(())?;
                given.files.push(word.clone());
                continue;
            };
            // `head -20`.
            if self.valued.contains('n') && is_a_number(options) {
                continue;
            }
            // One alone is what comes in, and two begin another kind of option.
            (!options.is_empty()).then_some(())?;
            let at = options.find(|c| !self.plain.contains(c));
            given.goes_down |= options[..at.unwrap_or(options.len())].contains('r');
            let Some(at) = at else { continue };
            let (option, value) = options[at..].split_at_checked(1)?;
            self.valued.contains(option).then_some(())?;
            let value = match value {
                "" => words.next()?,
                value => value,
            };
            match option {
                "e" => given.has_pattern = true,
                _ => is_a_number(value.trim_start_matches('+')).then_some(())?,
            }
        }
        Some(given)
    }
}

/// The files in which `sed` replaces something. On a Mac an empty word has to come after `-i`, and
/// elsewhere none may: there it would be the script.
fn replaced(words: &[String]) -> Option<&[String]> {
    let (script, files) = match words {
        [i, none, script, files @ ..] if cfg!(target_os = "macos") => {
            (i == "-i" && none.is_empty()).then_some((script, files))
        }
        [i, script, files @ ..] if !cfg!(target_os = "macos") => {
            (i == "-i").then_some((script, files))
        }
        _ => None,
    }?;
    // `s/this/that/`, and nothing after it but how often.
    let mut parts = vec![String::new()];
    let mut signs = script.strip_prefix("s/")?.chars();
    while let Some(c) = signs.next() {
        match c {
            '/' => parts.push(String::new()),
            '\n' => return None,
            '\\' => {
                let next = signs.next().filter(|c| *c != '\n')?;
                parts.last_mut()?.extend([c, next]);
            }
            // In here a `/` may end nothing.
            '[' if parts.len() == 1 => return None,
            c => parts.last_mut()?.push(c),
        }
    }
    let is_how_often = |flags: &str| flags.chars().all(|c| c == 'g' || c.is_ascii_digit());
    matches!(parts.as_slice(), [_, _, flags] if is_how_often(flags)).then_some(files)
}

/// Whether `cp` copies folders whole with these `words`, and the links in them as links.
pub fn takes_folders(words: &[String]) -> bool {
    let mut options = words.iter().filter(|word| word.starts_with('-'));
    options.any(|word| word.contains(['R', 'a']))
}

/// What a program was given.
#[derive(Default)]
struct Given {
    files: Vec<String>,
    /// What's looked for came with `-e`.
    has_pattern: bool,
    /// With `-r`.
    goes_down: bool,
}

fn is_a_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

fn tested(words: &[String], closed: bool) -> Option<Vec<String>> {
    let words = match (closed, words.split_last()) {
        (true, Some((last, words))) if last == "]" => words,
        (true, _) => return None,
        (false, _) => words,
    };
    let words: Vec<_> = words.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["-e" | "-f" | "-d" | "-s" | "-r" | "-w" | "-x" | "-L", file] => {
            Some(vec![(*file).to_owned()])
        }
        ["-n" | "-z", _] => Some(Vec::new()),
        _ => None,
    }
}
