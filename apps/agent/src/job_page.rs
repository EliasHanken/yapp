//! The page of a job, inside the page in Docs that its owner chose at the computer: what was asked,
//! the steps with their ticks, what's made as it comes, and in the end the result at the top. The AI
//! says how it stands with the tool `show`; the program alone writes it down, in small pieces, so
//! that whoever has the page open sees it grow.
//!
//! This is only what's known of it ([`Job`]) and what's to be written ([`Write`]). The server is
//! somebody else's ([`crate::pages`]).
//!
//! **What people type in the page stands.** Each piece names the words of ours that it changes, and
//! one whose words are gone is left out. After a Stop one line is written, that it was stopped, and
//! nothing else. If the end stands there already, it says only that the rest wasn't written.
//!
//! **Once others can see the page** than its owner said yes to, nothing of the job goes in any more:
//! only a fixed line that the rest is in the channel ([`REST`]), or that it was stopped.
//!
//! **No result gets lost.** If it can't get into the page, the AI is told to give it with `reply`, and
//! what it doesn't give is said by the program ([`Job::owed`]).

pub mod jobs;
mod made;

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;
use tokio::time::Instant;
use yapp_bot::types::{DocChange, DocEditId, DocId, MakePageRequest, picture_address};
use yapp_domain::{DocPictureId, DocTitle, MessageId};

use crate::checked::Checked;
use crate::job::Ended;
use crate::job::shown::{begins_with, word};
use crate::own::{Kind, Own};
use crate::pace::{Pace, Request};
pub use made::Made;

/// When one that nobody answered is sent again, as the same one, and how often.
const AGAIN: Duration = Duration::from_secs(15);
const TRIES: u8 = 5;
/// The longest that a page waits to be made. After more, its job gets none.
const PATIENT: Duration = Duration::from_mins(1);

const MOST_STEPS: usize = 8;
const STEP_BYTES: usize = 160;
const ADD_BYTES: usize = 6000;
/// All that's added for one job. A page takes 50,000 letters and 2,000 lines, and the rest has to
/// fit in as well.
const ADDS_BYTES: usize = 40_000;
const ADDS_LINES: usize = 1500;
/// Of the result, and of what nobody checked.
const END_LINES: usize = 150;
/// What's added goes out in parts of about so much: one change is 20 KB at most.
const PART_BYTES: usize = 8000;
/// With what nobody checked it fits into one message of the channel, should there be no page.
const RESULT_BYTES: usize = 2900;
const NOT_CHECKED_BYTES: usize = 1000;
const OPEN_BYTES: usize = 600;
/// All of these together.
const END_BYTES: usize = RESULT_BYTES + NOT_CHECKED_BYTES;
const HOW_BYTES: usize = 16_000;
const ASKED_CHARS: usize = 1000;
const SHOWS_CHARS: usize = 120;
/// How much of a result tells where the page begins.
const BELOW_CHARS: usize = 80;

/// How the first line of the page begins until the job ends. When it began comes after it.
const AT_WORK: &str = "**Working on it** since";
/// At the end of a page whose top says something else already.
const NO_MORE: &str = "I was stopped, so the rest isn't written here.";
/// The first line of a page that nobody could end.
const LEFT: &str = "**This stopped when the computer or yapp-agent did.**";
/// The first line of a page that's shut in the middle.
pub const REST: &str = "**The rest is in the channel.**";
/// What the program alone says in the page of a job. It looks for these words there, so nobody may
/// have put them there before.
const OURS: [&str; 5] = [AT_WORK, NO_MORE, LEFT, REST, "**Stopped"];
const NOT_OURS: &str = "I say myself in the page of a job that it's worked on, or was stopped. Say it \
    in other words.";
const HOW_TITLE: &str = "How it was made";
const IN_THE_CHANNEL: &str = "It stands in the channel.";

/// Why a job has no page, for the channel. Nothing if its owner chose no place.
const FOR_SOME_ONLY: &str = "It has no page, as not everybody can read this channel.";
const OTHERS_SEE_IT: &str = "It has no page: other people can see the place for it than when that was \
    chosen. `yapp-agent pages-in` at my computer asks again.";
/// Why a page that's there gets no more.
const SHUT_CLOSED: &str = "Its page gets no more, as not everybody can read this channel now.";
const SHUT_OTHERS: &str = "Its page gets no more, as other people can see it now than when the place \
    for it was chosen.";
const TOO_MANY: &str = "It has no page: I've made as many as I may for now.";
const GONE: &str = "It has no page: that couldn't be made or changed.";
/// Nobody answered for long, so it isn't known what got there.
const MAYBE_A_PAGE: &str = "YAPP didn't answer for long, so its page may be in Docs or not.";
const MAYBE_NOT_ALL: &str =
    "YAPP didn't answer for long, so its page in Docs may not have all of it.";

