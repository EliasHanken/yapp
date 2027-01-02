//! Every word that people read of a job. Results first: what comes, how far it is, what came of it.
//! Never a command or a tool's name, and a file's only where the AI says what comes and what came.

use std::time::Duration;

use yapp_domain::DocId;

use super::{By, Ended, How, Job, Outcome, Theirs, Why};
use crate::command::{Does, Program, Use};
use crate::plans::ends_with_steps;

/// The most steps that are shown. The others are counted.
const STEPS: usize = 6;

/// What goes on besides the plan.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Beside {
    /// How many helpers work.
    pub helpers: usize,
    /// It waits for its owner's yes, at its computer.
    pub asks: bool,
    /// Orders that wait for this one's end.
    pub waiting: usize,
}

/// The message that changes while it works.
pub fn work(job: &Job, took: Duration, beside: Beside) -> String {
    let mut lines = vec![promise(job)];
    lines.extend(steps(job));
    if let Some(ready) = &job.ready {
        lines.push(format!("Ready to look at: {}", ready.as_str()));
    }
    if beside.asks {
        lines.push("**Waits for a yes, at my computer**".to_owned());
    }
    lines.push(foot(job, took, beside));
    lines.join("\n")
}

/// The same once the job has a tab, called `title`: the plan stands there.
pub fn on_a_tab(job: &Job, took: Duration, beside: Beside, title: &str) -> String {
    let mut lines = vec![promise(job)];
    if beside.asks {
        lines.push("**Waits for a yes, at my computer**".to_owned());
    }
    let foot = foot(job, took, beside);
    lines.push(format!("{foot} · watch it on the tab **{title}**"));
    lines.join("\n")
}

/// `how` a job with a tab ended.
pub fn stays_on_the_tab(how: &str, title: &str) -> String {
    format!("{how} It's on the tab **{title}**.")
}

fn promise(job: &Job) -> String {
    let Some(promise) = &job.promise else {
        return "On it.".to_owned();
    };
    format!("{} {}", sentence(&promise.will), sentence(&promise.you_get))
}

fn sentence(text: &Theirs) -> String {
    let text = text.as_str();
    match text.ends_with(['.', '!', '?', '…']) {
        true => text.to_owned(),
        false => format!("{text}."),
    }
}

fn steps(job: &Job) -> Vec<String> {
    let all = &job.steps;
    let now = all.iter().position(|step| step.how != How::Past);
    // The last one it's past, too.
    let from = now.unwrap_or(all.len()).saturating_sub(1);
    let from = from.min(all.len().saturating_sub(STEPS));
    let line = |step: &super::Step| {
        let title = step.title.as_str();
        match step.how {
            _ if step.failed => format!("✗ {title} (didn't work)"),
            How::Past => format!("✓ {title}"),
            How::Now => format!("**… {title}**"),
            How::Open => format!("○ {title}"),
        }
    };
    let mut lines: Vec<_> = all.iter().skip(from).take(STEPS).map(line).collect();
    if all.len() > STEPS {
        lines.push(format!("and {} more", all.len() - STEPS));
    }
    lines
}

fn foot(job: &Job, took: Duration, beside: Beside) -> String {
    let past = job.steps.iter().filter(|step| step.is_done());
    let mut parts = Vec::new();
    if !job.steps.is_empty() {
        parts.push(format!("{} of {}", past.count(), job.steps.len()));
    }
    parts.push(time(took));
    match beside.helpers {
        0 => {}
        1 => parts.push("1 is helping".to_owned()),
        more => parts.push(format!("{more} are helping")),
    }
    match beside.waiting {
        0 => {}
        1 => parts.push("1 message of yours waits".to_owned()),
        more => parts.push(format!("{more} messages of yours wait")),
    }
    parts.join(" · ")
}

pub fn time(took: Duration) -> String {
    let some = |many: u64, one: &str| match many {
        1 => format!("1 {one}"),
        many => format!("{many} {one}s"),
    };
    let minutes = took.as_secs() / 60;
    match (minutes / 60, minutes % 60) {
        (0, 0) => "under a minute".to_owned(),
        (0, minutes) => some(minutes, "minute"),
        (hours, 0) => some(hours, "hour"),
        (hours, minutes) => format!("{} {}", some(hours, "hour"), some(minutes, "minute")),
    }
}

/// The one word for how a job ended.
pub fn word(ended: Ended) -> &'static str {
    match ended {
        Ended::Done => "Done",
        Ended::NeedsYou => "Needs you",
        Ended::NotFinished => "Not finished",
        Ended::Stopped => "Stopped",
        Ended::CutOff => "Cut off",
    }
}

/// What becomes of the message that changed, once the job is over. `no` is what wasn't allowed, if
/// no result says it.
pub fn over(ended: Ended, took: Duration, no: Option<&str>) -> String {
    let word = word(ended);
    let after = match took.as_secs() {
        0..60 => "less than a minute".to_owned(),
        _ => time(took),
    };
    match (ended, no) {
        (Ended::Done, _) => format!("{word} in {}.", time(took)),
        (Ended::Stopped, _) => {
            format!("{word} after {after}. What it made so far is still there.")
        }
        (Ended::NotFinished, Some(no)) => format!("{word}, after {after}. {no}"),
        (Ended::NeedsYou | Ended::NotFinished | Ended::CutOff, _) => {
            format!("{word}, after {after}.")
        }
    }
}

/// How it ended, if somebody other than its owner stopped all agents.
pub fn stopped_by(by: &str, took: Duration) -> String {
    let how = over(Ended::Stopped, took, None);
    format!("{how} {by} stopped all agents here.")
}

/// At the computer: all agents are stopped, `by` somebody else or its owner.
pub fn all_stopped(by: Option<&str>, lasts: bool) -> String {
    match (by, lasts) {
        (None, _) => {
            "You stopped all your agents, so this one stops. New orders go in as always.".to_owned()
        }
        (Some(by), true) => format!(
            "{by} stopped all agents in this community. This one begins nothing until they're turned on again."
        ),
        (Some(by), false) => {
            format!("{by} stopped all agents in this community. They're turned on again by now.")
        }
    }
}

/// The top of its page if there's no result.
pub fn on_a_page_without_a_result(ended: Ended) -> String {
    format!("**{}.** The channel says why.", word(ended))
}

