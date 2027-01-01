//! Docs for an agent that we start ourselves: the pages its AI reads and changes, the pictures and
//! pages it makes, and the page of each job.
//!
//! **The job's page says what the AI told with `begin`, `now` and `finish`.** They're the only ones
//! that say how it stands, there and in the channel. [`SHOW`] only adds to it. An agent that
//! only reads makes no page and changes none ([`May::LookOnly`]).

use std::collections::HashMap;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;
use yapp_domain::{DocEditId, DocId, MessageId};

use super::{TWICE, Waits, Worker};
use crate::bridge::May;
use crate::checked::Checked;
use crate::job::asks;
use crate::job::shown::{self, Inside};
use crate::job::{self, Ended, How, Theirs};
use crate::job_page::jobs::{Jobs, Then};
use crate::job_page::{Asked, AtWork, Job, Made, Not, REST, Show};
use crate::own::Own;
use crate::pages::{Ask, Got, NewPage, Off, What};
use crate::results::Results;
use crate::tools::Call;
use crate::yapp::Heard;

const LOOKS_ONLY: &str = "You can only read in Docs here for now. Do without it, and say so.";
const TOO_MUCH: &str = "Too much at once. Try it again in a moment.";
const NO_PAGE_YET: &str = "There's no page for this job, or not yet. Say which page it's for, or do \
    without.";
const NO_PAGE: &str = "There's no page for this job, so nothing was added. Say with finish what \
    matters of it.";
const ADDED: &str = "It goes into the job's page.";
const KEPT: &str = "It goes into a page of its own inside the job's, once you finish.";
const NOTHING_TO_ADD: &str = "Say with add what goes into the page, or with how how it was made.";
const NO: &str = "Your person said no, or nobody was there. Do without that page.";
const ONE_AT_A_TIME: &str = "Your person is being asked about something else now, so this wasn't asked. Go \
    on with what needs no yes, and call this again once that one is answered.";
/// How long the AI waits to hear whether its result is in the page.
const RESULT_WAITS: Duration = Duration::from_secs(15);
/// One that couldn't be handed on.
const LATER: Duration = Duration::from_millis(500);
/// The most of a job's steps that its page has.
const STEPS: usize = 8;

/// A page or a picture that the AI waits for.
struct Page {
    call: Call,
    off: Off,
    /// If it changes what this one says, or puts a picture there.
    at: Option<DocId>,
    /// What the picture shows.
    shows: Option<Checked>,
    /// If it's a picture for the page of the job: which, and what it shows.
    picture: Option<(DocId, Checked)>,
    /// If it was only looked at where this one goes: its person is asked about it next.
    then: Option<NewPage>,
}

/// A page that its person is asked about, and where it goes.
pub(super) struct Wanted {
    call: Call,
    page: NewPage,
    inside: Inside,
}

/// A job that ended before its result was in the page.
struct Late {
    job: DocEditId,
    /// The order, by which its message goes.
    order: MessageId,
    /// How it ended, and all that its message says by now.
    how: String,
    says: String,
}

#[derive(Default)]
pub(super) struct Docs {
    jobs: Jobs,
    pages: HashMap<u64, Page>,
    /// What's on its way into the pages of jobs, by their ids.
    writes: HashMap<u64, (DocEditId, Off)>,
    /// The AI gave the result, and waits to hear whether that's in the page, and this.
    result: Option<(Call, Instant, String)>,
    late: Vec<Late>,
    /// How the job was made, for the page beside it.
    how: Option<String>,
    /// The pages that say they're worked on, as they're kept on the computer.
    at_work: Vec<AtWork>,
    /// The pages that jobs made, as they're kept there too.
    made: Made,
    /// What came of the job it's on.
    pub(super) results: Results,
}

