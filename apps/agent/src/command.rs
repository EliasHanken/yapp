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
mod tools;

use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use programs::{Effect, HERE, Known};
use read::{Part, Said, Word};
pub use tools::Use;

/// Where a command runs.
#[derive(Debug, Clone, Copy)]
pub struct Here<'a> {
    /// The agent's folder, with no link in its path.
    pub folder: &'a Path,
    /// Where the shell is, in that folder and with no link in it either. If it isn't known, only full
    /// paths count.
    pub at: Option<&'a Path>,
    /// Where it finds programs.
    pub path: Option<&'a OsStr>,
}

impl<'a> Here<'a> {
    /// What comes after a `cd` to the folder by its whole name, and that the shell is there by then.
    /// Claude Code likes to begin with one. Any other isn't known: a shell goes by the names on the way,
    /// `..` too, and not by where a link leads.
    fn after_a_cd(self, said: &[Said]) -> (Here<'a>, &[Said]) {
        let [Said::Run { words, into, .. }, rest @ ..] = said else {
            return (self, said);
        };
        let words: Vec<_> = words.iter().map(|word| given(word, None)).collect();
        let [Some(cd), Some(to)] = words.as_slice() else {
            return (self, said);
        };
        // In a pipe it moves no other part.
        let is_alone = into.is_empty() && !rest.first().is_some_and(Said::is_fed);
        if cd != "cd" || self.folder.to_str() != Some(to) || !is_alone {
            return (self, said);
        }
        let at = Some(self.folder);
        (Here { at, ..self }, rest)
    }

    /// The whole path of a `file` that a command names.
    fn whole(self, file: &str) -> Option<PathBuf> {
        match self.at {
            Some(at) => Some(at.join(file)),
            None => file.starts_with('/').then(|| file.into()),
        }
    }