/// What the AI is told.
const NO_PAGE: &str = "There's no page for this job, so the channel sees only how many steps are done. \
    Give the whole result with reply.";
pub const NOT_FOR_NOW: &str = "YAPP takes nothing more for the page of this job for a while. Give the whole \
    result with reply, so it isn't lost.";
const AT_THE_TOP: &str =
    "The result is at the top of the job's page. Reply now in a sentence or two.";

/// The AI's call of `show`, as it came.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    title: Option<String>,
    steps: Option<Vec<CallStep>>,
    add: Option<String>,
    result: Option<String>,
    not_checked: Option<String>,
    needs_you: Option<String>,
    not_done: Option<String>,
    how: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CallStep {
    text: String,
    #[serde(default)]
    done: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    text: Checked,
    done: bool,
}

impl Step {
    fn line(&self) -> String {
        format!(
            "- [{}] {}\n",
            if self.done { "x" } else { " " },
            &*self.text
        )
    }
}

/// What the AI says of its job with `show`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Show {
    title: Option<Checked>,
    /// All of them, each time.
    steps: Option<Vec<Step>>,
    /// More of what it makes, for the end of the page.
    add: Option<Checked>,
    /// What came of it. With it the page is finished.
    result: Option<Checked>,
    not_checked: Option<Checked>,
    /// What it waits for its person with, and what was asked and isn't done.
    needs_you: Option<Checked>,
    not_done: Option<Checked>,
    /// What wasn't allowed, in our words.
    no: Option<&'static str>,
    /// Code and tests, for a page of their own inside this one.
    how: Option<Checked>,
}

impl Show {
    /// The AI's call, or what's wrong with it. None of `secrets` gets in.
    pub fn read(with: &Value, secrets: &[String]) -> Result<Show, String> {
        let call = serde_json::from_value::<Call>(with.clone());
        let call = call.map_err(|e| format!("Not shown: {e}"))?;
        let checked = |text: Option<String>| {
            let text = text.map(|text| Checked::new(&text, secrets));
            text.transpose()
        };
        // The server makes spaces of tabs, and then our own line wouldn't be found again.
        let step = |step: CallStep| {
            let text = Checked::new(&step.text.replace('\t', " "), secrets)?;
            let done = step.done;
            Ok::<_, String>(Step { text, done })
        };
        let steps = call
            .steps
            .map(|steps| steps.into_iter().map(step).collect());
        let show = Show {
            title: checked(call.title)?,
            steps: steps.transpose()?,
            add: checked(call.add)?,
            result: checked(call.result)?,
            not_checked: checked(call.not_checked)?,
            needs_you: checked(call.needs_you)?,
            not_done: checked(call.not_done)?,
            no: None,
            how: checked(call.how)?,
        };
        match show.wrong() {
            Some(why) => Err(format!("Not shown. {why}")),
            None if show.says_ours() => Err(format!("Not shown. {NOT_OURS}")),
            None => Ok(show),
        }
    }

    /// Something wasn't allowed meanwhile, so it isn't told as done.
    pub fn after_a_no(mut self, no: Option<&'static str>) -> Show {
        self.no = no;
        self
    }

    /// What the page begins with once it's over: what its person has to do comes first.
    fn begins(&self, no: Option<&str>) -> String {
        let begins = begins_with(self.needs_you.as_deref(), no, self.not_done.is_some());
        begins.unwrap_or_else(|| format!("**{}.**", word(Ended::Done)))
    }

    /// The top of the page once it's over.
    fn end(&self) -> Option<String> {
        let (result, not_checked) = (self.result.as_deref()?, self.not_checked.as_deref()?);
        let begins = self.begins(self.no);
        // Else it's in what it begins with.
        let no = self.no.filter(|_| self.needs_you.is_some());
        let open = [self.not_done.as_deref(), no];
        let not_done: String = open.into_iter().flatten().map(not_done).collect();
        Some(format!(
            "{begins}\n\n{result}\n\n{not_done}**Not checked:** {not_checked}"
        ))
    }

    /// The top of the page knows of the no `there`, and this says what's known now.
    fn begins_anew(&self, there: Option<&str>) -> Piece {
        // The words below tell it from the same ones elsewhere. The server makes spaces of tabs.
        let below = self.result.as_deref().and_then(|text| text.lines().next());
        let below = below.and_then(|line| line.split('\t').next());
        let below: String = below
            .unwrap_or_default()
            .chars()
            .take(BELOW_CHARS)
            .collect();
        let no = self.no.filter(|_| self.needs_you.is_some());
        let no = no.map(not_done).unwrap_or_default();
        let (was, now) = (self.begins(there), self.begins(self.no));
        Piece::put(
            format!("{was}\n\n{below}"),
            format!("{now}\n\n{no}{below}"),
            Some(format!("\n{now}\n\n{no}")),
        )
    }