impl Docs {
    /// What its person has to be asked about now, if that came of it.
    pub(super) fn has_come(&mut self, heard: Heard, secrets: &[String]) -> Option<Wanted> {
        let now = Instant::now();
        match heard {
            Heard::Page(id, came, again) => {
                self.jobs.sent_again(&again, now);
                if let Some(page) = self.pages.remove(&id) {
                    return self.answers(page, came, secrets);
                }
            }
            Heard::Wrote(id, came, again) => {
                self.jobs.sent_again(&again, now);
                if let Some((job, _)) = self.writes.remove(&id) {
                    let went_in = came.is_ok();
                    self.jobs.wrote(job, came, now);
                    // One of a job before says nothing of this one.
                    let its = self
                        .jobs
                        .now
                        .as_ref()
                        .filter(|one| went_in && one.id == job);
                    if let Some(page) = its.and_then(Job::made) {
                        self.results.has_its_own(page);
                        self.results.is_written(page);
                    }
                }
            }
            _ => {}
        }
        None
    }

    fn answers(
        &mut self,
        page: Page,
        came: Result<Got, String>,
        secrets: &[String],
    ) -> Option<Wanted> {
        if let Ok(got) = &came {
            got.made
                .into_iter()
                .for_each(|page| self.results.is_made(page));
            match (page.at, got.picture) {
                (Some(at), Some(picture)) => {
                    let shows = page.shows.as_deref().unwrap_or_default();
                    self.results.has_picture(at, picture, shows, secrets);
                }
                (Some(at), None) => self.results.is_written(at),
                (None, _) => {}
            }
        }
        if let (Ok(got), Some(new)) = (&came, page.then)
            && let Some(inside) = got.inside.clone()
        {
            return Some(Wanted {
                call: page.call,
                page: NewPage {
                    told: got.told.clone(),
                    ..new
                },
                inside,
            });
        }
        if let (Ok(got), Some((at, shows))) = (&came, &page.picture)
            && let Some(picture) = got.picture
        {
            self.jobs.adds_picture(*at, picture, shows);
            page.call.say(Ok(ADDED.to_owned()));
            return None;
        }
        page.call.say(came.map(|got| got.text));
        None
    }

    /// The AI waits for nothing any more, and nothing it asked for is done.
    pub(super) fn calls_off(&mut self) {
        for (_, page) in self.pages.drain() {
            page.off.call();
        }
        self.result = None;
    }

    /// Its person stopped it: nothing of any job goes on into a page but that.
    pub(super) fn stops(&mut self, owner: &str) {
        self.calls_off();
        let why = format!("**Stopped.** {owner} stopped me.");
        self.jobs.all_mut().for_each(|job| job.stops(&why));
    }

    /// Something that the job it's on needs got a `no`. Its page says so too, also under a result that
    /// stands there already.
    pub(super) fn hears_a_no(&mut self, no: Option<&'static str>) {
        if let (Some(job), Some(no)) = (&mut self.jobs.now, no) {
            job.hears_a_no(no);
        }
    }

    /// The job of this `order` is over, `ended`, and the channel may have its `result`. The last that
    /// its message says: `how` it ended, and where people find it, if they do.
    pub(super) fn ends(
        &mut self,
        order: MessageId,
        ended: Ended,
        how: String,
        result: bool,
    ) -> String {
        self.how = None;
        self.results = Results::default();
        let why = match result {
            true => REST.to_owned(),
            false => shown::on_a_page_without_a_result(ended),
        };
        let Some(job) = self.jobs.ends(&why) else {
            return how;
        };
        let text = with_the_page(&how, job);
        if result && job.has_page() && !job.has_its_result() {
            let (job, says) = (job.id, text.clone());
            self.late.push(Late {
                job,
                order,
                how,
                says,
            });
        }
        text
    }

    /// The messages of jobs that ended before their result was in the page, and what they say now that
    /// it's known what became of that.
    pub(super) fn came_late(&mut self) -> Vec<(MessageId, String)> {
        let mut known = Vec::new();
        self.late.retain_mut(|late| {
            let says = match self.jobs.ended(late.job) {
                Some(job) if job.has_page() && !job.has_its_result() => return true,
                Some(job) => with_the_page(&late.how, job),
                None => std::mem::take(&mut late.says),
            };
            known.push((late.order, says));
            false
        });
        known
    }

    /// Whether the message of this `order` may still change.
    pub(super) fn waits_for_its_page(&self, order: MessageId) -> bool {
        self.late.iter().any(|late| late.order == order)
    }

