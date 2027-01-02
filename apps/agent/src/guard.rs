//! Whether a step of the AI may go on. Claude Code's hook asks before each. We say no or
//! nothing: never yes, which would go around Claude Code's own question to its person.

use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};

use crate::abilities;
use crate::claude::Version;
use crate::deletes::{self, Deletes};
use crate::folder::{
    self, Gits, New, TooLong, TopGit, bans_below, in_a_line, is_a_note, is_called, is_within,
    no_settings_of_its_own, top_git,
};
use crate::level::Level;
use crate::look;
use crate::notes;
use crate::outside;
use crate::settings::{
    ASKED_ABOUT, AUTO, BACKGROUND, HOOK, ITS_COMMAND, MODE, NO_FILES, NO_FOLDERS, OURS, OUTSIDE,
    is_listed, may_steer, ours,
};

/// How long the look for a new `.git` may take. Claude Code waits twice as long for us, and then
/// refuses the step without a word why.
const LOOKS: Duration = Duration::from_secs(5);
/// Before an order nobody waits like that, and what was read once is read faster the next time.
const LOOKS_FIRST: Duration = Duration::from_secs(20);

/// What the guard knows of the console it's in.
#[derive(Debug, Clone)]
pub struct Guard {
    /// What Claude Code's hook says to be known, and nobody else can.
    pub secret: String,
    /// By its real path.
    pub folder: PathBuf,
    pub home: PathBuf,
    /// Something was wrong from the start, in words for whoever sits there: nothing runs.
    pub wrong: Option<String>,
    /// Which Claude Code it is, once it said so.
    pub version: Option<Version>,
    /// What git could take for its own when the console was started, and the names that are never
    /// written. A command can bring in more, such as in a folder that it moves here as a whole.
    pub gits: Option<Gits>,
    /// Tools of ours that it has besides [`OURS`].
    pub more: &'static [&'static str],
    /// We started it ourselves, over ACP.
    pub connected: bool,
    /// It's a [`Level::Builder`](crate::level::Level) whose walls were tried here.
    pub builds: bool,
    /// The project's own `.git` at the start. It counts for a Builder, whose commands may write there.
    pub top_git: TopGit,
    /// What else a Builder's file tools are kept from.
    pub apart: Apart,
    pub rests: Rests,
    /// Its person started it at the computer for Auto.
    pub auto: Option<Auto>,
}

/// What was there when the last job was over. What came since is its person's, and what's in here and isn't
/// in [`Guard::gits`] is the agent's.
#[derive(Debug, Clone, Default)]
pub struct Rests(Option<Gits>);

impl Rests {
    /// Nothing ran yet.
    pub fn with(gits: &Gits) -> Rests {
        Rests(Some(gits.clone()))
    }
}

/// Why nothing runs, in words for its person, and what the channel hears.
pub type Shut = (String, &'static str);

/// Paths in the folder that its own settings and notes name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Apart {
    /// Git goes by these ([`crate::look::goes_by`]), so nobody writes them but its person.
    pub steers: Vec<PathBuf>,
    /// The notes take these in ([`crate::notes::taken_in`]), so its person is asked.
    pub notes: Vec<PathBuf>,
    /// Notes further down that are known. They take in others as well.
    pub below: Vec<PathBuf>,
}