    /// How the job ended by its result, if there's one.
    fn ended(&self) -> Option<Ended> {
        let (needs_you, not_done) = (self.needs_you.is_some(), self.not_done.is_some());
        let ended = Ended::with_a_result(needs_you, not_done, self.no.is_some());
        self.result.as_ref().map(|_| ended)
    }

    /// How a job was made, for one whose result comes later.
    pub fn how_it_was_made(how: &str, secrets: &[String]) -> Result<String, String> {
        let with = json!({ "result": "-", "not_checked": "-", "how": how });
        let how = Show::read(&with, secrets)?.how;
        Ok(how.map(|how| how.to_string()).unwrap_or_default())
    }

    fn says_ours(&self) -> bool {
        let steps = self.steps.iter().flatten().map(|step| &step.text);
        let ends = [&self.not_checked, &self.needs_you, &self.not_done];
        let texts = [&self.add, &self.result, &self.how].into_iter().chain(ends);
        let mut texts = texts.flatten().chain(steps);
        texts.any(|text| says_ours(text))
    }

    fn wrong(&self) -> Option<String> {
        if let Some(title) = &self.title
            // In the channel it stands between two backticks.
            && (DocTitle::parse(title).is_err() || title.contains(['`', '@']))
        {
            return Some("title: up to 80 characters on one line, without ` and @.".to_owned());
        }
        if let Some(steps) = &self.steps {
            let fits = |step: &Step| {
                let text = &step.text;
                !text.is_empty() && text.len() <= STEP_BYTES && !text.contains('\n')
            };
            let twice = |n: usize| steps[..n].iter().any(|step| step.text == steps[n].text);
            if !(1..=MOST_STEPS).contains(&steps.len())
                || !steps.iter().all(fits)
                || (0..steps.len()).any(twice)
            {
                return Some(format!(
                    "steps: 1 to {MOST_STEPS}, each different, on one line and up to {STEP_BYTES} \
                     letters."
                ));
            }
        }
        for (name, text, most, lines) in [
            ("add", &self.add, ADD_BYTES, ADDS_LINES),
            ("result", &self.result, RESULT_BYTES, END_LINES),
            (
                "not_checked",
                &self.not_checked,
                NOT_CHECKED_BYTES,
                END_LINES,
            ),
            ("needs_you", &self.needs_you, OPEN_BYTES, END_LINES),
            ("not_done", &self.not_done, OPEN_BYTES, END_LINES),
            ("how", &self.how, HOW_BYTES, ADDS_LINES),
        ] {
            let fits = |text: &Checked| {
                !text.is_empty() && text.len() <= most && text.lines().count() <= lines
            };
            if !text.as_ref().is_none_or(fits) {
                return Some(format!(
                    "{name}: up to {most} letters on {lines} lines, and not empty."
                ));
            }
        }
        if self.result.is_some() != self.not_checked.is_some() {
            return Some(
                "result and not_checked go together: say what nobody checked, or that nothing is \
                 left open."
                    .to_owned(),
            );
        }
        let ends = [
            &self.result,
            &self.not_checked,
            &self.needs_you,
            &self.not_done,
        ];
        if ends
            .iter()
            .filter_map(|text| text.as_deref())
            .map(str::len)
            .sum::<usize>()
            > END_BYTES
        {
            return Some(format!(
                "result, needs_you, not_done and not_checked: up to {END_BYTES} letters in all."
            ));
        }
        let with_it = [&self.how, &self.needs_you, &self.not_done];
        (self.result.is_none() && with_it.iter().any(|text| text.is_some()))
            .then(|| "how, needs_you and not_done come with the result.".to_owned())
    }
}

fn not_done(open: &str) -> String {
    format!("**Not done:** {open}\n\n")
}

fn says_ours(text: &str) -> bool {
    OURS.iter().any(|ours| text.contains(ours))
}

/// What a picture shows, as it can stand in a page: one line that can't end its own brackets.
pub fn caption(shows: &str, secrets: &[String]) -> Result<Checked, String> {
    let shows = Checked::new(shows, secrets)?;
    let fits = !shows.is_empty() && shows.chars().count() <= SHOWS_CHARS;
    match fits && !shows.contains(['[', ']', '\\', '\n', '\t']) {
        true => Ok(shows),
        false => Err(format!(
            "shows: what the picture shows, up to {SHOWS_CHARS} characters on one line, without [ \
             and ]."
        )),
    }
}

/// One change to the page. Where the words it's about are gone, it's left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub change: DocChange,
    /// What's put at the end then, if it has to be read all the same.
    pub or_at_the_end: Option<String>,
    /// It's one of our own lines, with nothing of the job in it.
    pub is_ours: bool,
}

impl Piece {
    fn put(old: String, new: String, or_at_the_end: Option<String>) -> Piece {
        let change = DocChange::Replace { old, new };
        Piece {
            change,
            or_at_the_end,
            is_ours: false,
        }
    }
}

