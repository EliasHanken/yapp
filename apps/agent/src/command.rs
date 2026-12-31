//! What a command does, as far as we can tell it for certain, for somebody who doesn't code. **The AI
//! wrote it, so what isn't understood to the last sign isn't told as known.**
//!
//! It's no shell. Of the shell's language it knows what `bash` and `zsh` both read the same way
//! ([`read`]), and of programs a few, with the options that keep them to what's said here
//! ([`programs`]). A path counts by where its links lead at that moment.

mod programs;
mod read;
#[cfg(all(test, unix))]
mod tests;

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use programs::{Effect, Known};
use read::{Part, Said, Word};

/// Where a command runs.
#[derive(Debug, Clone, Copy)]
pub struct Here<'a> {
    /// The agent's folder, with no link in its path.
    pub folder: &'a Path,
    /// Where the shell is, with no link in it either.
    pub at: &'a Path,
    /// Where it finds programs.
    pub path: Option<&'a OsStr>,
}

impl Here<'_> {
    /// What comes after a `cd` to the folder that the shell is in, by its whole name. Claude Code likes
    /// to begin with one. Any other isn't known: a shell goes by the names on the way, `..` too, and
    /// not by where a link leads.
    fn stays<'a>(&self, said: &'a [Said]) -> &'a [Said] {
        match said {
            [Said::Run { words, into, .. }, rest @ ..] if into.is_empty() => {
                let words: Vec<_> = words.iter().map(|word| given(word, None)).collect();
                let is_here = |to: &str| self.at == self.folder && Some(to) == self.at.to_str();
                match words.as_slice() {
                    [Some(cd), Some(to)] if cd == "cd" && is_here(to) => rest,
                    _ => said,
                }
            }
            _ => said,
        }
    }
}

/// What it does. The same facts can go to the app one day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Does {
    /// It looks at files in the folder, and changes none.
    OnlyLooks,
    /// All that it makes, changes, moves or deletes there, by the names it says.
    Changes {
        changes: Vec<String>,
        deletes: Vec<String>,
    },
    /// It starts programs that we don't know. `more` if it does something else than look, too.
    Starts {
        programs: Vec<Program>,
        more: bool,
    },
    Unclear,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Program {
    /// By its name, or where it lies.
    Named(String),
    /// A file in the agent's folder, so the agent may have written it.
    InTheFolder(String),
}

/// What `command` does.
pub fn does(command: &str, here: Here<'_>) -> Does {
    // A program in the folder could have the name of one that we know.
    let is_clear = here.at.starts_with(here.folder) && !finds_its_own(here);
    let said = read::read(command).filter(|_| is_clear);
    let mut told = Teller::new(here);
    if said
        .and_then(|said| told.all(here.stays(&said), None))
        .is_none()
    {
        return Does::Unclear;
    }
    let Teller {
        changes,
        deletes,
        programs,
        unclear,
        ..
    } = told;
    let writes = !changes.is_empty() || !deletes.is_empty();
    match (programs.is_empty(), unclear) {
        (false, _) => Does::Starts {
            programs,
            more: writes || unclear == Some(Effect::Changes),
        },
        (true, Some(_)) => Does::Unclear,
        (true, None) if writes => Does::Changes { changes, deletes },
        (true, None) => Does::OnlyLooks,
    }
}

/// Whether the shell looks for programs where the agent writes.
fn finds_its_own(here: Here<'_>) -> bool {
    let Some(path) = here.path else { return true };
    std::env::split_paths(path).any(|place| {
        let real = place.canonicalize().unwrap_or_else(|_| place.clone());
        !place.is_absolute() || real.starts_with(here.folder)
    })
}

/// The name of a loop, and what it stands for this time round.
type Round<'a> = Option<(&'a str, &'a str)>;
/// So many commands at most, each time round a loop counted.
const RUNS: usize = 200;
/// The most of one file that's read unasked.
const READ: u64 = 16 << 20;

struct Teller<'a> {
    here: Here<'a>,
    changes: Vec<String>,
    deletes: Vec<String>,
    programs: Vec<Program>,
    /// Something with a program that we know isn't clear: one that looks, or one that changes.
    unclear: Option<Effect>,
    runs: usize,
}