impl Apart {
    /// As it is in `folder` now, with the notes `below`.
    pub fn of(folder: &Path, below: Vec<PathBuf>) -> Apart {
        Apart {
            steers: look::goes_by(folder).places,
            notes: notes::taken_in(folder, &below),
            below,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Auto {
    /// The Claude Code whose walls were tried.
    pub tried: Version,
    /// The owner's list.
    pub runs: Vec<String>,
    /// When the console was started, if that's known.
    pub since: Option<SystemTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Claude Code decides, with its settings and its person.
    GoesOn,
    /// Claude Code asks its person, also in Auto.
    Ask,
    /// The same, as it deletes this.
    AskToDelete(Deletes),
    /// The step is refused, and why.
    No(String),
    /// Refused as every step is by now, until the person does something: why, and what the
    /// channel hears.
    Shut(String, &'static str),
    /// It's refused, and the turn ends with it.
    End(String),
    /// It wasn't the hook that asked.
    NotTheHook,
}

/// What the hook tells of a step.
struct Step<'a> {
    event: &'a str,
    tool: &'a str,
    mode: &'a str,
    /// The folder the console is in.
    cwd: &'a str,
}

impl Guard {
    /// What the AI runs in, for its person. An agent that we started has no console.
    fn runs_in(&self) -> &'static str {
        match self.connected {
            true => "program",
            false => "console",
        }
    }

    /// Look at the step that `asked` tells of. What's missing or unknown is a no.
    pub fn look(&self, asked: &Value) -> Verdict {
        let word = |name: &str| asked[name].as_str().unwrap_or_default();
        if !self.is_the_hook(asked) {
            return Verdict::NotTheHook;
        }
        let step = Step {
            event: word("event"),
            tool: word("tool"),
            mode: word("mode"),
            cwd: word("cwd"),
        };
        match self.why_not(&step) {
            Some(verdict) => verdict,
            None => Verdict::GoesOn,
        }
    }

    /// Whether Claude Code's own hook says this, and not the AI.
    pub fn is_the_hook(&self, asked: &Value) -> bool {
        !self.secret.is_empty() && asked["secret"] == *self.secret
    }

    /// Why this console does nothing at all, if that's so.
    pub fn wrong_from_the_start(&self) -> Option<String> {
        if let Some(wrong) = &self.wrong {
            return Some(wrong.clone());
        }
        match self.version.map(Version::check) {
            Some(Ok(())) => self.is_another(),
            Some(Err(why)) => Some(why.to_string()),
            None => Some("This Claude Code didn't say its version.".to_owned()),
        }
    }

    /// In Auto the walls are what's left, so they have to be this one's.
    fn is_another(&self) -> Option<String> {
        let (tried, is) = (self.auto.as_ref()?.tried, self.version?);
        (tried != is).then(|| {
            format!(
                "The walls were tried with Claude Code {tried}, and this is {is}. Tell your \
                 person: close this console, run yapp-agent check, and start it again."
            )
        })
    }

    /// The command that `asked` tells of: never one that would run in the background. In Auto, with
    /// `asks`, all that isn't on the owner's list is asked about. Before a whole folder is deleted
    /// its person is asked either way, unless those very words are on their list.
    pub fn look_at_command(&self, asked: &Value, asks: bool) -> Verdict {
        if !self.is_the_hook(asked) {
            return Verdict::NotTheHook;
        }
        let in_background = is_set(&asked["background"], BACKGROUND);
        if is_set(&asked["outside"], OUTSIDE) {
            return self.look_outside(asked, in_background);
        }
        if in_background && !self.builds {
            let why = "Nothing may run in the background here: a Stop couldn't reach it. Run it in \
                       the foreground.";
            return Verdict::No(why.to_owned());
        }
        let listed = |auto: &Auto| {
            let command = asked["command"].as_str();
            command.is_some_and(|command| is_listed(command, &auto.runs))
        };
        let Some(auto) = &self.auto else {
            return Verdict::GoesOn;
        };
        let command = asked["command"].as_str().unwrap_or_default();
        // It wasn't told, so nobody knows what it does.
        if command.is_empty() || command == ITS_COMMAND {
            return Verdict::Ask;
        }
        let at = deletes::At {
            folder: &self.folder,
            cwd: Path::new(asked["cwd"].as_str().unwrap_or_default()),
            since: auto.since,
        };
        let word_for_word = |entry: &String| entry == command && !entry.ends_with('*');
        if !auto.runs.iter().any(word_for_word)
            && let Some(deletes) = deletes::asks_about(command, at)
        {
            return Verdict::AskToDelete(deletes);
        }
        match asks && !listed(auto) {
            true => Verdict::Ask,
            false => Verdict::GoesOn,
        }
    }

    /// A command that's to run outside the sandbox: only a Builder's, and its person is asked each time,
    /// whatever rule would allow it.
    fn look_outside(&self, asked: &Value, in_background: bool) -> Verdict {
        let no = |why: &str| Verdict::No(why.to_owned());
        let command = asked["command"].as_str().unwrap_or_default();
        if !self.builds {
            return no("Nothing runs outside the sandbox here. Do without it, and say so.");
        }
        // Nobody could be shown what it is.
        if command.is_empty() || command == ITS_COMMAND {
            return no("yapp-agent wasn't told this command, so it can't run outside the sandbox.");
        }
        if in_background {
            return no(
                "Outside the sandbox nothing runs in the background. Run it in the foreground.",
            );
        }
        if outside::touches_ours(command) {
            return no(
                "This agent's own settings and token are off limits. Your person changes them.",
            );
        }
        // What runs there can start git, by itself too.
        match self.another_top_git() {
            Some((why, told)) => Verdict::Shut(why, told),
            None => Verdict::Ask,
        }
    }

    /// A Builder's file tools never write in a `.git`: its commands may in parts of the top one, and no
    /// rule can tell the two apart.
    fn is_in_git(&self, asked: &Value) -> bool {
        let file = Path::new(asked["file"].as_str().unwrap_or_default());
        let has_git = |path: &Path| {
            let inside = path.strip_prefix(&self.folder).unwrap_or(path);
            let mut parts = inside.components();
            parts.any(|part| is_called(part.as_os_str(), ".git"))
        };
        // Where it leads isn't known, so neither is that it's elsewhere.
        !file.is_absolute() || has_git(file) || really(file).is_none_or(|real| has_git(&real))
    }

    /// Claude Code's rules go by the letters, and a Mac's disk takes `claude.md` for `CLAUDE.md`. So one that's
    /// shut or asked about would be written without either. Why `file` is refused for that, if it is.
    fn is_shut_by_another_name(&self, file: &Path) -> Option<String> {
        let real = really(file)?;
        let is_by = |place: &Path| is_within(file, place) || is_within(&real, place);
        if let Some(place) = self.apart.steers.iter().find(|place| is_by(place)) {
            return Some(format!(
                "This project's git goes by {}, so only your person changes it.",
                in_a_line(&place.display().to_string())
            ));
        }
        let write_it_so = |name: &str| {
            let name = in_a_line(name);
            format!("This computer takes that name for {name}. Write it so.")
        };
        // By its own letters Claude Code's rules count.
        let notes = &self.apart.notes;
        if !notes.iter().any(|note| note == file)
            && let Some(note) = notes.iter().find(|note| is_by(note))
        {
            return Some(write_it_so(&note.display().to_string()));
        }
        let mut names = NO_FOLDERS.iter().chain(&NO_FILES);
        let by_name = names.find(|name| {
            let has = |path: &Path, is: &dyn Fn(&OsStr) -> bool| {
                let inside = path.strip_prefix(&self.folder).unwrap_or(path);
                inside.iter().any(is)
            };
            let may_be = |part: &OsStr| is_called(part, name);
            (has(file, &may_be) || has(&real, &may_be)) && !has(file, &|part| part == **name)
        });
        let head = self.folder.join("HEAD");
        let is_head = file != head && is_by(&head);
        let name = by_name.copied().or(is_head.then_some("HEAD"))?;
        Some(write_it_so(name))
    }

    /// A tool of ours that a console in "Ask me" asks about. In Auto it does so with `asks`.
    pub fn look_at_ours(&self, tool: &str, asks: bool) -> Verdict {
        match self.auto.is_some() && asks && ASKED_ABOUT.map(ours).contains(&tool.to_owned()) {
            true => Verdict::Ask,
            false => Verdict::GoesOn,
        }
    }

    /// For a Builder, before [`Guard::look_at_file`]: what its settings and notes name by now. The ones that
    /// this step is about count from here on, as a yes may follow.
    pub fn looks_what_they_name(&mut self, asked: &Value) {
        if !self.builds || asked["tool"] == "Read" || !self.is_the_hook(asked) {
            return;
        }
        let mut below = std::mem::take(&mut self.apart.below);
        let file = Path::new(asked["file"].as_str().unwrap_or_default());
        if file.is_absolute() && is_a_note(file) && !below.iter().any(|known| known == file) {
            below.push(file.to_owned());
        }
        self.apart = Apart::of(&self.folder, below);
    }

    /// The file that `asked` tells of. In Auto, with `asks`, a write is asked about where a console
    /// started in "Ask me" would ask: by the name, and by where a link on the way leads.
    pub fn look_at_file(&self, asked: &Value, asks: bool) -> Verdict {
        if self.builds && asked["tool"] != "Read" {
            if self.is_in_git(asked) {
                let why = "Nothing is written in .git with this tool. Use git in a command.";
                return Verdict::No(why.to_owned());
            }
            let file = Path::new(asked["file"].as_str().unwrap_or_default());
            if let Some(why) = self.is_shut_by_another_name(file) {
                return Verdict::No(why);
            }
        }
        if self.auto.is_none() || !asks || asked["tool"] == "Read" {
            return Verdict::GoesOn;
        }
        let file = Path::new(asked["file"].as_str().unwrap_or_default());
        let plain = |path: &Path| {
            let inside = path.strip_prefix(&self.folder);
            inside.is_ok_and(|inside| inside.file_name().is_some() && !may_steer(inside))
        };
        match plain(file) && really(file).is_some_and(|real| plain(&real)) {
            true => Verdict::GoesOn,
            false => Verdict::Ask,
        }
    }

    /// Whether an order may go in now: settings can have turned up since.
    pub fn is_right(&self) -> bool {
        self.wrong_from_the_start().is_none() && self.new_git().is_none()
    }

    /// Why nothing runs once a `.git` turned up further down, and what the channel hears. If the
    /// folder can't be looked through, there could be one.
    pub fn new_git(&self) -> Option<Shut> {
        self.looks(Instant::now() + LOOKS).err()
    }

    /// The same once a command is over, which may have brought notes along, too.
    pub fn after_a_command(&mut self) -> Option<Shut> {
        match self.looks(Instant::now() + LOOKS) {
            Ok(now) => {
                self.apart.below = now.map_or_else(Vec::new, |now| now.notes());
                None
            }
            Err(shut) => Some(shut),
        }
    }

    /// A job is over: why nothing runs from now on, if that's so, and what came that only steers other
    /// tools, each once.
    pub fn ends(&mut self) -> (Option<Shut>, Vec<PathBuf>) {
        self.rests = Rests(None);
        let now = match self.picture(Instant::now() + LOOKS) {
            Ok(Some(now)) => now,
            Ok(None) => return (self.wrong_at_the_top(), Vec::new()),
            Err(shut) => return (self.wrong_at_the_top().or(Some(shut)), Vec::new()),
        };
        let shut = self.wrong_at_the_top().or_else(|| self.is_new(&now));
        let came = self.gits.as_ref().into_iter();
        let came = came.flat_map(|before| now.came_since(before)).cloned();
        let came = came.collect();
        self.rests = Rests(Some(now.clone()));
        if let Some(before) = &mut self.gits {
            before.knows_what_came(now);
        }
        (shut, came)
    }

    /// An order is about to go in, and all that the one before started was ended. That's never so in a console:
    /// nobody can tell there whose doing it is what comes between two turns, so it stops for that as well, until
    /// it's started again. What came since the last job was over is its person's: it's known from
    /// now on, and comes back in words for them. What the agent left stays in its way.
    pub fn begins(&mut self) -> Result<Option<String>, Shut> {
        if let Some(why) = self.wrong_from_the_start() {
            return Err((why, NOT_RIGHT));
        }
        if let Some(shut) = self.wrong_at_the_top() {
            return Err(shut);
        }
        // In a console Claude Code may be waiting for us here as well.
        let may_take = match self.connected {
            true => LOOKS_FIRST,
            false => LOOKS,
        };
        let Some(now) = self.picture(Instant::now() + may_take)? else {
            return Ok(None);
        };
        let Some(left) = &self.rests.0 else {
            // Nobody knows who did what.
            return self.is_new(&now).map_or(Ok(None), Err);
        };
        let shut = self.starts_programs(&now);
        if let Some(shut) = shut.or_else(|| self.is_new(&now.that_stays(left, self.gits.as_ref()?)))
        {
            return Err(shut);
        }
        let came = folder::all_new(&now, left, &self.folder, "order");
        self.apart.below = now.notes();
        self.rests = Rests(Some(now.clone()));
        self.gits = Some(now);
        Ok(came)
    }

    /// Something runs, so from now on what comes may be the agent's.
    pub fn works(&mut self) {
        self.rests = Rests(None);
    }

    /// Why a Builder does nothing once its project's own `.git` is another one than at the start, or one
    /// that git passes over. A command in the sandbox can only do the second.
    pub fn another_top_git(&self) -> Option<(String, &'static str)> {
        let is = top_git(&self.folder);
        if !self.builds || (is == self.top_git && is != TopGit::Else) {
            return None;
        }
        let why = format!(
            "{} isn't what it was when this agent was started: it came, went, was replaced or isn't whole. Git \
             takes the programs it starts from there. Tell your person: don't run git in this folder \
             before you looked at it. If it's yours, start the agent again.",
            self.folder.join(".git").display()
        );
        Some((why, OTHER_GIT))
    }

    /// What [`Self::picture`] leaves out: settings for Claude Code in the folder itself or above it, and
    /// its own `.git`.
    fn wrong_at_the_top(&self) -> Option<Shut> {
        match no_settings_of_its_own(&self.folder, &self.home) {
            Err(why) => Some((why.to_string(), SETTINGS)),
            Ok(()) => self.another_top_git(),
        }
    }

    fn looks(&self, until: Instant) -> Result<Option<Gits>, Shut> {
        if let Some(shut) = self.wrong_at_the_top() {
            return Err(shut);
        }
        let now = self.picture(until)?;
        match now.as_ref().and_then(|now| self.is_new(now)) {
            Some(shut) => Err(shut),
            None => Ok(now),
        }
    }

    /// What's there now. Nothing if it wasn't looked for at the start.
    fn picture(&self, until: Instant) -> Result<Option<Gits>, Shut> {
        if self.gits.is_none() {
            return Ok(None);
        }
        bans_below(&self.folder, Some(until), true)
            .map(Some)
            .map_err(|why| match why.downcast_ref::<TooLong>() {
                Some(late) => (self.takes_too_long(late), TOO_LONG),
                None => (format!("{why:#}"), CLOSED),
            })
    }

    fn takes_too_long(&self, late: &TooLong) -> String {
        let most = late.most.as_ref().map_or_else(String::new, |most| {
            let most = in_a_line(&most.display().to_string());
            format!(" Most of it is in {most}.")
        });
        format!(
            "yapp-agent looks for new git folders before each step. In {} that takes more than {} \
             seconds, so this step is refused, and the next one is looked at anew.{most} Tell your \
             person: if the computer is busy, write again later, as nothing has to be started again. If \
             it stays like this, take big folders that the agent doesn't need out of it, such as old \
             node_modules, or give the agent a smaller folder.",
            self.folder.display(),
            LOOKS.as_secs()
        )
    }

    fn starts_programs(&self, now: &Gits) -> Option<Shut> {
        let runs = self.runs_in();
        if let Some(file) = now.starts_programs() {
            let why = format!(
                "{} turned up since this {runs} was started, and it can start programs outside the sandbox. \
                 Tell your person: look what's in it, and take it away.",
                file.display()
            );
            return Some((why, SETTINGS));
        }
        None
    }

    fn is_new(&self, now: &Gits) -> Option<Shut> {
        if let Some(shut) = self.starts_programs(now) {
            return Some(shut);
        }
        let runs = self.runs_in();
        let before = self.gits.as_ref()?;
        // What only steers other tools stops nobody. Its person hears of it once the job is over.
        Some(match now.new_since(before)? {
            New::Git(git) => {
                let why = format!(
                    "{} is new since this {runs} was started. Git takes the programs it starts \
                     from there. Tell your person: don't run git in this folder, look what's in \
                     it, and take it away. If it's yours, start the {runs} again.",
                    git.display()
                );
                (why, NEW_GIT)
            }
            New::Bare(folder) => {
                let why = format!(
                    "{} holds what git takes for a folder of its own, and that's new since this {runs} \
                     was started, or changed. Git takes the programs it starts from there. Tell your \
                     person: don't run git in there or go into it, look what's in it, and take it away. If \
                     it's yours, start the {runs} again.",
                    folder.display()
                );
                (why, NEW_GIT)
            }
            New::Link(link) => {
                let why = format!(
                    "{} leads out of this folder to where git finds a repo, and that's new since this \
                     {runs} was started, or what's there changed. Git takes the programs it starts from \
                     there. Tell your person: don't go into it or run git there, look where it leads, and \
                     take it away. If it's yours, start the {runs} again.",
                    link.display()
                );
                (why, NEW_GIT)
            }
            New::Closed(folder) => {
                let why = format!(
                    "{} can't be read, and that's new since this {runs} was started. A git \
                     folder could be in there, and git takes the programs it starts from one. \
                     Tell your person: don't run git in this folder, and look what's in there. If you \
                     know it, start the {runs} again.",
                    folder.display()
                );
                (why, CLOSED)
            }
        })
    }

    fn why_not(&self, step: &Step<'_>) -> Option<Verdict> {
        let no = |why: &str| Some(Verdict::No(why.to_owned()));
        let shut = |why: String, told| Some(Verdict::Shut(why, told));
        let Step {
            event,
            tool,
            mode,
            cwd,
        } = *step;
        if event != "PreToolUse" {
            return no("yapp-agent doesn't know this hook.");
        }
        if tool == ours(HOOK) {
            return no("This tool is for Claude Code itself, not for you.");
        }
        if let Some(why) = self.wrong_from_the_start() {
            return shut(why, NOT_RIGHT);
        }
        // The person can move the console, and it takes the settings from there.
        let cwd = Path::new(cwd);
        let real = cwd.is_absolute().then(|| cwd.canonicalize().ok()).flatten();
        let Some(cwd) = real.filter(|cwd| cwd.starts_with(&self.folder)) else {
            let why = format!(
                "This agent works in {}, and the {} is somewhere else. Tell your person: \
                 close it and start it again.",
                self.folder.display(),
                self.runs_in()
            );
            return shut(why, ELSEWHERE);
        };
        // They can turn up while it works, and count at once.
        if let Err(why) = no_settings_of_its_own(&cwd, &self.home) {
            return shut(why.to_string(), SETTINGS);
        }
        if let Some((why, told)) = self.new_git() {
            return shut(why, told);
        }
        if mode != MODE && self.connected {
            let why = "This agent works only in the mode that asks its person, and it's in another \
                       one. Tell your person: end yapp-agent and start it again.";
            return shut(why.to_owned(), ITS_MODE_IS_ANOTHER);
        }
        if mode != MODE && (mode != AUTO || self.auto.is_none()) {
            let (works, bar) = match self.auto {
                Some(_) => ("in Auto or the mode that asks its person", "auto mode"),
                None => ("in the mode that asks its person", "manual mode"),
            };
            let why = format!(
                "This agent works only {works}. Tell them: press Shift+Tab until the bar says {bar}."
            );
            return shut(why, MODE_IS_ANOTHER);
        }
        let level = match self.builds {
            true => Level::Builder,
            false => Level::Careful,
        };
        if !abilities::on(level).contains(&abilities::by_its_name(tool))
            && !OURS.iter().chain(self.more).any(|name| tool == ours(name))
        {
            return no("This tool isn't on the agent's list. Do without it.");
        }
        None
    }
}

impl Verdict {
    /// The answer in the hook's own form. An empty one would count as a failure, and so as a
    /// no.
    pub fn answer(&self) -> Value {
        match self {
            Verdict::GoesOn => json!({}),
            Verdict::Ask => decides("ask", "Your person wants to be asked about this one."),
            Verdict::AskToDelete(deletes) => {
                let says = deletes.says(|name| Some(in_a_line(name)));
                let what = says.unwrap_or_else(|| "a folder, or could".to_owned());
                let why = format!("This deletes {what}. Nothing brings it back.");
                decides("ask", &why)
            }
            Verdict::No(why) | Verdict::Shut(why, _) => no(why),
            Verdict::End(why) => {
                let mut answer = no(why);
                answer["continue"] = false.into();
                answer["stopReason"] = why.as_str().into();
                answer
            }
            Verdict::NotTheHook => no("This tool is for Claude Code itself, not for you."),
        }
    }
}

// What the channel hears of it. No path and no name: everybody there reads it.
const NOT_RIGHT: &str = "My console isn't set up right, so it refuses each of my steps. It says \
    there why.";
const ELSEWHERE: &str = "My console is in another folder now, so it refuses each of my steps. \
    Close it and start it again.";
const SETTINGS: &str = "Settings for Claude Code turned up in my folder, so my console refuses each \
    of my steps. It says there which. Take them away.";
const NEW_GIT: &str = "A new git folder turned up in my folder, so my console refuses \
    each of my steps. It says there where. Don't run git there before you took it away.";
const OTHER_GIT: &str = "The git folder of my project isn't the one I was started with, so I do nothing \
    more there. My computer says more. Look at it before you run git there, and start me again if it's \
    yours.";
const CLOSED: &str = "A folder in mine can't be read any more, so there could be a new git folder in \
    it, and my console refuses each of my steps. It says there which. Don't run git there before \
    you looked.";
/// And this one passes by itself, maybe.
pub const TOO_LONG: &str = "I couldn't look through my folder for new git folders, as that takes too \
    long. Until it can, my console refuses each of my steps. It says there what helps.";
const MODE_IS_ANOTHER: &str = "My console is in another mode, so it refuses each of my steps. Press \
    Shift+Tab there until the bar says the mode it had at the start, and write again.";

const ITS_MODE_IS_ANOTHER: &str = "The AI on my computer is in another way of working, so my program \
    refuses each of my steps. End my program and start it again.";

/// Whether the hook was told that this is so. As `unfilled` it stands in our settings, so then the call
/// doesn't have it. Nor can the words for "nothing" mean that it is: nobody knows yet which of these
/// comes.
pub fn is_set(said: &Value, unfilled: &str) -> bool {
    let plainly = ["", "false", "undefined", "null", unfilled];
    let not = said.is_null()
        || *said == false
        || said.as_str().is_some_and(|said| plainly.contains(&said));
    !not
}

/// Where `file` really is, or will be: what isn't there yet, behind what is. A link that leads
/// nowhere can't be told.
fn really(file: &Path) -> Option<PathBuf> {
    match file.symlink_metadata() {
        Ok(_) => file.canonicalize().ok(),
        Err(why) if why.kind() == ErrorKind::NotFound => {
            Some(really(file.parent()?)?.join(file.file_name()?))
        }
        Err(_) => None,
    }
}

fn no(why: &str) -> Value {
    decides("deny", why)
}

fn decides(what: &str, why: &str) -> Value {
    json!({ "hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "permissionDecision": what,
        "permissionDecisionReason": why,
    } })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::gits_below;
    use crate::settings::TOOLS;

    fn guard() -> (tempfile::TempDir, Guard) {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().canonicalize().unwrap();
        let folder = path.join("shop");
        std::fs::create_dir_all(folder.join("src")).unwrap();
        std::fs::create_dir(path.join("shop-2")).unwrap();
        let guard = Guard {
            builds: false,
            top_git: TopGit::Nothing,
            apart: Apart::default(),
            rests: Rests::default(),
            secret: "s3cret".into(),
            folder,
            home: path,
            wrong: None,
            version: Version::read("2.1.358"),
            gits: None,
            more: &[],
            connected: false,
            auto: None,
        };
        (home, guard)
    }

    fn step(guard: &Guard, tool: &str, mode: &str) -> Value {
        json!({ "secret": "s3cret", "event": "PreToolUse", "tool": tool, "mode": mode,
            "cwd": guard.folder })
    }

    fn refused(guard: &Guard, asked: &Value, why: &str) {
        match guard.look(asked) {
            Verdict::No(said) | Verdict::Shut(said, _) => {
                assert!(said.contains(why), "{asked}: {said}");
            }
            other => panic!("{asked}: {other:?}"),
        }
    }

    #[test]
    fn only_the_mode_that_asks_is_accepted() {
        let (_home, guard) = guard();
        assert_eq!(
            guard.look(&step(&guard, "Bash", "default")),
            Verdict::GoesOn
        );
        for mode in [
            "acceptEdits",
            "plan",
            "auto",
            "dontAsk",
            "bypassPermissions",
            "manual",
            "",
            "${permission_mode}",
            "Default",
        ] {
            refused(&guard, &step(&guard, "Bash", mode), "Shift+Tab");
        }
        let mut without = step(&guard, "Bash", "default");
        without.as_object_mut().unwrap().remove("mode");
        refused(&guard, &without, "Shift+Tab");
    }

    fn in_auto() -> (tempfile::TempDir, Guard) {
        let (home, guard) = guard();
        let auto = Auto {
            tried: Version::read("2.1.358").unwrap(),
            runs: vec!["cargo test *".into(), "cargo fmt".into()],
            since: None,
        };
        let auto = Some(auto);
        (home, Guard { auto, ..guard })
    }

    #[test]
    fn a_console_for_auto_takes_that_mode_and_no_third() {
        let (_home, guard) = in_auto();
        for mode in ["auto", "default"] {
            assert_eq!(guard.look(&step(&guard, "Bash", mode)), Verdict::GoesOn);
        }
        for mode in [
            "acceptEdits",
            "plan",
            "dontAsk",
            "bypassPermissions",
            "",
            "Auto",
        ] {
            refused(&guard, &step(&guard, "Bash", mode), "Shift+Tab");
        }
        for tool in ["Agent", "Monitor", "mcp__claude-artifacts__publish"] {
            refused(
                &guard,
                &step(&guard, tool, "auto"),
                "isn't on the agent's list",
            );
        }
    }

    /// `claude` was another one when the walls were tried.
    #[test]
    fn auto_is_for_the_claude_whose_walls_were_tried() {
        let (_home, guard) = in_auto();
        let guard = Guard {
            version: Version::read("2.1.359"),
            ..guard
        };
        refused(&guard, &step(&guard, "Read", "auto"), "were tried with");
        refused(&guard, &step(&guard, "Read", "default"), "were tried with");
        assert!(!guard.is_right());
    }

    fn command(command: &str) -> Value {
        json!({ "secret": "s3cret", "event": "Command", "command": command, "background": "" })
    }

    #[test]
    fn in_auto_a_command_that_isnt_told_is_asked_about() {
        let (_home, guard) = in_auto();
        let mut missing = command("");
        missing.as_object_mut().unwrap().remove("command");
        let mut no_text = command("");
        no_text["command"] = json!(["ls"]);
        for asked in [missing, no_text, command(""), command(ITS_COMMAND)] {
            for asks in [true, false] {
                let verdict = guard.look_at_command(&asked, asks);
                assert_eq!(verdict, Verdict::Ask, "{asked}");
            }
        }
    }

    #[test]
    fn a_folder_goes_only_after_a_question() {
        let (_home, mut guard) = in_auto();
        let folder = guard.folder.clone();
        std::fs::create_dir(folder.join("photos")).unwrap();
        let mut asked = command("rm -rf photos");
        asked["cwd"] = json!(folder);
        let photos = Verdict::AskToDelete(Deletes {
            whole: vec!["photos".into()],
            ..Deletes::default()
        });
        for asks in [true, false] {
            assert_eq!(guard.look_at_command(&asked, asks), photos);
        }
        let said = photos.answer()["hookSpecificOutput"].clone();
        assert_eq!(said["permissionDecision"], "ask");
        let why = said["permissionDecisionReason"].as_str().unwrap();
        assert!(why.contains("deletes the folder photos. Nothing"), "{why}");
        // The person's own list says it word for word, or it asks.
        let mut on_the_list = |entry: &str| {
            guard.auto.as_mut().unwrap().runs = vec![entry.into()];
            guard.look_at_command(&asked, false)
        };
        assert_eq!(on_the_list("rm *"), photos);
        assert_eq!(on_the_list("rm -rf photos"), Verdict::GoesOn);
        // There the star stands for more words, and in the command for every file.
        guard.auto.as_mut().unwrap().runs = vec!["rm -rf *".into()];
        let mut all = asked.clone();
        all["command"] = "rm -rf *".into();
        let verdict = guard.look_at_command(&all, false);
        assert!(matches!(verdict, Verdict::AskToDelete(_)), "{verdict:?}");
        // It says that in one line, however it's called. Windows has no such names.
        #[cfg(unix)]
        {
            std::fs::create_dir(folder.join("old\nphotos")).unwrap();
            asked["command"] = "rm -rf 'old\nphotos'".into();
            let why = guard.look_at_command(&asked, false).answer().to_string();
            assert!(why.contains("old\\\\nphotos. Nothing"), "{why}");
        }
        // In another console Claude Code asks by itself, and we don't hear the command.
        guard.auto = None;
        assert_eq!(guard.look_at_command(&asked, false), Verdict::GoesOn);
    }

    #[test]
    fn in_an_auto_console_nothing_hangs_on_a_listed_command() {
        let (_home, guard) = in_auto();
        for listed in ["cargo fmt", "cargo test", "cargo test -p shop --lib a::b"] {
            assert_eq!(
                guard.look_at_command(&command(listed), true),
                Verdict::GoesOn
            );
        }
        for asks in [
            "cargo fmt --all",
            "cargo test; rm x",
            "cargo test && x",
            "cargo test | sh",
            "cargo test\nrm x",
            "cargo test $(id)",
            "cargo test 'a b'",
            "cargo test  a",
            "cargo test ",
            "cargo test *",
            "cargo test > x",
            "cargo test /etc/x",
            "cargo test --target-dir=/tmp/x",
            "cargo test --manifest-path ../x/Cargo.toml",
            "cargo test --config x",
            "cargo test --config=x",
            "cargo tests",
            " cargo test",
            "X=1 cargo test",
            "git status",
        ] {
            assert_eq!(
                guard.look_at_command(&command(asks), true),
                Verdict::Ask,
                "{asks}"
            );
            // In Auto Claude Code's own check decides, and never we.
            assert_eq!(
                guard.look_at_command(&command(asks), false),
                Verdict::GoesOn
            );
        }
        let without = json!({ "secret": "s3cret", "event": "Command" });
        assert_eq!(guard.look_at_command(&without, true), Verdict::Ask);
        let guessed = json!({ "secret": "x", "command": "cargo fmt" });
        assert_eq!(guard.look_at_command(&guessed, false), Verdict::NotTheHook);
    }

    /// The same for a page that the AI makes where nobody chose a place. The page of the job and what
    /// goes into pages it was let into aren't asked about in "Ask me" either.
    #[test]
    fn a_page_for_another_agent_isnt_made_unasked() {
        let (_home, guard) = in_auto();
        for tool in OURS.map(ours) {
            let asked = tool == "mcp__yapp__make_page";
            let verdict = if asked { Verdict::Ask } else { Verdict::GoesOn };
            assert_eq!(guard.look_at_ours(&tool, true), verdict, "{tool}");
            assert_eq!(guard.look_at_ours(&tool, false), Verdict::GoesOn, "{tool}");
        }
        // Claude Code asks by itself there.
        let (_home, guard) = super::tests::guard();
        let page = guard.look_at_ours("mcp__yapp__make_page", true);
        assert_eq!(page, Verdict::GoesOn);
    }

    /// What a console started in "Ask me" asks about, this one does too, by whatever name.
    #[test]
    fn what_steers_a_tool_isnt_written_unasked() {
        let (_home, guard) = in_auto();
        let look = |tool: &str, file: &Path, asks| {
            guard.look_at_file(&json!({ "tool": tool, "file": file }), asks)
        };
        let shop = &guard.folder;
        std::fs::create_dir(shop.join(".cargo")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(".cargo", shop.join("tidy")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("nowhere", shop.join("lost")).unwrap();
        for tool in ["Edit", "Write", ""] {
            for plain in ["README.md", "src/new/deep/lib.rs"] {
                assert_eq!(look(tool, &shop.join(plain), true), Verdict::GoesOn);
            }
            let mut asks = vec![
                ".cargo/config.toml",
                "sub/.envrc",
                ".pre-commit-config.yaml",
                ".zshrc",
                "Lefthook.yml",
                // A Mac's disk takes these for the ones with a k and an s.
                "lefthoo\u{212a}.yml",
                "pyrightconfig.j\u{17f}on",
                "gradle/wrapper/gradle-wrapper.properties",
                "src/../.envrc",
                "../beside",
                "",
            ];
            if cfg!(unix) {
                asks.extend(["tidy/config.toml", "lost"]);
            }
            for file in asks {
                assert_eq!(look(tool, &shop.join(file), true), Verdict::Ask, "{file}");
                assert_eq!(look(tool, &shop.join(file), false), Verdict::GoesOn);
            }
            for odd in ["README.md", "${tool_input.file_path}", ""] {
                assert_eq!(look(tool, Path::new(odd), true), Verdict::Ask);
            }
        }
        assert_eq!(look("Read", &shop.join(".zshrc"), true), Verdict::GoesOn);
    }

    /// Whatever kind it is. A package brings them along, and no tool goes by one before its person does.
    #[test]
    fn of_all_new_names_only_git_ends_it() {
        let (_home, in_auto) = in_auto();
        let (_other, builder, careful) = both();
        let connected = Guard {
            connected: true,
            ..careful.clone()
        };
        for (guard, mode) in [
            (in_auto, AUTO),
            (careful, MODE),
            (connected, MODE),
            (builder, MODE),
        ] {
            let gits = bans_below(&guard.folder, None, true).unwrap();
            let mut guard = Guard {
                rests: Rests::with(&gits),
                gits: Some(gits),
                ..guard
            };
            let new = guard.folder.join("new");
            for name in NO_FOLDERS.into_iter().chain(NO_FILES) {
                std::fs::create_dir_all(new.join(name)).unwrap();
                let verdict = guard.look(&step(&guard, "Read", mode));
                let (shut, came) = guard.ends();
                if name == ".git" {
                    assert!(matches!(&verdict, Verdict::Shut(..)) && shut.is_some());
                    assert!(guard.begins().is_err() && came.is_empty());
                } else {
                    assert_eq!((verdict, shut), (Verdict::GoesOn, None), "{name}");
                    assert_eq!(came, [new.join(name)]);
                    assert!(guard.ends().1.is_empty(), "once");
                }
                std::fs::remove_dir_all(&new).unwrap();
            }
        }
    }

    /// It's its person's then, and only then.
    #[cfg(unix)]
    #[test]
    fn what_came_while_it_rested_is_known_from_then_on() {
        let (_home, builder, careful) = both();
        for guard in [careful, builder] {
            let gits = bans_below(&guard.folder, None, true).unwrap();
            let mut guard = Guard {
                rests: Rests::with(&gits),
                gits: Some(gits),
                ..guard
            };
            let folder = guard.folder.clone();
            let put = |name: &str| std::fs::create_dir_all(folder.join(name)).unwrap();
            put("theirs/.git");
            put("theirs/.github");
            assert!(guard.new_git().is_some());
            let said = guard.begins().unwrap().unwrap();
            for name in ["theirs/.git", "theirs/.github", "since the last order"] {
                assert!(said.contains(name), "{said}");
            }
            assert_eq!(guard.new_git(), None);
            assert_eq!(guard.begins().unwrap(), None);
            // While it works nobody knows who did it.
            guard.works();
            put("while/.git");
            assert!(guard.begins().is_err());
            // The agent's own stays, also if its person did something beside it.
            assert!(guard.ends().0.is_some());
            put("beside/.git");
            let (why, _) = guard.begins().unwrap_err();
            assert!(why.contains("while/.git"), "{why}");
            std::fs::remove_dir_all(guard.folder.join("while")).unwrap();
            let said = guard.begins().unwrap().unwrap();
            assert!(said.contains("beside/.git"), "{said}");
            // Claude Code obeys that by itself, so whoever made it.
            put("theirs/.claude/skills");
            assert!(guard.begins().is_err());
            for made in ["theirs", "beside"] {
                std::fs::remove_dir_all(folder.join(made)).unwrap();
            }
        }
    }

    /// A program that it left running could go on with it, or its person looks at it and saves it once more.
    #[cfg(unix)]
    #[test]
    fn what_it_left_stays_in_its_way_also_if_it_changed_again() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let (home, guard) = guard();
        let (folder, out) = (guard.folder.clone(), home.path().join("out"));
        let put = |file: &Path, text: &str| {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };
        let may = |mode: u32| {
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(folder.join("shut"), mode).unwrap();
        };
        std::fs::create_dir(folder.join("shut")).unwrap();
        put(&folder.join("lib/.git/config"), "");
        let gits = bans_below(&folder, None, true).unwrap();
        for what in ["known", "bare", "link", "shut"] {
            let mut guard = Guard {
                rests: Rests::with(&gits),
                gits: Some(gits.clone()),
                ..guard.clone()
            };
            let change = |n: usize| match what {
                "known" => put(&folder.join("lib/.git/config"), &format!("[core]\nx = {n}")),
                "bare" => {
                    put(&folder.join("planted/HEAD"), "x");
                    put(&folder.join("planted/refs/x"), "x");
                    put(&folder.join("planted/hooks/x"), &n.to_string());
                }
                "link" => {
                    put(&out.join(".git/config"), &format!("[core]\nx = {n}"));
                    let _ = symlink(&out, folder.join("vendor"));
                }
                _ => {
                    may(0o700);
                    put(&folder.join("shut/x"), &n.to_string());
                    may(0o000);
                }
            };
            guard.works();
            change(1);
            assert!(guard.ends().0.is_some(), "{what}");
            for n in 2..4 {
                change(n);
                assert!(guard.begins().is_err(), "{what} {n}");
            }
            if what == "bare" {
                // At another place, and then another one at that place.
                let (here, there) = (folder.join("planted"), folder.join("moved"));
                std::fs::rename(&here, &there).unwrap();
                assert!(guard.begins().is_err(), "moved");
                change(4);
                std::fs::remove_dir_all(&there).unwrap();
                assert!(guard.begins().is_err(), "another");
            }
            // Gone, and then it's over.
            may(0o700);
            put(&folder.join("lib/.git/config"), "");
            let _ = std::fs::remove_dir_all(folder.join("planted"));
            let _ = std::fs::remove_file(folder.join("vendor"));
            if what != "shut" {
                assert!(guard.begins().is_ok(), "{what}");
            }
        }
    }

    /// Nobody could see into it when the job was over, so all that's in it then is the agent's.
    #[cfg(unix)]
    #[test]
    fn what_was_in_a_closed_folder_is_the_agents_once_its_open() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let (home, guard) = guard();
        let (folder, out) = (guard.folder.clone(), home.path().join("out"));
        let shut = folder.join("shut");
        std::fs::create_dir_all(out.join(".git")).unwrap();
        let may = |place: &Path, mode: u32| {
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(place, mode).unwrap();
        };
        for what in ["git", "bare", "link", "closed"] {
            let gits = bans_below(&folder, None, true).unwrap();
            let mut guard = Guard {
                rests: Rests::with(&gits),
                gits: Some(gits),
                ..guard.clone()
            };
            guard.works();
            let deep = shut.join("deep");
            std::fs::create_dir_all(&deep).unwrap();
            match what {
                "git" => std::fs::create_dir(deep.join(".git")).unwrap(),
                "bare" => {
                    std::fs::create_dir(deep.join("refs")).unwrap();
                    std::fs::write(deep.join("HEAD"), "x").unwrap();
                }
                "link" => symlink(&out, deep.join("vendor")).unwrap(),
                _ => may(&deep, 0o000),
            }
            may(&shut, 0o000);
            assert!(guard.ends().0.is_some(), "{what}");
            may(&shut, 0o700);
            assert!(guard.begins().is_err(), "{what}");
            let moved = folder.join("moved");
            std::fs::rename(&shut, &moved).unwrap();
            assert!(guard.begins().is_err(), "{what} moved");
            may(&moved.join("deep"), 0o700);
            std::fs::remove_dir_all(&moved).unwrap();
            assert!(guard.begins().is_ok(), "{what} gone");
        }
    }

    #[test]
    fn what_a_connected_agent_says_names_no_console() {
        let (_home, guard) = guard();
        let guard = Guard {
            connected: true,
            gits: Some(bans_below(&guard.folder, None, true).unwrap()),
            ..guard
        };
        assert_eq!(guard.look(&step(&guard, "Read", MODE)), Verdict::GoesOn);
        let says = |mode: &str, part: &str| {
            let Verdict::Shut(why, told) = guard.look(&step(&guard, "Read", mode)) else {
                panic!("it went on");
            };
            assert!(why.contains(part), "{why}");
            assert!(!why.contains("console"), "{why}");
            assert!(!format!("{why}{told}").contains("Shift+Tab"), "{told}");
        };
        says("plan", "start it again");
        std::fs::create_dir(guard.folder.join("src/.git")).unwrap();
        says(MODE, "is new since this program");
    }

    #[test]
    fn no_command_goes_to_the_background() {
        for (_home, guard) in [guard(), in_auto()] {
            for not in [
                json!(null),
                json!(false),
                json!("false"),
                json!("undefined"),
                json!("null"),
                json!(""),
                json!(BACKGROUND),
            ] {
                let mut asked = command("cargo fmt");
                asked["background"] = not;
                assert_eq!(guard.look_at_command(&asked, true), Verdict::GoesOn);
            }
            for back in [
                json!(true),
                json!("true"),
                json!("True"),
                json!("1"),
                json!(1),
                json!(" false"),
                json!({}),
            ] {
                let mut asked = command("cargo fmt");
                asked["background"] = back;
                for asks in [true, false] {
                    let verdict = guard.look_at_command(&asked, asks);
                    assert!(matches!(&verdict, Verdict::No(why) if why.contains("foreground")));
                }
            }
        }
    }

    #[test]
    fn a_tool_that_isnt_on_the_list_is_refused() {
        let (_home, guard) = guard();
        let own = OURS.map(ours);
        for tool in TOOLS.into_iter().chain(own.iter().map(String::as_str)) {
            assert_eq!(
                guard.look(&step(&guard, tool, "default")),
                Verdict::GoesOn,
                "{tool}"
            );
        }
        for tool in [
            "Agent",
            "Task",
            "WebFetch",
            "PowerShell",
            "EndConversation",
            "bash",
            "Bash ",
            "",
            "${tool_name}",
            "mcp__claude-artifacts__publish",
            "mcp__yapp__new",
        ] {
            refused(
                &guard,
                &step(&guard, tool, "default"),
                "isn't on the agent's list",
            );
        }
    }

    #[test]
    fn the_ai_cant_call_the_hooks_tool() {
        let (_home, guard) = guard();
        // Before the call, by the hook itself, whatever the mode.
        refused(
            &guard,
            &step(&guard, "mcp__yapp__hook", "default"),
            "for Claude Code itself",
        );
        // And once more if it got through: without the secret it's told nothing.
        for guessed in [
            json!({}),
            json!({ "secret": "" }),
            json!({ "secret": null }),
            json!({ "secret": "s3cre" }),
            json!({ "secret": ["s3cret"] }),
            Value::Null,
        ] {
            assert_eq!(guard.look(&guessed), Verdict::NotTheHook, "{guessed}");
        }
        // A secret that got lost opens nothing.
        let lost = Guard {
            secret: String::new(),
            ..guard
        };
        assert_eq!(lost.look(&json!({ "secret": "" })), Verdict::NotTheHook);
    }

    #[test]
    fn a_console_that_isnt_right_does_nothing() {
        let (_home, right) = guard();
        let wrong = Guard {
            wrong: Some("Start me in the shop.".into()),
            ..right.clone()
        };
        refused(
            &wrong,
            &step(&wrong, "Read", "default"),
            "Start me in the shop.",
        );
        let old = Guard {
            version: Version::read("2.1.340"),
            ..right.clone()
        };
        refused(&old, &step(&old, "Read", "default"), "2.1.341");
        let silent = Guard {
            version: None,
            ..right.clone()
        };
        refused(
            &silent,
            &step(&silent, "Read", "default"),
            "didn't say its version",
        );
        let mut other = step(&right, "Read", "default");
        other["event"] = "Stop".into();
        refused(&right, &other, "doesn't know this hook");
    }

    #[test]
    fn settings_that_turn_up_while_it_works_end_it() {
        let (_home, guard) = guard();
        assert_eq!(
            guard.look(&step(&guard, "Read", "default")),
            Verdict::GoesOn
        );
        std::fs::create_dir(guard.folder.join(".claude")).unwrap();
        std::fs::write(guard.folder.join(".claude/settings.local.json"), "{}").unwrap();
        refused(
            &guard,
            &step(&guard, "Read", "default"),
            "settings of its own",
        );
    }

    /// A command made it, and the person's own `git status` would start what its settings name.
    #[test]
    fn a_new_git_folder_further_down_is_refused_at_the_next_step() {
        let (_home, guard) = guard();
        std::fs::create_dir_all(guard.folder.join("vendor/old/.git")).unwrap();
        let guard = Guard {
            gits: Some(gits_below(&guard.folder, None).unwrap()),
            ..guard
        };
        let goes_on = |guard: &Guard| {
            let asked = step(guard, "Read", "default");
            assert_eq!(guard.look(&asked), Verdict::GoesOn);
            assert!(guard.is_right());
        };
        // Neither the one from before nor the project's own.
        std::fs::create_dir(guard.folder.join(".git")).unwrap();
        goes_on(&guard);
        let planted = guard.folder.join("src").join("deep").join(".git");
        let parent = planted.parent().unwrap();
        std::fs::create_dir(parent).unwrap();
        // A folder, or a file that leads to one.
        for folder in [true, false] {
            match folder {
                true => std::fs::create_dir(&planted).unwrap(),
                false => std::fs::write(&planted, "gitdir: ../../x").unwrap(),
            }
            refused(
                &guard,
                &step(&guard, "Read", "default"),
                planted.to_str().unwrap(),
            );
            assert!(matches!(
                guard.look(&step(&guard, "Bash", "default")),
                Verdict::Shut(..)
            ));
            assert!(!guard.is_right(), "no order goes in either");
            match folder {
                true => std::fs::remove_dir(&planted).unwrap(),
                false => std::fs::remove_file(&planted).unwrap(),
            }
            goes_on(&guard);
        }
        // Where the sandbox holds them all, nothing is looked for.
        std::fs::create_dir(&planted).unwrap();
        goes_on(&Guard {
            gits: None,
            ..guard
        });
    }

    /// Without the name, and also right in the project.
    #[test]
    fn what_git_takes_for_its_own_is_refused_too() {
        let (_home, guard) = guard();
        let guard = Guard {
            gits: Some(gits_below(&guard.folder, None).unwrap()),
            ..guard
        };
        for inside in [guard.folder.clone(), guard.folder.join("src")] {
            std::fs::create_dir(inside.join("refs")).unwrap();
            assert!(guard.is_right());
            std::fs::write(inside.join("HEAD"), "ref: refs/heads/main").unwrap();
            let why = "holds what git takes for a folder of its own";
            refused(&guard, &step(&guard, "Read", "default"), why);
            assert!(!guard.is_right());
            std::fs::remove_file(inside.join("HEAD")).unwrap();
        }
    }

    /// Another folder in its place, and the first one shut so that nobody finds it.
    #[cfg(unix)]
    #[test]
    fn a_git_folder_in_place_of_a_hidden_one_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;
        let (_home, guard) = guard();
        let (vendor, old) = (guard.folder.join("vendor"), guard.folder.join("old"));
        std::fs::create_dir_all(vendor.join(".git")).unwrap();
        let guard = Guard {
            gits: Some(gits_below(&guard.folder, None).unwrap()),
            ..guard
        };
        let may = |mode| std::fs::set_permissions(&old, std::fs::Permissions::from_mode(mode));
        std::fs::rename(&vendor, &old).unwrap();
        may(0o000).unwrap();
        let asked = step(&guard, "Read", "default");
        refused(&guard, &asked, "old can't be read");
        refused(&guard, &asked, "If you know it, start the console again.");
        std::fs::create_dir_all(vendor.join(".git")).unwrap();
        refused(&guard, &asked, "vendor/.git is new");
        may(0o700).unwrap();
    }