    /// The AI gave the result of its job, and the page has that or gets it.
    pub(super) fn is_finished(&self) -> bool {
        self.jobs.now.as_ref().is_some_and(Job::is_finished)
    }

    pub(super) fn has_the_result(&self) -> bool {
        self.jobs.now.as_ref().is_some_and(Job::has_its_result)
    }

    /// `text` about the job it's on, and under it where people find that in Docs.
    pub(super) fn under(&self, text: String) -> String {
        match self.jobs.now.as_ref().and_then(Job::where_it_is) {
            Some(it_is) => format!("{text}\n{it_is}"),
            None => text,
        }
    }

    /// The program before this one left these.
    pub(super) fn were_left(&mut self, own: &Own) {
        self.made = Made::before(own);
        self.jobs.made = self.made.clone();
        self.at_work = AtWork::left(own);
        self.jobs.were_left(self.at_work.clone());
    }

    /// Whether something is on its way into the page of a job.
    pub(super) fn writes_still(&self) -> bool {
        !self.writes.is_empty()
    }
}

/// `how` a job ended, and where people find it in Docs.
fn with_the_page(how: &str, job: &Job) -> String {
    match job.where_it_is() {
        Some(it_is) => format!("{how} {it_is}"),
        None => how.to_owned(),
    }
}

/// The steps as the page has them. The one it's at is done once the job `is_done`, and one that didn't
/// work never is.
fn steps(job: &job::Job, is_done: bool) -> Value {
    let mut steps: Vec<Value> = Vec::new();
    let mut behind = Vec::new();
    for step in &job.steps {
        let text = step.title.as_str();
        if !steps.iter().any(|one| one["text"] == text) {
            let done = step.is_done() || is_done && step.how == How::Now;
            steps.push(json!({ "text": text, "done": done }));
            behind.push(done || step.failed);
        }
    }
    // Of a long plan the first ones that it's past make room.
    let past = behind.iter().take_while(|is_behind| **is_behind).count();
    steps.drain(..past.min(steps.len().saturating_sub(STEPS)));
    steps.truncate(STEPS);
    steps.into()
}

impl Worker {
    /// The AI promised something: from now on its job has a page, if its owner chose a place.
    pub(super) fn begins_a_page(&mut self) -> Result<(), String> {
        let (Some(now), Some(me)) = (&self.now, &self.me) else {
            return Ok(());
        };
        let secrets = &self.setup.secrets;
        let title = now
            .job
            .title
            .as_ref()
            .or(now.job.promise.as_ref().map(|p| &p.will));
        let title = title.map(|title| title.as_str().replace(['`', '@'], ""));
        let title: String = title.unwrap_or_default().chars().take(60).collect();
        let place = me.pages_in.as_ref().map(|place| place.page);
        let Some(place) = place.filter(|_| self.setup.today.0 != May::LookOnly) else {
            return Ok(());
        };
        let show = json!({ "title": title, "steps": steps(&now.job, false) });
        let asked = Asked {
            by: now.order.id(),
            words: Checked::new(now.order.text(), secrets).ok(),
        };
        let show = Show::read(&show, secrets)?;
        self.docs.jobs.shows(Some(place), &asked, show).map(drop)
    }

    /// The page's steps are those that the channel has.
    pub(super) fn shows_its_steps(&mut self) {
        let Some(now) = &self.now else { return };
        let Some(job) = self.docs.jobs.now.as_mut().filter(|job| !job.is_finished()) else {
            return;
        };
        let show = json!({ "steps": steps(&now.job, false) });
        // One with words that are ours stays out. The channel has cleaned them.
        if let Ok(show) = Show::read(&show, &self.setup.secrets) {
            let _ = job.shows(show);
        }
    }

