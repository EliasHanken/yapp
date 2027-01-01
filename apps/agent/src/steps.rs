//! What people see of the AI's steps: of what kind each is, and the file's name. Never a command,
//! what's in a file, or what came out: the hook doesn't even tell us those.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::deletes::Deletes;
use crate::settings::{
    ADD_PICTURE, ASK, EDIT_PAGE, MAKE_PAGE, READ_CHANNEL, READ_PAGE, SHOW, TAKE_TASK, ours,
};
use crate::tokens;

/// How many are shown.
const SHOWN: usize = 3;
/// How many files are named for one order. Whoever plants words in a file can have the AI touch
/// files by any name, and so carry some text out. This is where it ends.
const NAMED: usize = 40;
const NAME_CHARS: usize = 40;
const DELETES_ONE: &str = "to run a command that deletes a folder, or could";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Read,
    Change,
    Write,
    Run,
    /// A page in Docs. Never which one: not everybody in the channel may see it.
    ReadPage,
    ChangePage,
    MakePage,
    AddPicture,
    /// It says how its job stands. That isn't a step to show: the message says it anyway.
    Show,
    ReadChannel,
    /// A question to the other agent. It stands in the channel itself.
    Ask,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    Open,
    Done,
    Failed,
    /// A command that only looks, and came back with an error: often there's just nothing there.
    NoAnswer,
    /// Claude Code's check didn't let it run in Auto.
    Stopped,
    /// It's over, and nobody told us how: refused in the console, or cut off.
    Over,
}

struct Step {
    id: String,
    kind: Kind,
    file: Option<String>,
    /// Its command, if that deletes a folder, and which, as in "to delete the folder `old`".
    deletes: Option<(String, String)>,
    how: How,
    /// The console asked its person for a yes to it. Whether they gave it, nobody tells us.
    asked: bool,
    /// Our tool that this step may call, until it does.
    may_call: Option<String>,
}

/// The steps for one order, or for what somebody typed in the console.
#[derive(Default)]
pub struct Steps {
    /// Those that are open, and the last ones.
    steps: VecDeque<Step>,
    /// Which file a step is about can come before the step does: two hooks run side by side.
    files: HashMap<String, String>,
    /// The same for what a step deletes.
    deletes: HashMap<String, (String, String)>,
    named: HashSet<String>,
    /// How many Auto stopped.
    stopped: u32,
    /// Those that didn't only look, or weren't let: that can be known before the step itself is.
    no_looks: HashSet<String>,
}

impl Steps {
    /// Claude Code's `tool` begins. One of ours is no step to show.
    pub fn begins(&mut self, id: &str, tool: &str) {
        let Some(kind) = Kind::of(tool) else { return };
        // The same one again isn't good for another call.
        if self.steps.iter().any(|step| step.id == id) {
            return;
        }
        let file = self.files.remove(id);
        let deletes = self.deletes.remove(id);
        self.steps.push_back(Step {
            id: id.to_owned(),
            kind,
            file,
            deletes,
            how: How::Open,
            asked: false,
            may_call: is_ours(kind).then(|| tool.to_owned()),
        });
        let over = |step: &Step| step.how != How::Open;
        while self
            .steps
            .iter()
            .filter(|step| step.kind != Kind::Show)
            .count()
            > SHOWN
            && let Some(first) = self.steps.iter().position(over)
        {
            self.steps.remove(first);
        }
    }

    /// What people may read of `path`, as long as there's room for one more name.
    fn may_name(&mut self, path: &str, secrets: &[String]) -> Option<String> {
        let name = name_of(path, secrets)?;
        if !self.named.contains(&name) {
            if self.named.len() >= NAMED {
                return None;
            }
            self.named.insert(name.clone());
        }
        Some(name)
    }

    /// The step `id` is about the file at `path`. None of `secrets` is ever part of a name.
    pub fn is_about(&mut self, id: &str, path: &str, secrets: &[String]) {
        let Some(name) = self.may_name(path, secrets) else {
            return;
        };
        match self.steps.iter_mut().find(|step| step.id == id) {
            Some(step) => step.file = Some(name),
            None => {
                // Of a step that was refused nobody asks again.
                if self.files.len() >= NAMED {
                    self.files.clear();
                }
                self.files.insert(id.to_owned(), name);
            }
        }
    }