    #[test]
    fn a_look_that_takes_too_long_says_thats_why() {
        let (_home, guard) = guard();
        assert!(guard.looks(Instant::now()).is_ok());
        let guard = Guard {
            gits: Some(Gits::default()),
            ..guard
        };
        let (why, told) = guard.looks(Instant::now()).unwrap_err();
        assert!(why.contains("takes more than 5 seconds"), "{why}");
        assert!(why.contains("write again later"), "{why}");
        assert!(told.contains("takes too long"), "{told}");
        // It isn't stopped for good.
        assert_eq!(guard.new_git(), None);
        let late = TooLong {
            most: Some(guard.folder.join("node_modules")),
        };
        let why = guard.takes_too_long(&late);
        assert!(
            why.contains("Most of it is in") && why.contains("node_modules"),
            "{why}"
        );
    }

    /// They bring hooks along as well.
    #[test]
    fn a_plugin_that_turns_up_while_it_works_ends_it() {
        let (_home, guard) = guard();
        // Claude Code itself makes this one, and nothing in it counts.
        std::fs::create_dir_all(guard.folder.join(".claude/.cc-writes")).unwrap();
        assert_eq!(
            guard.look(&step(&guard, "Read", "default")),
            Verdict::GoesOn
        );
        let skill = guard.folder.join(".claude/skills/x/.claude-plugin");
        std::fs::create_dir_all(&skill).unwrap();
        let skills = Path::new(".claude").join("skills");
        let skills = skills.to_str().unwrap();
        refused(&guard, &step(&guard, "Read", "default"), skills);
    }