/// What `changes` put into a page, in bytes.
pub fn weight<'a>(changes: impl IntoIterator<Item = &'a DocChange>) -> usize {
    let weight = |change: &DocChange| match change {
        DocChange::Replace { new, .. } => new.len(),
        DocChange::Append { text } => text.len(),
        DocChange::Tick { proof, .. } => proof.as_ref().map_or(0, String::len),
        DocChange::Take { .. } => 0,
    };
    changes.into_iter().map(weight).sum()
}

/// What's to be sent to the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Write {
    Page(MakePageRequest),
    Pieces(DocId, DocEditId, Vec<Piece>),
}

impl Write {
    /// What the server counts of it.
    fn request(&self) -> Request {
        match self {
            Write::Page(page) => Request::NewPage(page.text.len()),
            Write::Pieces(_, _, pieces) => {
                Request::Change(weight(pieces.iter().map(|piece| &piece.change)))
            }
        }
    }
}

/// Why something wasn't written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Not {
    /// It was called off before it was sent.
    CalledOff,
    /// It was sent, and nobody knows whether it got there.
    Lost,
    /// Not now: the agent did as much with pages as it may for a while.
    Yet(Duration),
    /// The page is gone, or closed to it.
    Ever,
    /// It was asked where not everybody can read, and its owner didn't choose a page for that.
    ForSomeOnly,
    /// Others can see it than when its owner chose the place.
    OthersSeeIt,
}

/// A page that says it's worked on, and how. It's kept on the computer, so whoever comes after a
/// `yapp-agent` that was ended in the middle can say so there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtWork {
    pub page: DocId,
    line: String,
}

/// What a job is for.
#[derive(Debug, Clone)]
pub struct Asked {
    /// The message with it.
    pub by: MessageId,
    /// What it says, if that may stand in the page.
    pub words: Option<Checked>,
}

/// How much of a [`Job`] stands in the page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct There {
    steps: Vec<Step>,
    /// How many of the added pieces.
    added: usize,
    end: bool,
    /// What the end says wasn't allowed.
    no: Option<&'static str>,
    how: bool,
    /// The end is that it was stopped.
    stopped: bool,
    /// The end is that the rest is in the channel.
    rest: bool,
    /// That the rest is missing.
    no_more: bool,
}

#[derive(Debug)]
struct Sending {
    write: Write,
    /// What stands there once it got in.
    then: There,
    /// Its answer got lost: it's sent again at this time.
    again: Option<Instant>,
    /// It's the word about a Stop.
    after_a_stop: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    /// To be made inside this one.
    In(DocId),
    There(DocId),
    /// Its owner chose no place, or it can't be made or changed.
    None,
}

pub struct Job {
    /// What it goes by here.
    pub id: DocEditId,
    /// The message that it's for. None for one that another `yapp-agent` left behind.
    pub order: Option<MessageId>,
    title: Checked,
    asked: String,
    /// The first line of its page until it ends.
    at_work: String,
    steps: Vec<Step>,
    added: Vec<String>,
    /// The top of the page once the job is over.
    end: Option<String>,
    how: Option<String>,
    /// The AI gave the result itself.
    finished: bool,
    /// The AI's word with that.
    result: Option<Show>,
    stopped: bool,
    page: Page,
    /// Why it has none, or gets no more.
    no_page: &'static str,
    /// Others can see its page now: nothing of the job goes in any more.
    shut: bool,
    /// Its page, as long as that isn't known to be gone.
    made: Option<DocId>,
    there: There,
    sending: Option<Sending>,
    not_before: Option<Instant>,
    failed: u8,
    /// The channel has the result.
    given: bool,
}

impl Job {
    fn blank(order: Option<MessageId>, title: Checked, page: Page) -> Job {
        Job {
            id: DocEditId::new(),
            order,
            title,
            asked: IN_THE_CHANNEL.to_owned(),
            at_work: at_work(OffsetDateTime::now_utc()),
            steps: Vec::new(),
            added: Vec::new(),
            end: None,
            how: None,
            finished: false,
            result: None,
            stopped: false,
            page,
            no_page: "",
            shut: false,
            made: None,
            there: There::default(),
            sending: None,
            not_before: None,
            failed: 0,
            given: false,
        }
    }

    /// The AI begins to show what it does for what was `asked`. `place` is the page its owner chose
    /// for this. With what the AI is told.
    pub fn new(place: Option<DocId>, asked: &Asked, show: Show) -> Result<(Job, String), String> {
        let (Some(title), Some(_)) = (&show.title, &show.steps) else {
            return Err("Not shown. The first time it needs a title and the steps.".to_owned());
        };
        let page = place.map_or(Page::None, Page::In);
        let mut job = Job::blank(Some(asked.by), title.clone(), page);
        if let Some(words) = &asked.words {
            job.asked = quoted(words);
        }
        let told = job.shows(show)?;
        Ok((job, told))
    }