    /// The step `id` runs `command`, which deletes `what`, and its person is asked. None of
    /// `secrets` is ever part of a name.
    pub fn deletes(&mut self, id: &str, command: &str, what: &Deletes, secrets: &[String]) {
        let says = what.says(|name| Some(format!("`{}`", self.may_name(name, secrets)?)));
        let says = says.map_or_else(
            || DELETES_ONE.to_owned(),
            |says| format!("to delete {says}"),
        );
        let deletes = (command.to_owned(), says);
        match self.steps.iter_mut().find(|step| step.id == id) {
            Some(step) => step.deletes = Some(deletes),
            None => {
                if self.deletes.len() >= NAMED {
                    self.deletes.clear();
                }
                self.deletes.insert(id.to_owned(), deletes);
            }
        }
    }

    pub fn ended(&mut self, id: &str, well: bool) {
        let how = if well { How::Done } else { How::Failed };
        let step = self.steps.iter_mut().find(|step| step.id == id);
        // Of a step with a page we know better how it went.
        if let Some(step) = step.filter(|step| step.how != How::Failed) {
            step.how = how;
        }
    }

    /// Whether the step `id` runs a command. How it ended can come without what it is.
    pub fn is_a_command(&self, id: &str) -> bool {
        let mut steps = self.steps.iter();
        steps.any(|step| step.id == id && step.kind == Kind::Run)
    }

    /// The tool asked us about the step `id`, so it doesn't only look, whatever we answer. Or
    /// something refused it.
    pub fn is_no_look(&mut self, id: &str) {
        self.no_looks.insert(id.to_owned());
    }

    /// The step `id` of an agent that we started failed. **Not for a console**, where a command on
    /// its owner's list goes unasked too: here only those that look do.
    pub fn failed(&mut self, id: &str) {
        self.ended(id, false);
        if self.no_looks.contains(id) {
            return;
        }
        let step = self.steps.iter_mut().find(|step| step.id == id);
        if let Some(step) = step.filter(|step| step.kind == Kind::Run) {
            step.how = How::NoAnswer;
        }
    }

    /// Auto didn't let the step `id` run: its check said no, or didn't answer.
    pub fn stopped(&mut self, id: &str) {
        self.stopped += 1;
        if let Some(step) = self.steps.iter_mut().find(|step| step.id == id) {
            step.how = How::Stopped;
        }
    }

    /// For what the other agent asks or answers. The files that were named for the owner's last word
    /// still count: one word of theirs lets no more names out because two agents work on it.
    pub fn go_on(&mut self) {
        *self = Steps {
            named: std::mem::take(&mut self.named),
            ..Steps::default()
        };
    }

    /// The owner spoke, so as many files as ever may be named again.
    pub fn names_anew(&mut self) {
        self.named.clear();
    }

    /// The AI calls `tool`, one of ours that's a step: the id of the step that it belongs to. Each step
    /// is good for one call and only while it's open, so none from before a Stop, an order or a turn
    /// can count.
    pub fn calls(&mut self, tool: &str) -> Option<String> {
        let mut steps = self.steps.iter_mut();
        let step =
            steps.find(|step| step.how == How::Open && step.may_call.as_deref() == Some(tool))?;
        step.may_call = None;
        Some(step.id.clone())
    }

    /// The console asks for a yes to a step with `tool`. It doesn't say to which: that one is known
    /// by its `command`, if we're told that, or it's the last. What for, as in "to run a command",
    /// and whether something is deleted.
    pub fn asks(&mut self, tool: &str, command: &str) -> Option<(String, bool)> {
        let kind = Kind::of(tool)?;
        let open = |step: &&mut Step| step.how == How::Open && step.kind == kind;
        let count = self.steps.iter_mut().filter(open).count();
        let deletes = |step: &Step| step.deletes.as_ref().map(|(command, _)| command.clone());
        let is_it = |step: &Step| deletes(step).is_some_and(|its| its == command || count == 1);
        let mut steps = self.steps.iter_mut().rev().filter(open);
        if let Some(step) = steps.find(|step| is_it(step)) {
            step.asked = true;
            return step.deletes.clone().map(|(_, says)| (says, true));
        }
        let one_deletes = self
            .steps
            .iter_mut()
            .filter(open)
            .any(|step| step.deletes.is_some());
        let step = self.last_open(kind)?;
        step.asked = true;
        if one_deletes {
            // It may be that one.
            return Some((DELETES_ONE.to_owned(), true));
        }
        let file = step.file.as_ref().map(|file| format!("`{file}`"));
        let file = file.as_deref().unwrap_or("a file");
        let to = match kind {
            Kind::Read => format!("to read {file}"),
            Kind::Change => format!("to change {file}"),
            Kind::Write => format!("to write {file}"),
            Kind::Run => "to run a command".to_owned(),
            Kind::ReadPage => "to read a page".to_owned(),
            Kind::ChangePage => "to change a page".to_owned(),
            Kind::MakePage => "to make a page".to_owned(),
            Kind::AddPicture => "to add a picture to a page".to_owned(),
            Kind::Show => "to show how it stands".to_owned(),
            Kind::ReadChannel => "to read the channel".to_owned(),
            Kind::Ask => "to ask another agent".to_owned(),
        };
        Some((to, false))
    }