    /// `/cd` takes the console somewhere else, with the settings that are there.
    #[test]
    fn a_console_that_left_its_folder_does_nothing() {
        let (_home, guard) = guard();
        let at = |cwd: Value| {
            let mut asked = step(&guard, "Read", "default");
            asked["cwd"] = cwd;
            asked
        };
        let within = json!(guard.folder.join("src"));
        assert_eq!(guard.look(&at(within)), Verdict::GoesOn);
        for elsewhere in [
            json!(guard.home),
            json!(guard.home.join("shop-2")),
            json!(guard.folder.join("..")),
            json!(guard.folder.join("gone")),
            json!("/"),
            json!("."),
            json!(""),
            json!("${cwd}"),
            Value::Null,
        ] {
            refused(&guard, &at(elsewhere), "This agent works in");
        }
        // Settings of a folder further down count once it's in there.
        std::fs::create_dir(guard.folder.join("src/.claude")).unwrap();
        std::fs::write(guard.folder.join("src/.claude/settings.json"), "{}").unwrap();
        let within = json!(guard.folder.join("src"));
        refused(&guard, &at(within), "settings of its own");
    }

    /// Claude Code takes `{}` for "nothing to say", and anything it can't read for a failure.
    /// `allow` would go around its own question.
    #[test]
    fn the_hook_never_says_allow() {
        assert_eq!(Verdict::GoesOn.answer(), json!({}));
        let asks = &Verdict::Ask.answer()["hookSpecificOutput"];
        assert_eq!(asks["permissionDecision"], "ask");
        assert_eq!(asks["hookEventName"], "PreToolUse");
        for no in [
            Verdict::No("Because.".into()),
            Verdict::Shut("Because.".into(), ""),
            Verdict::End("Because.".into()),
            Verdict::NotTheHook,
        ] {
            let said = &no.answer()["hookSpecificOutput"];
            assert_eq!(said["hookEventName"], "PreToolUse");
            assert_eq!(said["permissionDecision"], "deny");
            assert!(
                !said["permissionDecisionReason"]
                    .as_str()
                    .unwrap()
                    .is_empty()
            );
        }
    }