impl<'a> Teller<'a> {
    fn new(here: Here<'a>) -> Teller<'a> {
        Teller {
            here,
            changes: Vec::new(),
            deletes: Vec::new(),
            programs: Vec::new(),
            unclear: None,
            runs: 0,
        }
    }

    /// Nothing if it can't even be told what's started.
    fn all(&mut self, said: &[Said], round: Round<'_>) -> Option<()> {
        for said in said {
            match said {
                Said::Run { words, into, fed } => {
                    self.runs += 1;
                    (self.runs <= RUNS).then_some(())?;
                    let words: Vec<_> = words.iter().map(|word| given(word, round)).collect();
                    self.one(&words, *fed)?;
                    for file in into {
                        match given(file, round).filter(|file| self.is_inside(file)) {
                            Some(file) => note(&mut self.changes, &file),
                            None => self.isnt_clear(Effect::Changes),
                        }
                    }
                }
                Said::Each { name, of, all } => {
                    // Not one in another: two names would be to be kept apart.
                    round.is_none().then_some(())?;
                    for word in of {
                        self.all(all, Some((name, &given(word, None)?)))?;
                    }
                }
            }
        }
        Some(())
    }

    /// One program with its `words`, which may be `fed` with what the one before says.
    fn one(&mut self, words: &[Option<String>], fed: bool) -> Option<()> {
        let (program, rest) = words.split_first()?;
        let program = program.as_deref()?;
        let rest: Option<Vec<String>> = rest.iter().cloned().collect();
        let Some(known) = programs::known(program) else {
            let program = self.starts(program)?;
            if !self.programs.contains(&program) {
                self.programs.push(program);
            }
            return Some(());
        };
        let files = rest.and_then(|rest| self.files(known, &rest, fed));
        let list = match (files, known.does) {
            (None, does) => {
                self.isnt_clear(does);
                return Some(());
            }
            (Some(_), Effect::Looks) => return Some(()),
            (Some(files), Effect::Changes) => (files, &mut self.changes),
            (Some(files), Effect::Deletes) => (files, &mut self.deletes),
        };
        list.0.iter().for_each(|file| note(list.1, file));
        Some(())
    }

    /// The files that `known` is about with these `words`, if each is in the folder.
    fn files(&self, known: Known, words: &[String], fed: bool) -> Option<Vec<String>> {
        let files = known.files(words, fed)?;
        let all_inside = files.iter().all(|file| self.is_inside(file));
        let looks = known.does == Effect::Looks;
        let ends = !looks || files.iter().all(|file| self.ends(file));
        (all_inside && ends && (looks || !files.is_empty())).then(|| known.changed(files))
    }

    fn isnt_clear(&mut self, does: Effect) {
        let does = match does {
            Effect::Looks => self.unclear.unwrap_or(Effect::Looks),
            Effect::Changes | Effect::Deletes => Effect::Changes,
        };
        self.unclear = Some(does);
    }

    /// Whether `file` is in the folder. One that isn't there yet counts by where it would be.
    fn is_inside(&self, file: &str) -> bool {
        let file = self.here.at.join(file);
        let real = match std::fs::symlink_metadata(&file) {
            Ok(_) => file.canonicalize().ok(),
            Err(_) => would_be(&file),
        };
        real.is_some_and(|real| real.starts_with(self.here.folder))
    }

    /// Whether reading `file` is over soon. A pipe waits for somebody who writes.
    fn ends(&self, file: &str) -> bool {
        match std::fs::metadata(self.here.at.join(file)) {
            Ok(file) => file.is_dir() || file.is_file() && file.len() <= READ,
            Err(_) => true,
        }
    }

    /// Nothing for a word of the shell's own.
    fn starts(&self, program: &str) -> Option<Program> {
        if read::is_of_the_shell(program) || program.is_empty() {
            return None;
        }
        if !program.contains('/') {
            return Some(Program::Named(program.to_owned()));
        }
        let file = self.here.at.join(program);
        let real = file.canonicalize().unwrap_or(file);
        if real.starts_with(self.here.folder) {
            return Some(Program::InTheFolder(program.to_owned()));
        }
        let app = app(Path::new(program)).unwrap_or(program);
        Some(Program::Named(app.to_owned()))
    }
}

/// The name of an app. No agent writes where they are, so it's the app's own.
fn app(program: &Path) -> Option<&str> {
    let apps = ["/Applications", "/System/Applications"];
    let inside = apps
        .iter()
        .find_map(|apps| program.strip_prefix(apps).ok())?;
    let mut parts = inside.components();
    let is_plain = parts
        .clone()
        .all(|part| matches!(part, Component::Normal(_)));
    parts
        .find_map(|part| part.as_os_str().to_str()?.strip_suffix(".app"))
        .filter(|_| is_plain)
}

/// Where a `file` that isn't there would be.
fn would_be(file: &Path) -> Option<PathBuf> {
    let there = file
        .ancestors()
        .find(|above| above.symlink_metadata().is_ok())?;
    let more = file.strip_prefix(there).ok()?;
    let is_plain = more
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    is_plain.then_some(there.canonicalize().ok()?.join(more))
}

fn note(list: &mut Vec<String>, file: &str) {
    if !list.iter().any(|one| one == file) {
        list.push(file.to_owned());
    }
}

/// `word` as a program gets it. Nothing if we don't know what a variable in it says, or if that could
/// make more words of it than one.
fn given(word: &Word, round: Round<'_>) -> Option<String> {
    let value = |name: &str| round.filter(|(of, _)| *of == name).map(|(_, value)| value);
    let parts = word.0.iter().map(|part| match part {
        Part::Text(text) => Some(text.as_str()),
        Part::Named { name, quoted: true } => value(name),
        Part::Named {
            name,
            quoted: false,
        } => value(name).filter(|value| read::is_plain(value)),
    });
    parts.collect()
}