    /// The question about a step with `tool` was answered with no, by us.
    pub fn denied(&mut self, tool: &str) {
        if let Some(step) = Kind::of(tool).and_then(|kind| self.last_open(kind)) {
            step.how = How::Over;
        }
    }

    fn last_open(&mut self, kind: Kind) -> Option<&mut Step> {
        let mut last = self.steps.iter_mut().rev();
        last.find(|step| step.how == How::Open && step.kind == kind)
    }

    /// One that's open had a question, and may still wait for its answer.
    pub fn asked(&self) -> bool {
        let mut steps = self.steps.iter();
        steps.any(|step| step.how == How::Open && step.asked)
    }

    /// None goes on, as Claude Code goes on without them.
    pub fn all_over(&mut self) {
        let open = |step: &&mut Step| step.how == How::Open;
        for step in self.steps.iter_mut().filter(open) {
            step.how = How::Over;
        }
    }

    /// Whether the step `id` still goes on.
    pub fn goes_on(&self, id: &str) -> bool {
        let mut steps = self.steps.iter();
        steps.any(|step| step.id == id && step.how == How::Open)
    }

    pub fn is_open(&self) -> bool {
        self.steps.iter().any(|step| step.how == How::Open)
    }

    pub fn runs_a_command(&self) -> bool {
        let runs = |step: &Step| step.how == How::Open && step.kind == Kind::Run;
        self.steps.iter().any(runs)
    }

    /// Whether there's none to show.
    pub fn is_empty(&self) -> bool {
        self.steps.iter().all(|step| step.kind == Kind::Show)
    }

    /// The last ones, a line for each, and what Auto stopped of all. **What that was stands at the
    /// computer alone:** everybody in the channel reads this.
    pub fn shown(&self) -> String {
        let shows = self.steps.iter().filter(|step| step.kind != Kind::Show);
        let mut lines: Vec<_> = shows.rev().take(SHOWN).map(Step::shown).collect();
        lines.reverse();
        let how_many = match self.stopped {
            0 => return lines.join("\n"),
            1 => "one step".to_owned(),
            more => format!("{more} steps"),
        };
        lines.push(format!(
            "Auto stopped {how_many}. Which, only my console shows: type `/permissions` there, and \
             look under Recently blocked. Press r to let it try again, then Esc."
        ));
        lines.join("\n")
    }
}

fn is_ours(kind: Kind) -> bool {
    use Kind::{AddPicture, Ask, ChangePage, MakePage, ReadChannel, ReadPage, Show};
    let of_pages = matches!(kind, ReadPage | ChangePage | MakePage | AddPicture | Show);
    of_pages || matches!(kind, ReadChannel | Ask)
}

impl Kind {
    /// That of Claude Code's `tool`, if it's one to show.
    fn of(tool: &str) -> Option<Kind> {
        match tool {
            "Read" => Some(Kind::Read),
            "Edit" => Some(Kind::Change),
            "Write" => Some(Kind::Write),
            "Bash" => Some(Kind::Run),
            tool if tool == ours(READ_PAGE) => Some(Kind::ReadPage),
            tool if [EDIT_PAGE, TAKE_TASK].iter().any(|page| tool == ours(page)) => {
                Some(Kind::ChangePage)
            }
            tool if tool == ours(MAKE_PAGE) => Some(Kind::MakePage),
            tool if tool == ours(ADD_PICTURE) => Some(Kind::AddPicture),
            tool if tool == ours(SHOW) => Some(Kind::Show),
            tool if tool == ours(READ_CHANNEL) => Some(Kind::ReadChannel),
            tool if tool == ours(ASK) => Some(Kind::Ask),
            _ => None,
        }
    }
}