/// What a question of the AI's that got a no comes to.
pub const NO_TO_A_COMMAND: &str = "You said no to a command, so that part isn't done.";
pub const NO_ANSWER: &str = "Nobody said yes to a command, so that part isn't done.";
pub const TOO_LONG_TO_ASK: &str = "A command was too long to show you, so it didn't run that way.";
pub const NO_TO_A_PAGE: &str = "You said no to a page, so that one isn't made.";
pub const NO_ANSWER_TO_A_PAGE: &str = "Nobody said yes to a page, so that one isn't made.";

/// At the computer, of a question that the AI doesn't wait for any more.
pub const GIVEN_UP: &str = "The AI didn't wait for this any longer, so nothing comes of it.";

/// The same after a Stop in YAPP.
pub const STOPPED_BEFORE: &str = "You said stop, so nothing comes of this question.";

/// The same, if somebody else stopped all agents.
pub const STOPPED_BY_OTHERS: &str = "All agents were stopped, so nothing comes of this question.";

/// Why each step is refused by now, as a console says it (`told`). Here it's no console.
pub fn refuses_all(told: &str) -> String {
    told.replace("My console", "My program")
        .replace("my console", "my program")
}

/// What a result begins with, in the message and on the page. Nothing if what was asked is done.
/// `needs_you` is what the AI waits for. `no` is what the program knows of what wasn't allowed: it
/// holds whatever the AI says.
pub fn begins_with(needs_you: Option<&str>, no: Option<&str>, not_done: bool) -> Option<String> {
    let ended = Ended::with_a_result(needs_you.is_some(), not_done, no.is_some());
    match ended {
        Ended::NeedsYou => needs_you.map(|needs| format!("**{}:** {needs}", word(ended))),
        Ended::NotFinished => Some(match no {
            Some(no) => format!("{NOT_ALL_DONE} {no}"),
            None => NOT_ALL_DONE.to_owned(),
        }),
        Ended::Done | Ended::Stopped | Ended::CutOff => None,
    }
}

/// What `outcome` begins with. `no` as in [`begins_with`].
pub fn begins(outcome: &Outcome, no: Option<&str>) -> Option<String> {
    let needs_you = outcome.needs_you.as_ref().map(Theirs::as_str);
    begins_with(needs_you, no, outcome.not_done.is_some())
}

const NOT_ALL_DONE: &str = "**Not all of it is done.**";

/// The result, in a message of its own. `name` is the agent's, and `no` as in [`begins_with`].
pub fn result(job: &Job, outcome: &Outcome, name: &str, no: Option<&str>) -> String {
    let needs_you = outcome.needs_you.as_ref().map(Theirs::as_str);
    let begins = begins(outcome, no)
        .map(|begins| format!("{begins}\n\n"))
        .unwrap_or_default();
    let mut lines = Vec::new();
    if let Some(not_done) = outcome.not_done.as_ref().map(Theirs::as_str) {
        lines.push(format!("Not done: {not_done}"));
    }
    // Else it's at the top.
    if let Some(no) = no.filter(|_| needs_you.is_some()) {
        lines.push(format!("Not done: {no}"));
    }
    if let Some(place) = &outcome.place {
        lines.push(format!("Where: {}", place.as_str()));
    }
    for decided in &outcome.decided_for_you {
        lines.push(format!("Decided for you: {}", decided.as_str()));
    }
    for check in &job.checks {
        let by = match &check.by {
            By::Program => "yapp-agent",
            By::Agent(name) | By::Person(name) => name,
        };
        lines.push(format!("Checked: {}, by {by}", check.what));
    }
    lines.push(match &outcome.not_checked {
        Some(open) => format!("Not checked: {}", open.as_str()),
        None if begins.is_empty() => format!("{name} says it left nothing open."),
        None => format!("Not checked: nothing that {name} knows of."),
    });
    format!("{begins}{}\n\n{}", outcome.what.as_str(), lines.join("\n"))
}

/// Under a [`result`] that's cut.
pub const ON_THE_PAGE: &str = "The whole of it is on the page.";

/// A Build that it may not do.
pub const CANT_BUILD: &str = "I can only read for now, so I build nothing. My computer says why.";

/// Under each plan, and under nothing else that it says. An answer could end with a mere "Shall I?", and
/// would be taken for a plan that was forgotten ([`Plans::sees`](crate::plans::Plans::sees)).
pub const SHALL_I: &str = "Shall I build this?";
/// Under what was to be a plan. All of it was read, so whoever answers it with Build gives an order like
/// any other.
const NO_PLAN: &str =
    "I can't build from this, as it doesn't end with its steps. Ask me for a plan again.";
/// Under a plan that's cut. Nobody read its end, and the AI still knows it, so a Build that answers this
/// starts nothing ([`Plans::sees`](crate::plans::Plans::sees)).
pub const CUT: &str =
    "I can't build from this, as it's too long to show whole. Ask me for a shorter plan.";
/// To a Build that answers something else, or a plan that isn't as it was.
pub const ASK_ANEW: &str = "That isn't a plan that I can build from: it was changed or deleted, or it \
    isn't mine, or not for you. I started nothing. Ask me for a plan again.";

/// What's said of a plan, and whether one can build from it.
pub fn plan(said: &Theirs, is_whole: bool) -> (String, bool) {
    let (under, is_one) = match ends_with_steps(said.as_str()) {
        _ if !is_whole => (CUT, false),
        true => (SHALL_I, true),
        false => (NO_PLAN, false),
    };
    (format!("{}\n\n{under}", said.as_str()), is_one)
}

/// What an agent has in place of what it should.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Instead {
    /// Somebody chose that with their order. Else it should have had its usual one.
    pub was_chosen: bool,
    pub is_usual: bool,
}

impl Instead {
    fn takes(self) -> &'static str {
        if self.is_usual {
            "my usual one"
        } else {
            "another one"
        }
    }
}

/// The model that it works with isn't the one that somebody chose, or its usual one. Everybody in the
/// channel reads this, and what there is to choose from is for its owner alone, so it names none.
pub fn another_model(instead: Instead) -> String {
    let wanted = match instead.was_chosen {
        true => "the model you chose",
        false => "my usual model",
    };
    format!("I can't take {wanted}, so I take {}.", instead.takes())
}

/// The same of how hard it thinks.
pub fn another_effort(instead: Instead) -> String {
    let wanted = match instead.was_chosen {
        true => "at the level you chose",
        false => "at my usual level",
    };
    format!("I can't think {wanted}, so I take {}.", instead.takes())
}

/// What the AI is told of what it says.
pub const SEEN: &str = "Your person sees it.";