    /// The AI gave its result. If that goes into a page, the answer to its `call` waits for that.
    pub(super) fn finishes(&mut self, call: Call) {
        let Some(now) = &self.now else { return };
        let its_own = self.docs.jobs.now.as_ref().and_then(Job::made);
        let made = &call.with["made"];
        let left_out = self
            .docs
            .results
            .chooses(made, its_own, &self.setup.secrets);
        let hears = [Some(shown::SEEN), left_out];
        let hears = hears.into_iter().flatten().collect::<Vec<_>>().join(" ");
        let Some(job) = self.docs.jobs.now.as_mut().filter(|job| job.has_page()) else {
            return call.say(Ok(hears));
        };
        // What the channel leaves out, as there are no words in it, isn't open here either.
        let outcome = now.job.result.as_ref();
        let text = |name: &str, theirs: Option<&Theirs>| theirs.and(call.with[name].as_str());
        let needs_you = text("needs_you", outcome.and_then(|o| o.needs_you.as_ref()));
        let not_done = text("not_done", outcome.and_then(|o| o.not_done.as_ref()));
        let is_done = outcome.is_some_and(|o| o.ended(now.no.is_some()) == Ended::Done);
        let mut show = json!({ "steps": steps(&now.job, is_done), "result": call.with["result"],
            "not_checked": call.with["not_checked"], "needs_you": needs_you,
            "not_done": not_done });
        if let Some(how) = &self.docs.how {
            show["how"] = how.as_str().into();
        }
        let shows = Show::read(&show, &self.setup.secrets);
        match shows.and_then(|show| job.shows(show.after_a_no(now.no))) {
            Ok(_) => self.docs.result = Some((call, Instant::now() + RESULT_WAITS, hears)),
            Err(why) => call.say(Err(why)),
        }
    }

    /// The AI adds to the page of its job.
    pub(super) fn adds(&mut self, call: Call) {
        let (add, how) = (&call.with["add"], &call.with["how"]);
        let Some(job) = self.docs.jobs.now.as_mut().filter(|job| job.has_page()) else {
            return call.say(Err(NO_PAGE.to_owned()));
        };
        if job.is_finished() {
            return call.say(Err(TWICE.to_owned()));
        }
        let said = match (add.as_str(), how.as_str()) {
            (None, None) => Err(NOTHING_TO_ADD.to_owned()),
            (add, how) => {
                let secrets = &self.setup.secrets;
                let how = how
                    .map(|how| Show::how_it_was_made(how, secrets))
                    .transpose();
                let add = add.map(|add| Show::read(&json!({ "add": add }), secrets));
                how.and_then(|how| {
                    if let Some(show) = add.transpose()? {
                        job.shows(show)?;
                    }
                    let kept = how.is_some();
                    self.docs.how = how.or(self.docs.how.take());
                    Ok(if kept { KEPT } else { ADDED }.to_owned())
                })
            }
        };
        call.say(said);
    }

    /// The AI calls one of the tools for pages.
    pub(super) fn wants_a_page(&mut self, call: Call) {
        let mut what = match What::read(&call.tool, &call.with, &self.setup.secrets) {
            Ok(what) => what,
            Err(why) => return call.say(Err(why)),
        };
        if what.changes() && self.setup.today.0 == May::LookOnly {
            return call.say(Err(LOOKS_ONLY.to_owned()));
        }
        let mut its_own = None;
        if let What::Picture(picture) = &mut what
            && picture.page.is_none()
        {
            picture.page = self.docs.jobs.now.as_ref().and_then(Job::page);
            its_own = picture.page.map(|page| (page, picture.shows.clone()));
            if its_own.is_none() {
                return call.say(Err(NO_PAGE_YET.to_owned()));
            }
        }
        if let What::Change(page, changes) = &what
            && let Err(why) = self.docs.jobs.keeps_ours(*page, changes)
        {
            return call.say(Err(why));
        }
        match what {
            What::Make(page) if self.may_ask(shown::NO_ANSWER_TO_A_PAGE) => {
                let looks = What::Whose(page.parent);
                self.sends(call, looks, None, Some(page));
            }
            What::Make(_) => call.say(Err(self.why_not_asked())),
            what => self.sends(call, what, its_own, None),
        }
    }