impl Step {
    fn shown(&self) -> String {
        let what = match self.kind {
            Kind::Read => "Reads",
            Kind::Change => "Changes",
            Kind::Write => "Writes",
            Kind::Run => "Runs a command",
            Kind::ReadPage => "Reads a page",
            Kind::ChangePage => "Changes a page",
            Kind::MakePage => "Makes a page",
            Kind::AddPicture => "Adds a picture",
            Kind::Show => "Shows how it stands",
            Kind::ReadChannel => "Reads the channel",
            Kind::Ask => "Asks another agent",
        };
        let what = match (&self.file, self.kind) {
            (_, kind) if kind == Kind::Run || is_ours(kind) => what.to_owned(),
            (Some(file), _) => format!("{what} `{file}`"),
            (None, _) => format!("{what} a file"),
        };
        if self.how == How::NoAnswer {
            return "- Looks something up: no answer".to_owned();
        }
        let how = match self.how {
            How::Open if self.asked => ": the console asked for a yes",
            How::Open => " …",
            How::Done => " ✓",
            How::Failed | How::NoAnswer => ": didn't work",
            How::Stopped => ": Auto stopped it",
            How::Over => ": not finished",
        };
        format!("- {what}{how}")
    }
}

/// Whether what came of a step says that a wall, a ban or a person refused it. Else it failed by
/// itself, or was cut off.
pub fn names_a_refusal(text: &str) -> bool {
    let text = text.to_lowercase();
    let words = [
        "operation not permitted",
        "denied",
        "was blocked",
        "are blocked",
        "permission settings",
        "outsideworkingdirectories",
    ];
    words.iter().any(|word| text.contains(word))
}