    /// As `git init` makes it.
    #[cfg(unix)]
    fn whole(git: &Path) {
        for part in ["objects", "refs"] {
            std::fs::create_dir_all(git.join(part)).unwrap();
        }
        std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    }

    /// Packages bring such names along, so its person is told of them, each once.
    #[test]
    fn a_new_name_doesnt_stop_a_builder() {
        let (_home, builder, _) = both();
        let mut builder = Guard {
            gits: Some(bans_below(&builder.folder, None, true).unwrap()),
            ..builder
        };
        let new = builder.folder.join("vendor/x/.github");
        std::fs::create_dir_all(&new).unwrap();
        assert_eq!(builder.look(&step(&builder, "Bash", MODE)), Verdict::GoesOn);
        assert!(builder.is_right());
        assert_eq!(builder.ends(), (None, vec![new]));
        assert_eq!(builder.ends(), (None, Vec::new()));
        // Claude Code would load these from there.
        let its = builder.folder.join("vendor/x/.claude");
        std::fs::create_dir_all(its.join("agents")).unwrap();
        let verdict = builder.look(&step(&builder, "Bash", MODE));
        assert!(matches!(&verdict, Verdict::Shut(why, _) if why.contains("outside the sandbox")));
        std::fs::remove_dir_all(its).unwrap();
        assert!(builder.is_right());
        std::fs::create_dir(builder.folder.join("vendor/x/.git")).unwrap();
        assert!(!builder.is_right());
    }