    /// One that was left in the middle. Its page is told so, and nothing else.
    pub fn left(left: AtWork) -> Job {
        Job {
            at_work: left.line,
            made: Some(left.page),
            end: Some(LEFT.to_owned()),
            stopped: true,
            ..Job::blank(None, Checked::default(), Page::There(left.page))
        }
    }

    /// Its page, if that still says that it's worked on.
    pub fn at_work(&self) -> Option<AtWork> {
        let page = self.made.filter(|_| !self.there.end)?;
        let line = self.at_work.clone();
        Some(AtWork { page, line })
    }

    /// Whether the AI's own `changes` to its page leave the words there that are ours.
    pub fn keeps_ours(&self, page: DocId, changes: &[DocChange]) -> Result<(), String> {
        if self.made != Some(page) {
            return Ok(());
        }
        // A line that's a part of ours would change it.
        let is_ours = |line: &str| {
            let line = line.trim();
            !line.is_empty() && !self.there.end && self.at_work.contains(line)
        };
        let touches = |change: &DocChange| match change {
            DocChange::Replace { old, new } => {
                says_ours(old) || says_ours(new) || old.lines().any(is_ours)
            }
            DocChange::Append { text } => says_ours(text),
            DocChange::Tick { proof, .. } => proof.as_deref().is_some_and(says_ours),
            DocChange::Take { .. } => false,
        };
        match changes.iter().any(touches) {
            true => Err(format!(
                "Nothing was changed. This is the page of your job, and its first line is mine. \
                 {NOT_OURS} If you meant other words, name more of what's around them."
            )),
            false => Ok(()),
        }
    }

    /// The AI says how it stands. What it's told.
    pub fn shows(&mut self, show: Show) -> Result<String, String> {
        if self.finished {
            return Err(
                "This job is finished already, with its result. Answer your person now.".to_owned(),
            );
        }
        if let Some(add) = &show.add {
            self.adds(add.to_string())?;
        }
        if let Some(steps) = &show.steps {
            self.steps.clone_from(steps);
        }
        if let Some(end) = show.end() {
            self.end = Some(end);
            self.how = show.how.as_ref().map(|how| how.to_string());
            self.finished = true;
            self.result = Some(show);
        }
        Ok(match self.page {
            Page::None => NO_PAGE.to_owned(),
            _ if self.shut => NO_PAGE.to_owned(),
            _ if self.waits() => NOT_FOR_NOW.to_owned(),
            Page::There(page) => format!("It goes into the job's page, {page}."),
            Page::In(_) => "It goes into the job's page, which is being made.".to_owned(),
        })
    }

    fn is_on_its_way(&self) -> bool {
        let sending = self.sending.as_ref();
        sending.is_some_and(|sending| sending.again.is_none())
    }

    /// The server took no more, or didn't answer, and it's not yet time for another try.
    fn waits(&self) -> bool {
        !self.is_on_its_way() && (self.sending.is_some() || self.not_before.is_some())
    }

    /// Others can see its page, so nothing of the job goes in any more.
    pub fn is_shut(&self) -> bool {
        self.shut
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// How it ended, by the result that the AI gave.
    pub fn ended(&self) -> Option<Ended> {
        self.result.as_ref().and_then(Show::ended)
    }

    /// Something wasn't allowed once the AI had given its result: that isn't told as done then.
    pub fn hears_a_no(&mut self, no: &'static str) {
        let result = self.result.as_mut().filter(|_| self.finished);
        if let Some(result) = result.filter(|result| result.no != Some(no)) {
            result.no = Some(no);
            self.end = result.end();
        }
    }

    /// Whether the AI gave the result, and it isn't known yet what becomes of that.
    pub fn is_open(&self) -> bool {
        self.finished && self.settled().is_none()
    }

    /// Whether its end is in the page, whatever that is.
    fn end_stands(&self) -> bool {
        self.there.end && !self.there.rest
    }

    /// What the AI is told of its result, once it's known what becomes of that.
    pub fn settled(&self) -> Option<&'static str> {
        match self.page {
            _ if self.end_stands() => Some(AT_THE_TOP),
            Page::None => Some(NO_PAGE),
            _ if self.shut => Some(NO_PAGE),
            _ => self.waits().then_some(NOT_FOR_NOW),
        }
    }

    /// The AI answered its person. Once it knows that the result isn't in the page, it's in that.
    pub fn answered(&mut self) {
        self.given |= self.finished && self.settled().is_some_and(|told| told != AT_THE_TOP);
    }

    /// The order is over: the result, if it stands nowhere. It's said once.
    pub fn owed(&mut self) -> Option<String> {
        let on_its_way = self.is_on_its_way() && !self.shut;
        let stands = self.given || self.end_stands() || on_its_way;
        if !self.finished || stands {
            return None;
        }
        self.given = true;
        self.end.clone()
    }