    /// A `file` as its person finds it from the agent's folder, wherever the shell is.
    fn named(self, file: &str) -> String {
        let below = self.at.and_then(|at| at.strip_prefix(self.folder).ok());
        match below.filter(|below| !below.as_os_str().is_empty()) {
            Some(below) => below.join(file).display().to_string(),
            None => file.to_owned(),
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
    /// We know only a part of it: what it changes and deletes for certain, as above, and the `programs`
    /// it starts that we don't know. Of those that we know, `unclear` are the ones with which it does
    /// something that we can't tell.
    Partly {
        changes: Vec<String>,
        deletes: Vec<String>,
        programs: Vec<Program>,
        unclear: Vec<String>,
    },
    Unclear,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Program {
    /// By its name, or where it lies.
    Named(String),
    /// A file in the agent's folder, so the agent may have written it.
    InTheFolder(String),
    /// One that people build with, and what it's used for. The project's own files can have it do more.
    Tool { name: String, to: Use },
}

/// What `command` does.
pub fn does(command: &str, here: Here<'_>) -> Does {
    // A program that the agent put there could have the name of one that we know.
    let told = told(command, here).filter(|told| !told.is_hidden && !finds_its_own(here));
    let Some(told) = told else {
        return Does::Unclear;
    };
    if told.only_looks() {
        return Does::OnlyLooks;
    }
    let Teller {
        changes,
        deletes,
        programs,
        unclear,
        ..
    } = told;
    let names_files = !changes.is_empty() || !deletes.is_empty();
    match (programs.is_empty(), unclear.is_empty()) {
        (true, true) if names_files => Does::Changes { changes, deletes },
        (true, _) if !names_files => Does::Unclear,
        _ => Does::Partly {
            changes,
            deletes,
            programs,
            unclear,
        },
    }
}

/// Whether the shell could be elsewhere after `command` than it's now. A program can't move it, and only the shell
/// has a `cd`, or a function of its owner's.
pub fn may_move(command: &str, here: Here<'_>) -> bool {
    told(command, here).is_none_or(|told| told.may_move)
}

/// Nothing if it can't even be told what's started.
fn told<'a>(command: &str, here: Here<'a>) -> Option<Teller<'a>> {
    let said = read::read(command)?;
    let (then, said) = here.after_a_cd(&said);
    let mut told = Teller::new(then, said.iter().any(Said::has_a_pipe));
    told.may_move = then.at != here.at;
    told.all(said, None)?;
    told.sums_up();
    Some(told)
}

/// Whether the shell looks for programs where the agent can write.
fn finds_its_own(here: Here<'_>) -> bool {
    let Some(path) = here.path else { return true };
    let mut its_own = vec![here.folder.to_owned(), std::env::temp_dir()];
    its_own.extend(["/tmp", "/var/tmp", "/var/folders"].map(PathBuf::from));
    let links: Vec<_> = its_own.iter().filter_map(|one| real(one)).collect();
    its_own.extend(links);
    let is_its_own = |place: &Path| its_own.iter().any(|one| place.starts_with(one));
    std::env::split_paths(path).any(|place| {
        !place.is_absolute()
            || is_its_own(&place)
            || real(&place).is_none_or(|real| is_its_own(&real))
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
    /// The programs that we know, and what's done with them isn't clear.
    unclear: Vec<String>,
    /// The others that we know.
    clear: Vec<String>,
    /// It starts something that can't be named for certain.
    is_hidden: bool,
    /// The shell could be elsewhere after it.
    may_move: bool,
    /// Parts of it run at once.
    has_a_pipe: bool,
    /// And one of those changes what the names in another mean.
    is_mixed: bool,
    /// What the parts so far do.
    so_far: Beside,
    /// How many parts there are, how many of them certainly only look, and how many could change
    /// something.
    runs: usize,
    looks: usize,
    changers: usize,
}

/// What a part of a command does to the others.
#[derive(Debug, Clone, Copy, Default)]
struct Beside {
    /// It names a file.
    names: bool,
    /// After it any name can lead elsewhere than it does now. One that's moved can be a link, or have
    /// some in it. A new file or folder leads nowhere else.
    leads_away: bool,
    /// Something is gone. That can have been a link that other names go over.
    removes: bool,
    /// It's certain that it only looks.
    looks: bool,
}

impl<'a> Teller<'a> {
    fn new(here: Here<'a>, has_a_pipe: bool) -> Teller<'a> {
        Teller {
            here,
            has_a_pipe,
            is_mixed: false,
            changes: Vec::new(),
            deletes: Vec::new(),
            programs: Vec::new(),
            unclear: Vec::new(),
            clear: Vec::new(),
            is_hidden: false,
            may_move: false,
            so_far: Beside::default(),
            runs: 0,
            looks: 0,
            changers: 0,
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
                    let mut part = self.one(&words, *fed)?;
                    let mut looks = part.looks;
                    let program = words.first()?.as_deref()?;
                    for file in into {
                        part.names = true;
                        looks = false;
                        let file = given(file, round).filter(|file| self.is_inside(file));
                        self.does(program, Effect::Changes, file.map(|file| vec![file]));
                    }
                    self.looks += usize::from(looks);
                    self.changers += usize::from(!looks);
                    self.comes_after(part);
                }
                Said::Each { name, of, all, .. } => {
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
    fn one(&mut self, words: &[Option<String>], fed: bool) -> Option<Beside> {
        let (program, rest) = words.split_first()?;
        let program = program.as_deref()?;
        let rest: Option<Vec<String>> = rest.iter().cloned().collect();
        let known = programs::known(program);
        let Some(known) = known.filter(|known| known.is_that(rest.as_deref())) else {
            let is_one = !read::is_of_the_shell(program) && !program.is_empty();
            // A `-` alone has zsh run what comes after it.
            (is_one && !program.starts_with('-')).then_some(())?;
            self.may_move |= !program.contains('/') && !self.is_on_the_path(program);
            match self.starts(program, rest.as_deref()) {
                Some(program) if self.programs.contains(&program) => {}
                Some(program) => self.programs.push(program),
                None => self.is_hidden = true,
            }
            return Some(Beside {
                names: false,
                leads_away: true,
                removes: false,
                looks: false,
            });
        };
        let leads_away = known.leads_away(rest.as_deref());
        let files = rest.and_then(|rest| self.files(known, &rest, fed));
        let changes = known.does != Effect::Looks;
        let part = Beside {
            // For who looks, the folder itself stays where it is.
            names: files
                .as_ref()
                .is_none_or(|files| changes || files.iter().any(|file| file != HERE)),
            looks: files.is_some() && !changes,
            leads_away,
            removes: known.does == Effect::Deletes,
        };
        self.does(program, known.does, files.map(|files| known.changed(files)));
        Some(part)
    }

    /// What `program` does to these `files`. Nothing if that isn't clear.
    fn does(&mut self, program: &str, does: Effect, files: Option<Vec<String>>) {
        let list = match does {
            _ if files.is_none() => return note(&mut self.unclear, program.to_owned()),
            Effect::Looks => &mut Vec::new(),
            Effect::Changes => &mut self.changes,
            Effect::Deletes => &mut self.deletes,
        };
        for file in files.iter().flatten() {
            note(list, self.here.named(file));
        }
        note(&mut self.clear, program.to_owned());
    }

    /// In a pipe a part that has names lead elsewhere can come first, wherever it stands. Then nothing
    /// is known of the names in the others.
    fn comes_after(&mut self, part: Beside) {
        let before = self.so_far;
        let is_late = part.names && (before.leads_away || before.removes);
        let is_early = before.names && (part.leads_away || part.removes);
        self.is_mixed |= self.has_a_pipe && (is_late || is_early);
        self.so_far = Beside {
            names: before.names || part.names,
            leads_away: before.leads_away || part.leads_away,
            removes: before.removes || part.removes,
            looks: before.looks || part.looks,
        };
    }

    /// What's known in the end.
    fn sums_up(&mut self) {
        if self.is_mixed {
            self.changes.clear();
            self.deletes.clear();
            for program in std::mem::take(&mut self.clear) {
                note(&mut self.unclear, program);
            }
        }
        // By the time of a push another part may have put a folder where the name of a remote was.
        if self.has_a_pipe && self.changers > 1 {
            for program in &mut self.programs {
                if let Program::Tool {
                    name,
                    to: Use::Sends { .. },
                } = program
                {
                    *program = Program::Named(std::mem::take(name));
                }
            }
        }
    }

    /// By what's known of every part of it, and not by what's missing.
    fn only_looks(&self) -> bool {
        let all = self.runs > 0 && self.looks == self.runs && !self.is_mixed;
        all && self.programs.is_empty() && self.unclear.is_empty()
    }

    fn is_on_the_path(&self, program: &str) -> bool {
        let mut places = self.here.path.into_iter().flat_map(std::env::split_paths);
        places.any(|place| place.join(program).is_file())
    }

    /// All files that `known` is about with these `words`, if each is in the folder.
    fn files(&self, known: Known, words: &[String], fed: bool) -> Option<Vec<String>> {
        let files = known.files(words, fed)?;
        let all_inside = files.iter().all(|file| self.is_inside(file));
        let looks = known.does == Effect::Looks;
        let ends = !looks || files.iter().all(|file| self.ends(file));
        // What's in a folder isn't looked at here, and it can lead out.
        let fits = !known.is_for_two() || files.iter().all(|file| !self.is_a_folder(file));
        let fits = fits && (!known.copies() || self.is_a_plain_copy(words, &files));
        (all_inside && ends && fits && (looks || !files.is_empty())).then_some(files)
    }

    /// Whether nothing waits where it copies to that leads out. What goes into a folder has its own name
    /// there, and that can be a link's.
    fn is_a_plain_copy(&self, words: &[String], files: &[String]) -> bool {
        let Some((to, from)) = files.split_last().filter(|(to, _)| self.is_a_folder(to)) else {
            return true;
        };
        let is_inside = |file: &String| {
            let name = Path::new(file).file_name().and_then(OsStr::to_str);
            name.is_some_and(|name| self.is_inside(&format!("{to}/{name}")))
        };
        !programs::takes_folders(words) && from.iter().all(is_inside)
    }

    /// Where `file` leads by the time that this part runs. Nothing if that isn't sure.
    fn leads(&self, file: &str) -> Option<PathBuf> {
        let whole = self.here.whole(file)?;
        let real = real(&whole)?;
        if file == HERE {
            return Some(real);
        }
        // Without a link on its way, and no `..`, it hangs on nothing that's gone.
        let is_sure = !self.so_far.removes || real == whole;
        (is_sure && !self.so_far.leads_away).then_some(real)
    }

    fn is_inside(&self, file: &str) -> bool {
        self.leads(file)
            .is_some_and(|real| real.starts_with(self.here.folder))
    }

    fn is_a_folder(&self, file: &str) -> bool {
        self.here.whole(file).is_none_or(|file| file.is_dir())
    }

    /// Whether reading `file` is over soon. A pipe waits for somebody who writes.
    fn ends(&self, file: &str) -> bool {
        match self.here.whole(file).map(std::fs::metadata) {
            Some(Ok(file)) => file.is_dir() || file.is_file() && file.len() <= READ,
            Some(Err(why)) => why.kind() == ErrorKind::NotFound,
            None => false,
        }
    }

    /// Nothing if it can't be named for certain.
    fn starts(&self, program: &str, words: Option<&[String]>) -> Option<Program> {
        if !program.contains('/') {
            // Which project it's about is known only by where the shell is.
            let words = words.filter(|_| self.here.at.is_some());
            let told = words.and_then(|words| tools::is_for(program, words, self));
            if let Some(to) = told {
                let name = program.to_owned();
                return Some(Program::Tool { name, to });
            }
            return Some(Program::Named(program.to_owned()));
        }
        let real = self.leads(program)?;
        if real.starts_with(self.here.folder) {
            return Some(Program::InTheFolder(self.here.named(program)));
        }
        let app = app(Path::new(program)).unwrap_or(program);
        Some(Program::Named(app.to_owned()))
    }
}

impl tools::Place for Teller<'_> {
    fn has(&self, file: &str) -> bool {
        self.is_inside(file)
    }

    fn is_no_folder(&self, name: &str) -> bool {
        let Some(at) = self.here.at.filter(|_| self.changers == 0) else {
            return false;
        };
        let is_free = |file: PathBuf| match file.symlink_metadata() {
            Ok(_) => false,
            Err(why) => why.kind() == ErrorKind::NotFound,
        };
        let names = [
            name.to_owned(),
            format!("{name}.git"),
            format!("{name}.bundle"),
        ];
        at.ancestors()
            .all(|place| names.iter().all(|name| is_free(place.join(name))))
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

/// Where `file` leads, with links followed. One that isn't there counts by where it would be. Nothing
/// if we can't look: that it isn't there is said by one answer alone.
fn real(file: &Path) -> Option<PathBuf> {
    let mut above = file
        .ancestors()
        .map(|above| (above, above.symlink_metadata()));
    let (there, looked) = above
        .find(|(_, looked)| !matches!(looked, Err(why) if why.kind() == ErrorKind::NotFound))?;
    looked.ok()?;
    let more = file.strip_prefix(there).ok()?;
    let is_plain = more
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    is_plain.then_some(there.canonicalize().ok()?.join(more))
}

fn note(list: &mut Vec<String>, file: String) {
    if !list.contains(&file) {
        list.push(file);
    }
}

/// `word` as a program gets it. Nothing if we don't know what a variable in it says.
fn given(word: &Word, round: Round<'_>) -> Option<String> {
    let parts = word.0.iter().map(|part| match part {
        Part::Text(text) => Some(text.as_str()),
        Part::Named(name) => round.filter(|(of, _)| of == name).map(|(_, value)| value),
    });
    parts.collect()
}