/// It ended and never said what came of it.
pub fn no_result(last_words: Option<&Theirs>) -> String {
    let over = "It's over, but I didn't write down what came of it.";
    match last_words {
        Some(words) => format!("{over} My last words were:\n\n{}", words.as_str()),
        None => over.to_owned(),
    }
}

pub fn cant_go_on(why: &str) -> String {
    format!("I can't go on: {why} What I made so far is still there.")
}

/// What's said of `why` in place of a result.
pub fn why(why: Why) -> String {
    match why {
        Why::Instead(said) | Why::Itself(said) => said,
        Why::Unsafe(why) => format!("I can't go on. {why} What I made so far is still there."),
    }
}

pub const DIED: &str = "the AI on my computer ended in the middle.";
pub const WONT_START: &str = "the AI on my computer doesn't start. It says there why.";
pub const REFUSED: &str = "the AI won't do this one.";
/// Its folder can't be looked through in time. Another try may do.
pub const FOLDER_TOO_BIG: &str = "looking through my folder for new git folders takes too long. My \
    computer says what helps. Or write to me again in a minute.";
pub const TOO_LONG: &str = "this was too long for one go. Write to me and I take it up from here.";
/// Of the kind that no result silences, like the next one.
pub const LEFT_ITS_WALLS: &str = "The AI on my computer switched to a way of working that I don't \
    allow, so I ended it.";
/// What a job comes to after [`refuses_all`], also if its last step was over by then.
pub const REFUSED_ALL: &str = "Something isn't right on my computer, so my program refuses my steps now. \
    The channel says what.";

/// At the end of a job, where names came along that no wall holds.
pub const CAME_ALONG: &str = "Files that can steer your tools are new in my folder or changed, such as notes \
    for AIs or an editor's settings. My computer says which. Look at them before you open the folder.";

/// To the message of a job that was going on when the program ended.
pub fn cut_off(ago: Duration) -> String {
    let ago = time(ago);
    format!(
        "Cut off: my program ended in the middle. I began this {ago} ago. Write to me and I take \
         it up from here."
    )
}

/// The same while its program still can.
pub const CLOSED: &str = "Closed: my program was ended at my computer. Once it's back, write to me \
    and I take it up from here.";

pub fn paused(without: Duration) -> String {
    let without = time(without);
    format!(
        "Paused: I didn't hear from YAPP for {without}, so you couldn't have stopped me. Write to \
         me and I take it up from here."
    )
}

pub fn changed(job: &Job) -> String {
    format!("It'll be something else than I said. {}", promise(job))
}

pub fn ready(what: &Theirs) -> String {
    format!("There's something to look at: {}", what.as_str())
}

/// What the channel reads of a question. What it is stands at the computer alone: everybody reads
/// this.
pub fn asks(owner: &str) -> String {
    format!(
        "I need a yes from {owner}, at my computer: I'd like to run a command there, once. The \
         command stands there. Without an answer in 10 minutes I go on without it."
    )
}

/// The question itself, at the computer, of a command that can reach what `reaches` says: what it `does` as far as we know it, what the AI says that
/// it's for, and what it can reach. Then `command` as it would run. If all that it does is told, that
/// comes beside the question instead, for those who want to see it.
pub fn asks_here(
    name: &str,
    does: &Does,
    what_for: Option<&str>,
    command: &Marked,
    reaches: &str,
) -> (String, Option<String>) {
    let name = quoted(name);
    let (wants, is_all) = wants(does);
    let mut said = format!("\n{name} wants to {wants}\n");
    if let Some(what_for) = what_for {
        said += &format!(
            "Why, in the words of {name} and not ours, each line after a >:\n\n{}\n\n",
            in_its_words(what_for)
        );
    }
    said += reaches;
    let rows = command.told();
    match is_all {
        true => (said, Some(rows)),
        false => (format!("{said}\n{rows}\n"), None),
    }
}

/// What holds for every command, whatever it says of itself. None is asked about before each of these
/// walls was tried on this computer, and held.
pub const REACHES: &str = "It can change only its folder and temporary files, and that can't be undone \
    from here. It has no internet, and can't read your other files in your home folder.";

/// What it does, after "wants to", and whether that's all of it.
fn wants(does: &Does) -> (String, bool) {
    match does {
        Does::OnlyLooks => ("look at files in its folder.".to_owned(), true),
        Does::Unclear => (
            "run a command. We can't tell what it does.".to_owned(),
            false,
        ),
        Does::Changes { changes, deletes } => to_files(changes, deletes),
        Does::Partly {
            changes,
            deletes,
            programs,
            unclear,
        } => {
            let mut told = Vec::new();
            if !changes.is_empty() || !deletes.is_empty() {
                told.push(to_files(changes, deletes).0);
            }
            if !programs.is_empty() {
                let begins = if told.is_empty() {
                    ""
                } else {
                    "It also wants to "
                };
                told.push(format!("{begins}{}", starts(programs)));
            }
            if !unclear.is_empty() {
                let programs = names(unclear).0;
                told.push(format!("The rest we can't tell for certain: {programs}."));
            }
            (told.join(" "), false)
        }
    }
}

/// What it does to files, and whether that's all of them.
fn to_files(changes: &[String], deletes: &[String]) -> (String, bool) {
    let named = [("delete", deletes), ("make or change", changes)];
    let named = named.iter().filter(|(_, files)| !files.is_empty());
    let told: Vec<_> = named.map(|(what, files)| (what, names(files))).collect();
    let is_all = told.iter().all(|(_, (_, is_all))| *is_all);
    let told: Vec<_> = told
        .iter()
        .map(|(what, (names, _))| format!("{what} {names}"))
        .collect();
    (format!("{}, in its folder.", told.join(", and ")), is_all)
}