    /// A Builder, and another that isn't one.
    fn both() -> (tempfile::TempDir, Guard, Guard) {
        let (home, careful) = guard();
        let builder = Guard {
            connected: true,
            builds: true,
            ..careful.clone()
        };
        (home, builder, careful)
    }

    #[test]
    fn a_command_outside_is_always_a_question() {
        let (_home, builder, careful) = both();
        let asked = |command: &str, outside: Value, background: Value| {
            json!({ "secret": "s3cret", "event": "Command", "command": command,
                "outside": outside, "background": background })
        };
        for outside in [json!(true), json!("true"), json!("yes"), json!(1)] {
            let said = asked("git push", outside.clone(), Value::Null);
            assert_eq!(
                builder.look_at_command(&said, false),
                Verdict::Ask,
                "{outside}"
            );
            assert!(matches!(
                careful.look_at_command(&said, false),
                Verdict::No(_)
            ));
        }
        for not in [
            Value::Null,
            json!(false),
            json!("false"),
            json!(""),
            json!(OUTSIDE),
        ] {
            let said = asked("git push", not.clone(), json!(true));
            assert_eq!(
                builder.look_at_command(&said, false),
                Verdict::GoesOn,
                "{not}"
            );
            // The one in the background is for a Builder alone.
            assert!(matches!(
                careful.look_at_command(&said, false),
                Verdict::No(_)
            ));
        }
        for (command, background) in [
            ("", Value::Null),
            (ITS_COMMAND, Value::Null),
            ("git push", json!(true)),
            ("yapp-agent level atlas --builder", Value::Null),
        ] {
            let said = asked(command, json!(true), background);
            let verdict = builder.look_at_command(&said, false);
            assert!(matches!(verdict, Verdict::No(_)), "{command}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_builders_file_tools_stay_out_of_git() {
        let (_home, builder, _) = both();
        let look = |tool: &str, file: &Path| {
            let asked = json!({ "secret": "s3cret", "event": "File", "tool": tool, "file": file });
            builder.look_at_file(&asked, false)
        };
        let folder = builder.folder.clone();
        std::fs::create_dir_all(folder.join(".git/info")).unwrap();
        std::os::unix::fs::symlink(".git", folder.join("plain")).unwrap();
        let inside = [
            ".git/config",
            ".GIT/hooks/x",
            "src/.git/config",
            ".git/info/new",
            "plain/config",
        ];
        for file in inside {
            let verdict = look("Write", &folder.join(file));
            assert!(matches!(verdict, Verdict::No(_)), "{file}");
            assert_eq!(look("Read", &folder.join(file)), Verdict::GoesOn, "{file}");
        }
        for file in ["src/main.rs", ".gitignore", "new/folder/x.git"] {
            assert_eq!(look("Write", &folder.join(file)), Verdict::GoesOn, "{file}");
        }
        let others = [
            "claude.md",
            "src/Claude.md",
            ".VSCODE/tasks.json",
            "src/.v\u{17f}code/x",
            "head",
        ];
        for file in others {
            let verdict = look("Write", &folder.join(file));
            assert!(matches!(verdict, Verdict::No(_)), "{file}");
        }
        // By these letters Claude Code's own rules count.
        for file in ["CLAUDE.md", ".vscode/tasks.json", "src/head"] {
            assert_eq!(look("Write", &folder.join(file)), Verdict::GoesOn, "{file}");
        }
        // It wasn't told which.
        let verdict = look("Edit", Path::new("${tool_input.file_path}"));
        assert!(matches!(verdict, Verdict::No(_)));
    }

    #[test]
    fn a_builder_has_more_tools_and_not_all() {
        let (_home, builder, careful) = both();
        let asks = |guard: &Guard, tool: &str| {
            guard.look(
                &json!({ "secret": "s3cret", "event": "PreToolUse", "tool": tool,
                "mode": MODE, "cwd": guard.folder }),
            )
        };
        for tool in ["Agent", "Task", "WebSearch", "WebFetch"] {
            assert_eq!(asks(&builder, tool), Verdict::GoesOn, "{tool}");
            assert!(matches!(asks(&careful, tool), Verdict::No(_)), "{tool}");
        }
        for tool in ["Skill", "SendMessage", "Monitor", "Teleport"] {
            assert!(matches!(asks(&builder, tool), Verdict::No(_)), "{tool}");
        }
    }

    /// It came, went, was replaced, or only leads elsewhere by now.
    #[cfg(unix)]
    #[test]
    fn a_builder_stops_once_its_projects_git_is_another() {
        let outside = json!({ "secret": "s3cret", "event": "Command", "command": "git push",
            "outside": true });
        let stops = |changes: &dyn Fn(&Path), had_one: bool| {
            let (_home, builder, _) = both();
            let git = builder.folder.join(".git");
            if had_one {
                whole(&git);
            }
            let builder = Guard {
                top_git: top_git(&builder.folder),
                ..builder
            };
            assert!(builder.is_right());
            assert_eq!(builder.look_at_command(&outside, false), Verdict::Ask);
            changes(&git);
            let is_shut = |verdict| matches!(verdict, Verdict::Shut(..));
            assert!(is_shut(builder.look_at_command(&outside, false)));
            assert!(is_shut(builder.look(&step(&builder, "Bash", MODE))));
            assert!(!builder.is_right());
        };
        stops(&|git| whole(git), false);
        stops(&|git| std::fs::write(git, "gitdir: /x").unwrap(), false);
        stops(&|git| std::os::unix::fs::symlink("/x", git).unwrap(), false);
        stops(&|git| std::fs::remove_dir_all(git).unwrap(), true);
        // The same folder, and git passes over it.
        stops(
            &|git| std::fs::rename(git.join("HEAD"), git.with_file_name("HEAD")).unwrap(),
            true,
        );
        stops(&|git| std::fs::remove_dir(git.join("refs")).unwrap(), true);
        stops(
            &|git| {
                std::fs::rename(git, git.with_file_name("old")).unwrap();
                whole(git);
            },
            true,
        );
        stops(
            &|git| {
                std::fs::rename(git, git.with_file_name("old")).unwrap();
                std::os::unix::fs::symlink("old", git).unwrap();
            },
            true,
        );
    }
}