/// The last part of `path`, if everybody may read it: short, plain signs, and nothing that looks
/// like a token.
fn name_of(path: &str, secrets: &[String]) -> Option<String> {
    let name = path.rsplit('/').next().filter(|name| !name.is_empty())?;
    let plain = |c: char| c.is_alphanumeric() || " ._-+".contains(c);
    let secrets: Vec<&str> = secrets.iter().map(String::as_str).collect();
    let fits = name.chars().count() <= NAME_CHARS
        && name.chars().all(plain)
        && !tokens::looks_like_one(name, &secrets);
    fits.then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_it_deletes_is_named_as_often_as_files_are() {
        let mut steps = Steps::default();
        let mut named = 0;
        for n in 0..2 * NAMED {
            let id = n.to_string();
            steps.begins(&id, "Bash");
            let whole = vec![format!("word-{n}")];
            let what = Deletes {
                whole,
                ..Deletes::default()
            };
            steps.deletes(&id, "rm", &what, &[]);
            named += usize::from(steps.asks("Bash", "rm").unwrap().0.contains("word-"));
            steps.ended(&id, true);
        }
        assert_eq!(named, NAMED);
        steps.is_about("file", "one-more.txt", &[]);
        steps.begins("file", "Read");
        assert!(!steps.shown().contains("one-more"));
    }

    #[test]
    fn a_step_is_a_kind_and_a_name() {
        let mut steps = Steps::default();
        steps.is_about("1", "/Users/mira/shop/README.md", &[]);
        steps.begins("1", "Read");
        assert_eq!(steps.shown(), "- Reads `README.md` …");
        steps.ended("1", true);
        steps.begins("2", "Bash");
        steps.ended("2", false);
        steps.begins("3", "Edit");
        steps.is_about("3", "src/lib.rs", &[]);
        assert_eq!(
            steps.shown(),
            "- Reads `README.md` ✓\n- Runs a command: didn't work\n- Changes `lib.rs` …"
        );
        steps.begins("4", "Write");
        steps.begins("ours", "mcp__yapp__say");
        steps.all_over();
        assert_eq!(
            steps.shown(),
            "- Runs a command: didn't work\n- Changes `lib.rs`: not finished\n\
             - Writes a file: not finished"
        );
        assert!(!steps.is_open());
    }

    /// "Didn't work" would sound as if the job had failed.
    #[test]
    fn a_command_that_only_looked_and_failed_isnt_a_failure() {
        let mut steps = Steps::default();
        steps.begins("1", "Bash");
        steps.failed("1");
        // We were asked, so it could change something. That can come first.
        steps.is_no_look("2");
        steps.begins("2", "Bash");
        steps.failed("2");
        steps.begins("3", "Edit");
        steps.failed("3");
        assert_eq!(
            steps.shown(),
            "- Looks something up: no answer\n- Runs a command: didn't work\n\
             - Changes a file: didn't work"
        );
    }

    /// It would push out what people want to see.
    #[test]
    fn showing_how_it_stands_is_no_step_to_show() {
        let mut steps = Steps::default();
        steps.begins("0", "Bash");
        steps.ended("0", true);
        for id in ["1", "2", "3", "4"] {
            steps.begins(id, "mcp__yapp__show");
            assert_eq!(steps.calls("mcp__yapp__show").as_deref(), Some(id));
            assert!(steps.goes_on(id));
            steps.ended(id, true);
        }
        steps.begins("5", "mcp__yapp__make_page");
        steps.begins("6", "mcp__yapp__add_picture");
        assert_eq!(
            steps.shown(),
            "- Runs a command ✓\n- Makes a page …\n- Adds a picture …"
        );
    }

    #[test]
    fn what_auto_stopped_is_counted() {
        let mut steps = Steps::default();
        for id in ["1", "2"] {
            steps.begins(id, "Bash");
            steps.stopped(id);
        }
        assert!(!steps.is_open());
        let shown = steps.shown();
        assert!(shown.starts_with(
            "- Runs a command: Auto stopped it\n- Runs a command: Auto stopped it\n\
             Auto stopped 2 steps."
        ));
    }

    /// One that's still open is never forgotten, however many come after it.
    #[test]
    fn an_open_step_stays() {
        let mut steps = Steps::default();
        steps.begins("long", "Bash");
        for n in 0..10 {
            let id = n.to_string();
            steps.begins(&id, "Read");
            steps.ended(&id, true);
        }
        assert!(steps.is_open() && steps.runs_a_command());
        assert_eq!(steps.shown().lines().count(), SHOWN);
        steps.ended("long", true);
        assert!(!steps.is_open());
    }

    #[test]
    fn a_question_is_about_the_last_step_of_its_kind() {
        let mut steps = Steps::default();
        steps.begins("1", "Write");
        steps.is_about("1", "/shop/birds.txt", &[]);
        steps.begins("2", "Bash");
        assert_eq!(steps.asks("Write", "").unwrap().0, "to write `birds.txt`");
        assert!(steps.asked());
        assert_eq!(
            steps.shown(),
            "- Writes `birds.txt`: the console asked for a yes\n- Runs a command …"
        );
        steps.ended("1", true);
        assert!(!steps.asked());
        assert_eq!(steps.asks("Bash", "").unwrap().0, "to run a command");
        steps.denied("Bash");
        assert!(!steps.asked() && !steps.is_open());
        assert_eq!(steps.asks("mcp__yapp__say", ""), None);
    }

    #[test]
    fn a_name_that_says_more_than_a_name_isnt_shown() {
        let secrets = ["th3-secret".to_owned()];
        let long = "a".repeat(NAME_CHARS + 1);
        let key = format!("ghp_{}", "T3st0nlyN0tReal42q8Zr");
        for path in [
            "/shop/@everyone",
            "/shop/a`b",
            "/shop/a\nb",
            "/shop/[here](x)",
            "/shop/th3-secret.txt",
            "/shop/https:",
            "/shop/a\u{202e}b",
            "/shop/",
            "",
            &format!("/shop/{long}"),
            &format!("/shop/{key}"),
        ] {
            assert_eq!(name_of(path, &secrets), None, "{path:?}");
        }
        for name in ["my notes.md", ".env.example", "blåbær.txt", "Cargo.toml"] {
            assert_eq!(
                name_of(&format!("/shop/{name}"), &secrets).as_deref(),
                Some(name)
            );
        }
    }

    #[test]
    fn so_many_files_have_a_name_and_no_more() {
        let mut steps = Steps::default();
        for n in 0..NAMED + 5 {
            steps.begins(&n.to_string(), "Read");
            steps.is_about(&n.to_string(), &format!("/shop/{n}.txt"), &[]);
            steps.ended(&n.to_string(), true);
        }
        assert!(!steps.shown().contains('`'), "{}", steps.shown());
        // One that was named before still is.
        steps.begins("again", "Read");
        steps.is_about("again", "/shop/1.txt", &[]);
        assert!(steps.shown().ends_with("- Reads `1.txt` …"));
    }
}