/// What it starts, and what's known of that.
fn starts(programs: &[Program]) -> String {
    let (mut other, mut inside, mut told) = (Vec::new(), Vec::new(), Vec::new());
    let (mut of_the_project, mut of_git) = (false, false);
    for program in programs {
        match program {
            Program::Named(name) => other.push(name.clone()),
            Program::InTheFolder(file) => inside.push(file.clone()),
            Program::Tool { name, to } => {
                let is_projects = matches!(to, Use::Tests | Use::Script(_));
                of_the_project |= is_projects;
                of_git |= !is_projects;
                let to = used_to(to);
                let to = format!("{to}, with {}", quoted(name));
                if !told.contains(&to) {
                    told.push(to);
                }
            }
        }
    }
    let unknown = [other.as_slice(), &inside].concat();
    if !other.is_empty() {
        let what = match other.len() {
            1 => "start another program:",
            _ => "start other programs:",
        };
        told.push(format!("{what} {}", names(&other).0));
    }
    if !inside.is_empty() {
        let what = "start something from its folder, which it may have written:";
        told.push(format!("{what} {}", names(&inside).0));
    }
    let mut said = format!("{}.", told.join(", and "));
    if of_the_project {
        said += " What runs is up to the project's own files, which it may have changed.";
    }
    if of_git {
        said += " The project's own settings can make \"git\" do more than that.";
    }
    if !unknown.is_empty() {
        let what = match (unknown.len(), unknown.len() == programs.len()) {
            (1, true) => "it does".to_owned(),
            (1, false) => format!("{} does", names(&unknown).0),
            (_, true) => "these do".to_owned(),
            (_, false) => format!("{} do", names(&unknown).0),
        };
        said += &format!(" We can't tell what {what}.");
    }
    said
}

fn used_to(to: &Use) -> String {
    let words = match to {
        Use::Tests => "run the project's tests",
        Use::Script(name) => return format!("run {} of the project", quoted(name)),
        Use::Looks => "look at what changed in the project",
        Use::Keeps => "put changes into the project's history on this computer",
        Use::Discards => "throw away changes in the project that may be kept nowhere else",
        Use::Cleans { ignored: false } => "delete files that \"git\" doesn't keep",
        Use::Cleans { ignored: true } => {
            "delete files that \"git\" doesn't keep, also those it was told to leave out, such as .env"
        }
        Use::Sends { can_replace: false } => "send the project's changes to where its settings say",
        Use::Sends { can_replace: true } => {
            "send the project's changes to where its settings say, where it can replace or delete what's there"
        }
    };
    words.to_owned()
}

/// The first few of `all`, and whether nothing of them is left out.
pub(super) fn names(all: &[String]) -> (String, bool) {
    const SHOWN: usize = 4;
    let first: Vec<_> = all.iter().take(SHOWN).map(|name| quoted(name)).collect();
    let first = first.join(", ");
    let is_all = all.len() <= SHOWN && all.iter().all(|name| name.chars().count() <= QUOTED);
    match all.len().checked_sub(SHOWN).filter(|more| *more > 0) {
        Some(more) => (format!("{first} and {more} more"), is_all),
        None => (first, is_all),
    }
}

/// The same for a page that the AI would like to make.
pub fn asks_for_a_page(owner: &str) -> String {
    format!(
        "I need a yes from {owner}, at my computer: I'd like to make a page in Docs. Its title \
         stands there. Without an answer in 10 minutes I go on without it."
    )
}

/// `title` is what the AI calls it.
pub fn asks_for_a_page_here(name: &str, title: &str, inside: &Inside, letters: usize) -> String {
    let (name, title, page) = (quoted(name), titled(title), inside.page);
    let parent = titled(&inside.title);
    let who = match &inside.who {
        Some(who) => format!("Who sees that one, and this one with it: {who}."),
        None => {
            "Whoever sees that one sees it too. This YAPP server is too old to say who that is."
                .to_owned()
        }
    };
    format!(
        "\n{name} would like to make a page in Docs, called:\n\n{title}\n\nIt goes inside this one, {page}:\n\n{parent}\n\n{who}\n\
         It has {letters} letters. What stands after | or + is a title, and may be anybody's words. \
         On no, {name} goes on without it."
    )
}

/// Where a page of the AI's own goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inside {
    pub page: DocId,
    pub title: String,
    /// Who sees that one, in our words. A server that's too old doesn't say it.
    pub who: Option<String>,
}

/// So much of a title is shown where a yes is asked for.
const TITLE_SHOWN: usize = 100;

/// A title in rows of its own, each marked: anybody may have written it, so it never stands in a
/// sentence of ours, where it could go on with it.
pub fn titled(title: &str) -> String {
    let rows = Marked::new(&cut(title, TITLE_SHOWN)).map(|title| title.rows.join("\n"));
    rows.unwrap_or_else(|| "| ?".to_owned())
}