    fn adds(&mut self, piece: String) -> Result<(), String> {
        let all = || self.added.iter().chain([&piece]);
        let lines: usize = all().map(|piece| piece.lines().count() + 1).sum();
        if all().map(String::len).sum::<usize>() > ADDS_BYTES || lines > ADDS_LINES {
            return Err("Not shown: the page of this job is full.".to_owned());
        }
        self.added.push(piece);
        Ok(())
    }

    /// A picture for its page is on the server.
    pub fn adds_picture(&mut self, picture: DocPictureId, shows: &Checked) {
        let shows = &**shows;
        // In a full page it's left out, and goes from the server by itself.
        let _ = self.adds(format!("![{shows}]({})", picture_address(picture)));
    }

    /// Its page, if that's there and still grows.
    pub fn page(&self) -> Option<DocId> {
        match self.page {
            Page::There(page) if self.end.is_none() && !self.shut => Some(page),
            _ => None,
        }
    }

    /// Its page, also once it's over.
    pub fn made(&self) -> Option<DocId> {
        self.made
    }

    /// Nothing more comes, and `why`. The result stays if the AI gave one.
    pub fn ends(&mut self, why: &str) {
        self.end.get_or_insert_with(|| why.to_owned());
    }

    /// Its person stopped it. `why` is all that's still written, unless the end stands there.
    pub fn stops(&mut self, why: &str) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        if !self.end_stands() {
            self.end = Some(why.to_owned());
            self.finished = false;
        }
        // One whose answer got lost isn't sent again.
        if self
            .sending
            .as_ref()
            .is_some_and(|sending| sending.again.is_some())
        {
            self.sending = None;
        }
    }

    /// Whether what's on its way may go on. Only the word about the Stop does after one.
    pub fn is_wanted(&self) -> bool {
        let sending = self.sending.as_ref();
        !self.stopped || sending.is_some_and(|sending| sending.after_a_stop)
    }

    /// What's to be sent now, if anything: all that came since the last time, as often as `pace`
    /// lets it. Then it waits for [`Job::wrote`].
    pub fn next(&mut self, now: Instant, pace: &mut Pace) -> Option<Write> {
        if let Some(sending) = &mut self.sending {
            let is_time = sending.again.is_some_and(|again| now >= again);
            return is_time.then(|| {
                sending.again = None;
                pace.sends(now, sending.write.request());
                sending.write.clone()
            });
        }
        if self.not_before.is_some_and(|at| now < at) {
            return None;
        }
        let (write, then) = self.news()?;
        // A page that begins is waited for, and so is the end of one.
        let request = write.request();
        match request {
            Request::Change(_) if self.end.is_none() => {
                if !pace.may_grow(now, request) {
                    return None;
                }
                pace.grows(now, request);
            }
            _ => pace.sends(now, request),
        }
        self.sending = Some(Sending {
            write: write.clone(),
            then,
            again: None,
            after_a_stop: self.stopped,
        });
        Some(write)
    }

    /// What was sent last is written, as this page if it made one, or why not.
    pub fn wrote(&mut self, came: Result<Option<DocId>, Not>, now: Instant) {
        let Some(sending) = self.sending.take() else {
            return;
        };
        match came {
            Ok(made) => {
                self.there = sending.then;
                self.failed = 0;
                self.not_before = None;
                if let (Some(made), Page::In(_)) = (made, self.page) {
                    self.page = Page::There(made);
                    self.made = Some(made);
                }
            }
            Err(Not::CalledOff) => {}
            Err(Not::Lost) if self.stopped && !sending.after_a_stop => {}
            Err(Not::Lost) => {
                self.failed += 1;
                if self.failed >= TRIES {
                    return self.has_none(match self.page {
                        Page::There(_) => MAYBE_NOT_ALL,
                        Page::In(_) | Page::None => MAYBE_A_PAGE,
                    });
                }
                let again = Some(now + AGAIN);
                self.sending = Some(Sending { again, ..sending });
            }
            Err(Not::Yet(wait)) if matches!(self.page, Page::In(_)) && wait > PATIENT => {
                self.has_none(TOO_MANY);
            }
            Err(Not::Yet(wait)) => self.not_before = Some(now + wait),
            // Without the page beside it the rest still counts.
            Err(Not::Ever) if matches!(sending.write, Write::Page(_)) && self.there.end => {
                self.there = sending.then;
            }
            Err(Not::Ever) => {
                self.made = None;
                self.has_none(GONE);
            }
            Err(Not::ForSomeOnly) => self.shuts(FOR_SOME_ONLY, SHUT_CLOSED),
            Err(Not::OthersSeeIt) => self.shuts(OTHERS_SEE_IT, SHUT_OTHERS),
        }
    }

    /// It isn't for those who'd see it. `none` or `no_more` says why.
    fn shuts(&mut self, none: &'static str, no_more: &'static str) {
        match self.page {
            Page::There(_) => (self.shut, self.no_page) = (true, no_more),
            Page::In(_) | Page::None => self.has_none(none),
        }
    }

    fn has_none(&mut self, why: &'static str) {
        self.page = Page::None;
        self.no_page = why;
    }

    /// Nothing more is written.
    pub fn is_over(&self) -> bool {
        self.end.is_some() && self.sending.is_none() && self.news().is_none()
    }

    /// What people read of it in the channel. **No step stands there:** nothing else would bound
    /// how much words planted in a file could have the AI tell everybody.
    pub fn line(&self) -> String {
        let done = self.steps.iter().filter(|step| step.done).count();
        let steps = format!("{done} of {} steps done.", self.steps.len());
        match self.where_it_is() {
            Some(at_the_top) if self.has_its_result() => at_the_top,
            Some(it_is) => format!("{steps} {it_is}"),
            None => steps,
        }
    }

    /// Where people find it in Docs, or why they don't. Nothing if no place was chosen, or if its
    /// page is still to come.
    pub fn where_it_is(&self) -> Option<String> {
        let title = &*self.title;
        let there = matches!(self.page, Page::There(_)) && (!self.shut || self.end_stands());
        Some(match &self.end {
            _ if !there && self.no_page.is_empty() => return None,
            _ if !there => self.no_page.to_owned(),
            None => format!("See it grow in Docs: `{title}`."),
            Some(_) if self.has_its_result() => {
                format!("The result is at the top of `{title}` in Docs.")
            }
            // True also if nothing is written any more, after a Stop or the end of the program.
            Some(_) if self.finished => format!("The result may not be in `{title}` in Docs."),
            Some(_) => format!("It's in Docs: `{title}`."),
        })
    }

    /// Whether the result that the AI gave is at the top of its page.
    pub fn has_its_result(&self) -> bool {
        self.finished && self.end_stands()
    }

    /// Whether what's said in between belongs into its page.
    pub fn has_page(&self) -> bool {
        self.page != Page::None && !self.shut
    }

    /// What isn't in the page yet, and what stands there with it.
    fn news(&self) -> Option<(Write, There)> {
        let page = match self.page {
            Page::None => return None,
            // Nothing is made after a Stop, also not to say so.
            Page::In(_) if self.stopped => return None,
            Page::In(place) => {
                let page = MakePageRequest {
                    request_id: self.id,
                    parent: place,
                    title: self.title.to_string(),
                    text: self.first_text(),
                };
                let then = There {
                    steps: self.steps.clone(),
                    ..There::default()
                };
                return Some((Write::Page(page), then));
            }
            Page::There(page) => page,
        };
        let mut then = self.there.clone();
        let no = self.result.as_ref().and_then(|result| result.no);
        if self.shut && !self.stopped {
            if self.there.end {
                return None;
            }
            // One that ended without a result has no rest.
            let end = self.end.as_deref().filter(|_| !self.finished);
            (then.end, then.rest) = (true, end.is_none());
            let end = end.unwrap_or(REST).to_owned();
            let at_the_end = Some(format!("\n{end}\n"));
            let line = Piece {
                is_ours: true,
                ..Piece::put(self.at_work.clone(), end, at_the_end)
            };
            return Some((Write::Pieces(page, DocEditId::new(), vec![line]), then));
        }
        let mut pieces = Vec::new();
        if !self.stopped {
            pieces = steps_changed(&self.there.steps, &self.steps);
            then.steps.clone_from(&self.steps);
            let (part, up_to) = self.part();
            pieces.extend(part);
            then.added = up_to;
        }
        if let Some(end) = self.end.as_ref().filter(|_| !self.there.end) {
            // Whoever took out the line of one that was left behind knows it already.
            let at_the_end = self.order.map(|_| format!("\n{end}\n"));
            pieces.push(Piece {
                is_ours: !self.finished,
                ..Piece::put(self.at_work.clone(), end.clone(), at_the_end)
            });
            then.end = true;
            then.stopped = self.stopped;
            then.no = no;
        } else if let Some(result) = self.result.as_ref().filter(|_| {
            let stands = self.has_its_result() && !self.stopped;
            stands && self.there.no != no
        }) {
            pieces.push(result.begins_anew(self.there.no));
            then.no = no;
        } else if self.stopped && self.misses_something() && !self.there.no_more {
            pieces.push(Piece {
                change: DocChange::Append {
                    text: format!("\n{NO_MORE}\n"),
                },
                or_at_the_end: None,
                is_ours: true,
            });
            then.no_more = true;
        }
        if !pieces.is_empty() {
            let id = DocEditId::new();
            return Some((Write::Pieces(page, id, pieces), then));
        }
        let how = self
            .how
            .as_ref()
            .filter(|_| !self.there.how && !self.stopped)?;
        then.how = true;
        let inside = MakePageRequest {
            request_id: DocEditId::new(),
            parent: page,
            title: HOW_TITLE.to_owned(),
            text: how.clone(),
        };
        Some((Write::Page(inside), then))
    }

    /// Whether the page ended without all that the AI gave for it. One that was stopped before its
    /// end says so at the top.
    fn misses_something(&self) -> bool {
        let there = &self.there;
        there.end
            && !there.stopped
            && !there.rest
            && (there.added < self.added.len()
                || there.steps != self.steps
                || self.how.is_some() && !there.how)
    }

    /// The line under the steps isn't only for the eye: the server takes off what's empty at the
    /// end, and a step has to stand there as a whole line.
    fn first_text(&self) -> String {
        let steps: String = self.steps.iter().map(Step::line).collect();
        format!(
            "{}\n\n## What was asked\n{}\n\n## Steps\n{steps}\n---\n",
            self.at_work, self.asked
        )
    }

    /// What was added and isn't there yet, as much as goes out at once, and how far that goes.
    fn part(&self) -> (Option<Piece>, usize) {
        let mut text = String::new();
        let mut up_to = self.there.added;
        for piece in &self.added[up_to..] {
            if !text.is_empty() && text.len() + piece.len() > PART_BYTES {
                break;
            }
            text += &format!("\n{piece}\n");
            up_to += 1;
        }
        let piece = (!text.is_empty()).then_some(Piece {
            change: DocChange::Append { text },
            or_at_the_end: None,
            is_ours: false,
        });
        (piece, up_to)
    }
}