    /// Words that the AI read somewhere may be behind a page of its own, so its person is asked.
    pub(super) fn asks_for_a_page(&mut self, wanted: Wanted) {
        let Wanted { call, page, inside } = wanted;
        // It gave up while we looked where the page goes.
        if call.is_given_up() {
            return;
        }
        // Meanwhile another one may have come first, or nobody is there any more.
        if !self.may_ask(shown::NO_ANSWER_TO_A_PAGE) {
            return call.say(Err(self.why_not_asked()));
        }
        let owner = self.owner();
        let letters = page.text.chars().count();
        let here = shown::asks_for_a_page_here(&self.setup.name, &page.title, &inside, letters);
        let what = Waits::Page(call, What::Make(page));
        let there = match self.setup.today.0 {
            May::Build => asks::there(&owner),
            May::LookOnly | May::WorkInItsFolder => shown::asks_for_a_page(&owner),
        };
        self.opens(what, &here, there, None, None);
    }

    /// What the AI is told if [`may_ask`](Self::may_ask) said no.
    fn why_not_asked(&self) -> String {
        match self.somebody {
            true => ONE_AT_A_TIME.to_owned(),
            false => NO.to_owned(),
        }
    }

    /// Its person said `yes` or not to a page.
    pub(super) fn may_make(&mut self, call: Call, what: What, yes: bool) {
        match yes {
            true => self.sends(call, what, None, None),
            false => call.say(Err(NO.to_owned())),
        }
    }

    fn sends(
        &mut self,
        call: Call,
        what: What,
        picture: Option<(DocId, Checked)>,
        then: Option<NewPage>,
    ) {
        if let Some(request) = what.request()
            && let Err(why) = self.docs.jobs.may_change(request, Instant::now())
        {
            return call.say(Err(why.to_owned()));
        }
        self.number += 1;
        let (id, off) = (self.number, Off::default());
        let (at, shows) = match &what {
            What::Change(page, _) => (Some(*page), None),
            What::Picture(picture) => (picture.page, Some(picture.shows.clone())),
            _ => (None, None),
        };
        let ask = Ask {
            id,
            off: off.clone(),
            what,
            made: self.docs.jobs.made.clone(),
        };
        match self.asks.try_send(ask) {
            Ok(()) => {
                let page = Page {
                    call,
                    off,
                    at,
                    shows,
                    picture,
                    then,
                };
                self.docs.pages.insert(id, page);
            }
            Err(_) => call.say(Err(TOO_MUCH.to_owned())),
        }
    }

    /// Bring the pages of the jobs up to now.
    pub(super) fn writes(&mut self) {
        let now = Instant::now();
        self.docs
            .hears_a_no(self.now.as_ref().and_then(|job| job.no));
        for then in self.docs.jobs.next(now) {
            // The result is said in the channel anyway, whole if no page has it.
            let Then::Write(job, write) = then else {
                continue;
            };
            self.number += 1;
            let (id, off) = (self.number, Off::default());
            let ask = Ask {
                id,
                off: off.clone(),
                what: What::Write(write),
                // The job knows its own.
                made: Made::default(),
            };
            match self.asks.try_send(ask) {
                Ok(()) => {
                    self.docs.writes.insert(id, (job, off));
                }
                Err(_) => self.docs.jobs.wrote(job, Err(Not::Yet(LATER)), now),
            }
        }
        for (job, off) in self.docs.writes.values() {
            if !self.docs.jobs.writes(*job) {
                off.call();
            }
        }
        let settled = self.docs.jobs.now.as_ref().map(Job::settled);
        // Nothing of the AI's waits for a page that takes no more: its person has the result.
        let is_known = !matches!(settled, Some(None));
        let is_late = |(_, until, _): &mut (Call, Instant, String)| is_known || now >= *until;
        if let Some((call, _, hears)) = self.docs.result.take_if(is_late) {
            call.say(Ok(hears));
        }
        let at_work = self.docs.jobs.at_work();
        if at_work != self.docs.at_work {
            AtWork::keep(&at_work, &self.setup.own);
            self.docs.at_work = at_work;
        }
        if self.docs.jobs.made != self.docs.made {
            self.docs.made = self.docs.jobs.made.clone();
            self.docs.made.keep(&self.setup.own);
        }
    }
}