/// What it says of something of its own, on one line of its own words. Not in rows like a command's or a
/// title's: it could be taken for more of that.
pub(super) fn in_its_words(text: &str) -> String {
    let rows = titled(text);
    let rows = rows.lines().filter_map(|row| row.get(2..));
    rows.map(|row| format!("> {row}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// So much of a name is shown inside a sentence.
const QUOTED: usize = 60;

/// A name inside a sentence of ours: it's short, and can't end its own quotes.
pub fn quoted(name: &str) -> String {
    format!("\"{}\"", plainly(&cut(name, QUOTED)).replace('"', "'"))
}

/// `title` in one line, of `most` characters.
fn cut(title: &str, most: usize) -> String {
    let short = title.chars().take(most);
    let short: String = short
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    match title.chars().nth(most) {
        Some(_) => format!("{short}..."),
        None => short,
    }
}

/// Before a question, if the last one ended without an answer.
pub const A_NEW_ONE: &str = "\nThe question before ended by itself. This is a new one:\n";

/// Under a question once it can be answered. With a `number` its yes is one for this one alone.
pub fn may_it(number: Option<u32>, is_behind: bool) -> String {
    let see = if is_behind {
        ", s shows the command"
    } else {
        ""
    };
    match number {
        Some(number) => format!("May it? For yes type: y {number}   For no: Enter{see}"),
        None => format!("May it? [y/N{see}]"),
    }
}

/// Whether `line` asks for what's behind the question.
pub fn wants_to_see(line: &str) -> bool {
    matches!(line.trim().to_lowercase().as_str(), "s" | "show")
}

/// Whether `line` is a yes or a no. Nothing if it's a yes for another question than `number`.
pub fn is_a_yes(line: &str, number: Option<u32>) -> Option<bool> {
    let line = line.trim().to_lowercase();
    let mut words = line.split_whitespace();
    if !matches!(words.next(), Some("y" | "yes")) {
        return Some(false);
    }
    let rest: Vec<_> = words.collect();
    match (number, rest.as_slice()) {
        (None, []) => Some(true),
        (Some(number), [one]) if **one == number.to_string() => Some(true),
        (Some(_), _) => None,
        (None, _) => Some(false),
    }
}

/// A command for its person to read, so that none of it can hide or look like words of ours.
#[derive(Debug, PartialEq, Eq)]
pub struct Marked {
    rows: Vec<String>,
    lines: usize,
}

/// What's on a screen at once, with our own words. More would push its beginning away.
const ROWS: usize = 16;
/// How much of it stands in a row, in a window as wide as most.
const COLUMNS: usize = 72;
/// The longest that one character is shown as: `\u{10ffff}`.
const LONGEST: usize = 10;

/// How much of it fits in a row of a window that's `wide`, or 0 where nobody knows. So that no terminal
/// breaks a row by itself, where no mark would stand. Nothing where not even one character fits.
fn fits(wide: u16) -> Option<usize> {
    if wide == 0 {
        return Some(COLUMNS);
    }
    // Beside our mark and its space. The last column stays free: some break a row once it's full.
    let left = usize::from(wide).saturating_sub(3);
    (left >= LONGEST).then(|| left.min(COLUMNS))
}

/// How wide the window is where questions are asked.
fn window() -> u16 {
    #[cfg(unix)]
    let wide = rustix::termios::tcgetwinsize(std::io::stderr()).map_or(0, |size| size.ws_col);
    #[cfg(not(unix))]
    let wide = 0;
    wide
}

impl Marked {
    /// For the window as it is now. Nothing if it's too long to be read there.
    pub fn new(command: &str) -> Option<Marked> {
        Marked::in_rows_of(fits(window())?, command)
    }

    fn in_rows_of(columns: usize, command: &str) -> Option<Marked> {
        let mut rows = Vec::new();
        let mut lines = 0;
        for line in command.split('\n') {
            lines += 1;
            let (mut row, mut wide) = (String::from("| "), 0);
            for c in line.chars() {
                let shown = in_plain_sight(c);
                // One that isn't ASCII can take the room of two.
                let takes = shown.chars().map(|c| if c.is_ascii() { 1 } else { 2 });
                let takes: usize = takes.sum();
                if wide + takes > columns {
                    rows.push(std::mem::replace(&mut row, String::from("+ ")));
                    wide = 0;
                }
                row += &shown;
                wide += takes;
            }
            rows.push(row);
            if rows.len() > ROWS {
                return None;
            }
        }
        Some(Marked { rows, lines })
    }

    pub(super) fn rows(&self) -> String {
        self.rows.join("\n")
    }

    /// The rows, and how many lines they are.
    pub(super) fn told(&self) -> String {
        let lines = match self.lines {
            1 => "1 line".to_owned(),
            lines => format!("{lines} lines"),
        };
        format!(
            "The command has {lines}. Each begins with | here, and goes on with +:\n\n{}",
            self.rows()
        )
    }
}

/// `text` of one line, so that it's read as it is.
pub fn plainly(text: &str) -> String {
    text.chars().map(in_plain_sight).collect()
}

/// `c` itself if it's ASCII or a letter of Europe's Latin alphabets, and its number for all else. That
/// could look like a sign of the shell, as the clicks among the Latin letters do, be unseen,
/// stand on another letter, or turn the order around in which a line is drawn, as Hebrew and Arabic
/// letters do by themselves.
fn in_plain_sight(c: char) -> String {
    let is_latin = matches!(c, '\u{c0}'..='\u{17f}' | '\u{1e00}'..='\u{1eff}') && c.is_alphabetic();
    match c == ' ' || c.is_ascii_graphic() || is_latin {
        true => c.to_string(),
        false => c.escape_unicode().to_string(),
    }
}

/// To "how are we doing?", from what's known here. `silent` is how long nothing came from the AI.
pub fn how_it_is(job: Option<&Job>, took: Duration, beside: Beside, silent: Duration) -> String {
    let Some(job) = job else {
        return "Nothing runs. Write to me what you'd like.".to_owned();
    };
    let of = |how: How| job.steps.iter().filter(move |step| step.how == how);
    let (failed, past): (Vec<_>, Vec<_>) = of(How::Past).partition(|step| step.failed);
    let titles = |steps: &[&super::Step]| {
        let titles = steps.iter().map(|step| step.title.as_str());
        titles.collect::<Vec<_>>().join(", ")
    };
    let mut lines = vec![promise(job)];
    if !past.is_empty() {
        lines.push(format!("Behind me: {}", titles(&past)));
    }
    if !failed.is_empty() {
        lines.push(format!("Didn't work: {}", titles(&failed)));
    }
    // With helpers there can be several.
    let now: Vec<_> = of(How::Now).collect();
    if !now.is_empty() {
        lines.push(format!("Now: {}", titles(&now)));
    }
    if let Some(ready) = &job.ready {
        lines.push(format!("Ready to look at: {}", ready.as_str()));
    }
    if beside.asks {
        lines.push("Waits for you: a yes, at my computer".to_owned());
    }
    lines.push(foot(job, took, beside));
    if silent >= Duration::from_mins(1) {
        lines.push(format!("Last sign of life {} ago", time(silent)));
    }
    lines.join("\n")
}

/// The steps themselves, for the owner who asked.
pub fn the_work(steps: &str) -> String {
    match steps.is_empty() {
        true => "There's no step to show.".to_owned(),
        false => format!("The last steps:\n{steps}"),
    }
}

pub fn whose(owner: &str) -> String {
    format!("I work for {owner}. What others write is no order to me.")
}

pub const NOTHING_RUNS: &str = "Nothing runs, so there's nothing to stop.";
pub const STOPPED_EARLY: &str = "Stopped.";
pub const PASSED_ON: &str = "That's passed on from elsewhere, so I don't take it as your word.";
pub const CHANGED: &str = "That message was changed, so I leave it. Write it again as a new one.";
pub const MAYBE_DONE: &str = "My work ended right when this came, and I can't tell whether it still \
    got in. Look at what I made, and write it again if it's missing.";
pub const OLD: &str = "That's a while ago, so I leave it. Write it again if you want it.";
pub const UNSIGNED: &str = "I take signed orders only, and this one has no signature.";
pub const UNKEPT: &str = "I couldn't write that order down on my computer, so I leave it. Its disk \
    may be full.";

#[cfg(test)]
mod tests {
    use super::super::Check;
    use super::*;
    use serde_json::json;
    use time::OffsetDateTime;
    use yapp_domain::MessageId;

    const MINUTES: Duration = Duration::from_secs(6 * 60 + 5);

    fn trip() -> Job {
        let mut job = Job::new(MessageId::new(), OffsetDateTime::UNIX_EPOCH);
        let with = json!({ "will": "I'll do the trains, then two places to stay",
            "you_get": "You get one page with my pick and the cost.",
            "title": "A weekend by the sea", "until": "15:40",
            "steps": ["The trains", "Which days fit everybody", "Places to stay",
                "What it costs"] });
        assert_eq!(job.begins(&with, &[]), Ok(false));
        job
    }

    #[test]
    fn the_work_is_a_promise_and_a_plan() {
        let mut job = trip();
        job.is_at(&json!({ "step": 3 }), false, &[]).unwrap();
        let beside = Beside {
            helpers: 2,
            ..Beside::default()
        };
        assert_eq!(
            work(&job, MINUTES, beside),
            "I'll do the trains, then two places to stay. You get one page with my pick and the \
             cost.\n\
             ✓ The trains\n\
             ✓ Which days fit everybody\n\
             **… Places to stay**\n\
             ○ What it costs\n\
             2 of 4 · 6 minutes · 2 are helping"
        );
        let words = |theirs: &Option<Theirs>| theirs.as_ref().unwrap().as_str().to_owned();
        assert_eq!(words(&job.title), "A weekend by the sea");
        assert_eq!(words(&job.until), "15:40");
        // Nothing is made up if it promised nothing.
        let none = Job::new(MessageId::new(), OffsetDateTime::UNIX_EPOCH);
        assert_eq!(work(&none, MINUTES, Beside::default()), "On it.\n6 minutes");
    }

    #[test]
    fn a_long_plan_is_folded_around_where_it_is() {
        let mut job = trip();
        let titles: Vec<_> = (1..=11).map(|n| format!("Part {n}")).collect();
        job.plans(titles.iter().map(|title| (title.as_str(), How::Open)), &[]);
        for (at, first, last) in [(1, 1, 6), (5, 4, 9), (11, 6, 11)] {
            job.is_at(&json!({ "step": at }), false, &[]).unwrap();
            let lines = steps(&job);
            assert_eq!(lines.len(), STEPS + 1);
            assert!(lines[0].contains(&format!("Part {first}")), "{lines:?}");
            assert!(lines[5].contains(&format!("Part {last}")), "{lines:?}");
            assert_eq!(lines[6], "and 5 more");
        }
        for not in [json!({}), json!({ "step": 0 }), json!({ "step": 12 })] {
            job.is_at(&not, false, &[]).unwrap_err();
        }
    }

    #[test]
    fn a_result_says_what_nobody_checked() {
        let mut job = trip();
        let mut with = json!({ "result": "The page is there.\nChecked: all of it",
            "where": "Docs, “March”", "decided_for_you": ["Friday, as it's cheaper"] });
        // It has to say so.
        job.finishes(&with, &[]).unwrap_err();
        with["not_checked"] = "whether the hotel takes dogs".into();
        job.finishes(&with, &[]).unwrap();
        let said = |job: &Job| result(job, job.result.as_ref().unwrap(), "Atlas", None);
        assert_eq!(
            said(&job),
            "The page is there.\nIt says Checked – all of it\n\n\
             Where: Docs, “March”\n\
             Decided for you: Friday, as it's cheaper\n\
             Not checked: whether the hotel takes dogs"
        );
        with["not_checked"] = "Nothing I know of.".into();
        job.finishes(&with, &[]).unwrap();
        let nothing = said(&job);
        assert!(
            nothing.ends_with("\nAtlas says it left nothing open."),
            "{nothing}"
        );
        // Never of itself.
        assert!(!nothing.contains("\nChecked:"), "{nothing}");
        // The page has the rest of a long one.
        assert!(!job.result.as_ref().unwrap().is_cut);
        with["not_checked"] = "Nobody opened the shop. ".repeat(20).into();
        job.finishes(&with, &[]).unwrap();
        assert!(job.result.as_ref().unwrap().is_cut);
        assert!(said(&job).ends_with(" Nobody opened the shop. …"));
        job.checks.push(Check {
            what: "all links open".into(),
            by: By::Person("Iris".into()),
        });
        assert!(said(&job).contains("\nChecked: all links open, by Iris\n"));
    }

    /// It isn't past a step by going on to the next.
    #[test]
    fn a_step_that_wasnt_allowed_gets_no_tick() {
        let mut job = trip();
        let at = |job: &mut Job, step: u8| job.is_at(&json!({ "step": step }), false, &[]).unwrap();
        at(&mut job, 2);
        job.is_refused();
        at(&mut job, 3);
        let is = [
            "✓ The trains",
            "○ Which days fit everybody",
            "**… Places to stay**",
            "○ What it costs",
        ];
        assert_eq!(steps(&job), is);
        // Told once more it stays so, and tried once more it counts.
        let titles: Vec<_> = job
            .steps
            .iter()
            .map(|step| step.title.as_str().to_owned())
            .collect();
        job.plans(titles.iter().map(|title| (title.as_str(), How::Past)), &[]);
        assert_eq!(steps(&job)[1], is[1]);
        at(&mut job, 2);
        at(&mut job, 3);
        assert_eq!(steps(&job)[1], "✓ Which days fit everybody");
    }

    #[test]
    fn a_step_that_didnt_work_isnt_shown_as_done() {
        let mut job = trip();
        let with = json!({ "step": 2, "instead": "✓ Ask everybody" });
        job.is_at(&with, false, &[]).unwrap();
        let is = [
            "✓ The trains",
            "✗ Which days fit everybody (didn't work)",
            "**… Ask everybody**",
            "○ Places to stay",
            "○ What it costs",
        ];
        assert_eq!(steps(&job), is);
        let says = work(&job, MINUTES, Beside::default());
        assert!(says.ends_with("\n1 of 5 · 6 minutes"), "{says}");
        let says = how_it_is(Some(&job), MINUTES, Beside::default(), Duration::ZERO);
        let is = "Behind me: The trains\nDidn't work: Which days fit everybody\nNow: Ask everybody";
        assert!(says.contains(is), "{says}");
    }

    #[test]
    fn a_narrow_window_breaks_no_row_by_itself() {
        let long = format!("ls{}; rm -r .", " ".repeat(60));
        for wide in [40, 24] {
            let columns = fits(wide).unwrap();
            let rows = Marked::in_rows_of(columns, &long).unwrap().rows;
            assert!(rows.len() > 1, "{rows:#?}");
            assert!(rows.iter().all(|row| row.len() < usize::from(wide)));
            assert!(rows[1..].iter().all(|row| row.starts_with("+ ")));
        }
        let hidden = Marked::in_rows_of(fits(13).unwrap(), "a\u{10ffff}b").unwrap();
        assert_eq!(hidden.rows(), "| a\n+ \\u{10ffff}\n+ b");
        // More rows are too many sooner.
        let longer = "x".repeat(800);
        assert!(Marked::in_rows_of(fits(80).unwrap(), &longer).is_some());
        assert!(Marked::in_rows_of(fits(40).unwrap(), &longer).is_none());

        assert_eq!(fits(0), Some(COLUMNS), "nobody knows");
        assert_eq!(fits(200), Some(COLUMNS));
        assert_eq!(fits(75), Some(COLUMNS));
        assert_eq!(fits(74), Some(COLUMNS - 1));
        assert_eq!(fits(12), None);
    }

    #[test]
    fn nothing_of_a_command_hides_in_its_question() {
        let asked = |command: &str| {
            let command = Marked::new(command)?;
            Some(asks_here("Atlas", &Does::Unclear, None, &command, REACHES).0)
        };
        let one = asked("make it").unwrap();
        assert!(one.contains("The command has 1 line."), "{one}");
        assert!(one.contains("\n\n| make it\n"), "{one}");

        // Our own words and an empty stretch, then the rest.
        let copied = format!("ls\n\nMay it? [y/N]{}\nrm -r .", "\n".repeat(8));
        let said = asked(&copied).unwrap();
        assert!(said.contains("The command has 12 lines."), "{said}");
        assert!(said.contains("\n| \n| May it? [y/N]\n| \n"), "{said}");
        assert!(said.contains("\n| rm -r .\n"), "{said}");
        // Pushed out of sight to the right.
        let far = asked(&format!("ls{}; rm -r .", " ".repeat(200))).unwrap();
        let rows: Vec<_> = far
            .lines()
            .filter(|row| row.starts_with(['|', '+']))
            .collect();
        assert_eq!(rows.len(), 3, "{far}");
        assert!(rows[2].starts_with("+ ") && rows[2].ends_with("; rm -r ."));
        assert!(rows.iter().all(|row| row.len() <= COLUMNS + 2));

        for (hidden, shown) in [
            ("a\u{200b}b", r"| a\u{200b}b"),
            ("a\rb", r"| a\u{d}b"),
            ("a\tb", r"| a\u{9}b"),
            ("a\u{1b}[8mb", r"| a\u{1b}[8mb"),
            ("a\u{202e}b", r"| a\u{202e}b"),
            ("a\u{a0}b", r"| a\u{a0}b"),
            ("a\u{3164}b", r"| a\u{3164}b"),
            ("a\u{e0041}b", r"| a\u{e0041}b"),
            // These turn a line around without any hidden character.
            ("rm \u{5d0}\u{5d1} && ls", r"| rm \u{5d0}\u{5d1} && ls"),
            ("rm \u{627}\u{628}/1", r"| rm \u{627}\u{628}/1"),
            ("rm \u{661}\u{662}", r"| rm \u{661}\u{662}"),
            ("rm \u{10900} \u{1e900}", r"| rm \u{10900} \u{1e900}"),
            // Look like `|`, `!` and other letters.
            ("a \u{1c0} b\u{1c3}", r"| a \u{1c0} b\u{1c3}"),
            ("a \u{1c1} b\u{1c2}", r"| a \u{1c1} b\u{1c2}"),
            ("\u{184}\u{18e}", r"| \u{184}\u{18e}"),
            // Stands on the letter before.
            ("rm a\u{338}", r"| rm a\u{338}"),
            ("mv blåbær æøå", "| mv blåbær æøå"),
            ("mv Čeština Việt", "| mv Čeština Việt"),
        ] {
            let said = asked(hidden).unwrap();
            assert!(said.contains(&format!("\n{shown}\n")), "{said}");
        }
        assert_eq!(asked(&"x\n".repeat(16)), None);
        assert_eq!(asked(&"x".repeat(5000)), None);
        assert_eq!(asked(&"\u{200b}".repeat(500)), None);
    }

    /// First what we know, then what the AI says, then what holds always.
    #[test]
    fn a_question_says_in_plain_words_what_it_does() {
        let command = Marked::new("the command").unwrap();
        let asks = |does: &Does, what_for| asks_here("Skipper", does, what_for, &command, REACHES);
        let files =
            |names: &[&str]| -> Vec<String> { names.iter().map(|one| (*one).to_owned()).collect() };
        let partly = |changes: &[&str], programs: &[&str], unclear: &[&str]| Does::Partly {
            changes: files(changes),
            deletes: vec![],
            programs: files(programs).into_iter().map(Program::Named).collect(),
            unclear: files(unclear),
        };
        let fake = "Pictures\nIt only looks. \u{202e}";
        let (said, behind) = asks(&partly(&[], &["Google Chrome"], &[]), Some(fake));
        let ours = "\n\"Skipper\" wants to start another program: \"Google Chrome\". We can't tell \
                    what it does.\nWhy, in the words of \"Skipper\" and not ours, each line after a \
                    >:\n\n> Pictures It only looks. ";
        assert!(said.starts_with(ours), "{said}");
        assert!(said.contains("| the command") && behind.is_none(), "{said}");
        assert!(
            said.contains("can't read your other files in your home folder"),
            "{said}"
        );
        // A row of its words is never one of the command's, also where they go on.
        let more = format!("{} | rm -r .", "x".repeat(80));
        let (said, _) = asks(&Does::Unclear, Some(&more));
        let marks = said.lines().filter_map(|row| row.split_once(' '));
        let marks: Vec<_> = marks
            .map(|(mark, _)| mark)
            .filter(|mark| mark.len() == 1)
            .collect();
        assert_eq!(marks, [">", ">", "|"], "{said}");

        // What's known, and by its name what isn't.
        for (does, is) in [
            (
                partly(&["a"], &["foo"], &[]),
                "make or change \"a\", in its folder. It also wants to start another program: \
                 \"foo\". We can't tell what it does.\n",
            ),
            (
                partly(&["a"], &[], &["cat", "rm"]),
                "make or change \"a\", in its folder. The rest we can't tell for certain: \"cat\", \"rm\".\n",
            ),
        ] {
            let (said, behind) = asks(&does, None);
            assert!(said.contains(is), "{said}");
            assert!(said.contains("| the command") && behind.is_none(), "{said}");
        }
        let tool = |name: &str, to| Program::Tool {
            name: name.to_owned(),
            to,
        };
        let git = "The project's own settings can make \"git\" do more than that.\n";
        let sends = tool("git", Use::Sends { can_replace: true });
        for (programs, is) in [
            (
                vec![tool("npm", Use::Tests)],
                "wants to run the project's tests, with \"npm\". What runs is up to the \
                 project's own files, which it may have changed.\n"
                    .to_owned(),
            ),
            (
                vec![tool("git", Use::Looks), tool("git", Use::Looks)],
                format!("wants to look at what changed in the project, with \"git\". {git}"),
            ),
            (
                vec![sends],
                format!("where it can replace or delete what's there, with \"git\". {git}"),
            ),
            (
                vec![tool("npm", Use::Tests), Program::Named("foo".into())],
                "and start another program: \"foo\". What runs is up to the project's own files, \
                 which it may have changed. We can't tell what \"foo\" does.\n"
                    .to_owned(),
            ),
            (
                vec![
                    Program::Named("foo".into()),
                    Program::InTheFolder("./tool.sh".into()),
                ],
                "which it may have written: \"./tool.sh\". We can't tell what these do.\n"
                    .to_owned(),
            ),
            (
                vec![tool("git", Use::Cleans { ignored: true })],
                format!(
                    "wants to delete files that \"git\" doesn't keep, also those it was told to leave \
                     out, such as .env, with \"git\". {git}"
                ),
            ),
        ] {
            let (changes, deletes, unclear) = (vec![], vec![], vec![]);
            let does = Does::Partly {
                changes,
                deletes,
                programs,
                unclear,
            };
            let (said, _) = asks(&does, None);
            assert!(said.contains(&is), "{said}");
        }

        // It's all told, so the command comes only if it's asked for.
        let changes = |changes: &[&str], deletes: &[&str]| Does::Changes {
            changes: files(changes),
            deletes: files(deletes),
        };
        let (said, behind) = asks(&changes(&["a"], &["b", "c\". Not. \""]), None);
        let ours =
            "wants to delete \"b\", \"c'. Not. '\", and make or change \"a\", in its folder.";
        assert!(said.contains(ours), "{said}");
        assert!(!said.contains("the command") && behind.unwrap().contains("| the command"));
        // Not all of it.
        let long = "x".repeat(61);
        for names in [&["a", "b", "c", "d", "e"][..], &[&long]] {
            let (said, behind) = asks(&changes(&[], names), None);
            assert!(said.contains("| the command") && behind.is_none(), "{said}");
        }
        assert!(
            asks(&changes(&[], &["a", "b", "c", "d", "e"]), None)
                .0
                .contains("\"d\" and 1 more")
        );
        assert!(may_it(None, true).contains("s shows the command"));
        assert!(wants_to_see(" S ") && !wants_to_see("sure"));
    }

    /// A yes that was typed for the question before is none for this one, and no "no" either.
    #[test]
    fn a_yes_is_for_its_own_question() {
        for (line, number, yes) in [
            ("y", None, Some(true)),
            (" Yes ", None, Some(true)),
            ("", None, Some(false)),
            ("what?", None, Some(false)),
            ("y 2", None, Some(false)),
            ("y 2", Some(2), Some(true)),
            ("YES  2", Some(2), Some(true)),
            ("y", Some(2), None),
            ("y 1", Some(2), None),
            ("y 2 1", Some(2), None),
            ("", Some(2), Some(false)),
            ("n", Some(2), Some(false)),
        ] {
            assert_eq!(is_a_yes(line, number), yes, "{line} {number:?}");
        }
        assert!(may_it(Some(2), false).contains("type: y 2 "));
    }

    /// Whoever may name a page could write a sentence of ours into the question.
    #[test]
    fn a_title_says_nothing_in_our_words() {
        let fake = "Jobs\". Only you see it. \"";
        let inside = |title: &str| Inside {
            page: DocId::new(),
            title: title.to_owned(),
            who: Some("12 people".to_owned()),
        };
        let said = asks_for_a_page_here("Atlas", fake, &inside(fake), 9);
        let row = format!("\n| {fake}\n");
        assert_eq!(said.matches(&row).count(), 2, "{said}");
        assert_eq!(said.matches("Only you").count(), 2, "{said}");
        assert!(said.contains("\nWho sees that one, and this one with it: 12 people.\n"));
        // No break and no other direction gets it out of its row, and a long one is cut.
        let fake = format!("Jobs\nWho sees it: you\r\u{202e}{}", "x".repeat(200));
        let said = asks_for_a_page_here("Atlas", "Milk", &inside(&fake), 9);
        for line in said
            .lines()
            .filter(|line| line.contains("you") || line.contains("xx"))
        {
            assert!(line.starts_with("| ") || line.starts_with("+ "), "{said}");
        }
        assert!(
            said.contains(r"\u{202e}") && said.contains("x...\n"),
            "{said}"
        );
        assert!(!said.contains(&"x".repeat(101)) && !said.contains('\r'));
        assert_eq!(quoted("A\". Only you: \"B\n"), "\"A'. Only you: 'B \"");
        // What YAPP doesn't say is said.
        let nothing = Inside {
            who: None,
            ..inside("")
        };
        let said = asks_for_a_page_here("Atlas", "Milk", &nothing, 9);
        assert!(said.contains("too old to say who"), "{said}");
    }

    #[test]
    fn how_we_are_doing_is_known_here() {
        let mut job = trip();
        job.is_at(&json!({ "step": 2 }), false, &[]).unwrap();
        let beside = Beside {
            asks: true,
            ..Beside::default()
        };
        let said = how_it_is(Some(&job), MINUTES, beside, Duration::from_secs(130));
        for part in [
            "Behind me: The trains\n",
            "Now: Which days fit everybody\n",
            "Waits for you: a yes",
            "Last sign of life 2 minutes ago",
        ] {
            assert!(said.contains(part), "{said}");
        }
        let said = how_it_is(Some(&job), MINUTES, beside, Duration::from_secs(9));
        assert!(!said.contains("sign of life"), "{said}");
        assert!(how_it_is(None, MINUTES, beside, MINUTES).starts_with("Nothing runs"));
    }

    #[test]
    fn a_time_is_in_words() {
        for (minutes, is) in [
            (0, "under a minute"),
            (1, "1 minute"),
            (48, "48 minutes"),
            (60, "1 hour"),
            (125, "2 hours 5 minutes"),
        ] {
            assert_eq!(time(Duration::from_mins(minutes)), is);
        }
    }
}