/// The lines that turn the steps `there` into `now`. A line of ours begins and ends with its own
/// line, so "Look" isn't found in "Look again".
fn steps_changed(there: &[Step], now: &[Step]) -> Vec<Piece> {
    let line = |step: &Step| format!("\n{}", step.line());
    let now_of = |step: &Step| now.iter().find(|one| one.text == step.text);
    let mut pieces = Vec::new();
    for step in there {
        if let Some(new) = now_of(step).filter(|new| *new != step) {
            pieces.push(Piece::put(line(step), line(new), None));
        }
    }
    let is_new = |step: &&Step| !there.iter().any(|one| one.text == step.text);
    let new: String = now.iter().filter(is_new).map(Step::line).collect();
    if let Some(last) = there.last()
        && !new.is_empty()
    {
        let last = line(now_of(last).unwrap_or(last));
        let after = format!("{last}{new}");
        pieces.push(Piece::put(last, after, Some(format!("\n{new}"))));
    }
    let gone = there.iter().filter(|step| now_of(step).is_none());
    pieces.extend(gone.map(|step| Piece::put(line(step), "\n".to_owned(), None)));
    pieces
}

fn at_work(since: OffsetDateTime) -> String {
    let (day, hour, minute) = (since.date(), since.hour(), since.minute());
    format!("{AT_WORK} {day} {hour:02}:{minute:02} UTC. This page grows while I work.")
}

