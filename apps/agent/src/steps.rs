//! What people see of the AI's steps: of what kind each is, and the file's name. Never a command,
//! what's in a file, or what came out: the hook doesn't even tell us those.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::deletes::Deletes;
use crate::settings::{EDIT_PAGE, READ_PAGE, TAKE_TASK, ours};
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    Open,
    Done,
    Failed,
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
    /// Our tool for pages that this step may call, until it does.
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
            may_call: is_page(kind).then(|| tool.to_owned()),
        });
        let over = |step: &Step| step.how != How::Open;
        while self.steps.len() > SHOWN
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

    /// Auto didn't let the step `id` run: its check said no, or didn't answer.
    pub fn stopped(&mut self, id: &str) {
        self.stopped += 1;
        if let Some(step) = self.steps.iter_mut().find(|step| step.id == id) {
            step.how = How::Stopped;
        }
    }

    /// The AI calls `tool`, one of ours for pages: the id of the step that it belongs to. Each step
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

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// The last ones, a line for each, and what Auto stopped of all. **What that was stands at the
    /// computer alone:** everybody in the channel reads this.
    pub fn shown(&self) -> String {
        let from = self.steps.len().saturating_sub(SHOWN);
        let lines = self.steps.iter().skip(from).map(Step::shown);
        let mut lines: Vec<_> = lines.collect();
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

fn is_page(kind: Kind) -> bool {
    matches!(kind, Kind::ReadPage | Kind::ChangePage)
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
        };
        let what = match (&self.file, self.kind) {
            (_, Kind::Run | Kind::ReadPage | Kind::ChangePage) => what.to_owned(),
            (Some(file), _) => format!("{what} `{file}`"),
            (None, _) => format!("{what} a file"),
        };
        let how = match self.how {
            How::Open if self.asked => ": the console asked for a yes",
            How::Open => " …",
            How::Done => " ✓",
            How::Failed => ": didn't work",
            How::Stopped => ": Auto stopped it",
            How::Over => ": not finished",
        };
        format!("- {what}{how}")
    }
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