impl AtWork {
    /// The pages in `kept`, what [`AtWork::kept`] made. Only a line of ours is ever looked for.
    pub fn read(kept: &str) -> Vec<AtWork> {
        let mut pages: Vec<AtWork> = serde_json::from_str(kept).unwrap_or_default();
        pages.retain(|one| one.line.starts_with(AT_WORK) && !one.line.contains('\n'));
        pages
    }

    pub fn kept(pages: &[AtWork]) -> String {
        serde_json::to_string(pages).unwrap_or_default()
    }

    /// Those that the program before this one left.
    pub fn left(own: &Own) -> Vec<AtWork> {
        let kept = std::fs::read_to_string(own.at_work());
        kept.map(|kept| AtWork::read(&kept)).unwrap_or_default()
    }

    pub fn keep(pages: &[AtWork], own: &Own) {
        // If that fails, one that's ended in the middle stays like that.
        let _ = match pages.is_empty() {
            true => std::fs::remove_file(own.at_work()).map_err(Into::into),
            false => own.put(&own.at_work(), &AtWork::kept(pages), Kind::Kept),
        };
    }
}

/// The owner's words as they stand in the page: as a block of code, so the names in them call nobody.
/// They were asked for in the channel, and somebody named may not be there. A quote would let their
/// links, ticks and names through, as a page has no way to write a sign that does nothing. No line of
/// theirs ends the block, and one that begins with a sign stands two in: ours never do.
fn quoted(asked: &Checked) -> String {
    let mut short: String = asked.chars().take(ASKED_CHARS).collect();
    if short.len() < asked.len() {
        short.push('…');
    }
    let ticks = short.split(|c| c != '`').map(str::len).max();
    let fence = "`".repeat(ticks.unwrap_or_default().max(2) + 1);
    let is_plain = |c: char| c == '@' || c.is_alphanumeric() || c.is_whitespace();
    let lines = short
        .lines()
        .map(|line| match line.starts_with(is_plain) || line.is_empty() {
            true => line.to_owned(),
            false => format!("  {line}"),
        });
    let lines: Vec<_> = lines.collect();
    format!("{fence}\n{}\n{fence}", lines.join("\n"))
}

#[cfg(test)]
mod tests;
