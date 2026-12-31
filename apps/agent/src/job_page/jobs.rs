//! The jobs of one agent with their pages: the one it's on, those before it that aren't written to
//! their end, and what the server takes from all of them together. The console has one of these, and
//! so has an agent that we start ourselves.

use tokio::time::Instant;
use yapp_bot::types::{DocChange, DocEditId, DocId};
use yapp_domain::{DocPictureId, MessageId};

use super::{Asked, AtWork, Job, Made, Not, Show, Write};
use crate::checked::Checked;
use crate::pace::{Pace, Request};

const LEAVE_ROOM: &str = "Nothing was changed. You've changed pages as often as you may for a while, and \
    what's left is for the ends of jobs. Put several changes into one call, and try again in a few \
    minutes.";
const LEAVE_PAGES: &str = "No page was made. You've made as many as you may for a day, and what's left is \
    for the pages of jobs. Put it into a page that's there.";

#[derive(Default)]
pub struct Jobs {
    /// The one that the AI shows.
    pub now: Option<Job>,
    ended: Vec<Job>,
    /// The pages of all of them, those before included.
    pub made: Made,
    /// Pages that go on saying they're worked on: they couldn't be reached.
    unended: Vec<AtWork>,
    pace: Pace,
}

/// What's to be done for them.
#[derive(Debug, PartialEq, Eq)]
pub enum Then {
    /// Of the job with this id.
    Write(DocEditId, Write),
    /// The result, in answer to this message: it's in no page.
    Say(MessageId, String),
}

impl Jobs {
    fn all(&self) -> impl Iterator<Item = &Job> {
        self.ended.iter().chain(&self.now)
    }

    pub fn all_mut(&mut self) -> impl Iterator<Item = &mut Job> {
        self.ended.iter_mut().chain(&mut self.now)
    }

    /// The AI shows how the one it's on stands, or begins to. `place` is where its page goes.
    pub fn shows(
        &mut self,
        place: Option<DocId>,
        asked: &Asked,
        show: Show,
    ) -> Result<String, String> {
        if let Some(job) = &mut self.now {
            return job.shows(show);
        }
        let (job, told) = Job::new(place, asked, show)?;
        self.now = Some(job);
        Ok(told)
    }

    /// The one it was on is over, and `why`. A result that it gave stays.
    pub fn ends(&mut self, why: &str) -> Option<&Job> {
        let mut job = self.now.take()?;
        job.ends(why);
        self.ended.push(job);
        self.ended.last()
    }

    /// One of those that are over, as long as it isn't written to its end.
    pub fn ended(&self, job: DocEditId) -> Option<&Job> {
        self.ended.iter().find(|one| one.id == job)
    }

    /// The one it was on was stopped before.
    pub fn puts_away(&mut self) {
        self.ended.extend(self.now.take());
    }

    /// Whoever ran before was ended in the middle, and left these pages as they were.
    pub fn were_left(&mut self, pages: Vec<AtWork>) {
        for left in pages {
            let page = left.page;
            let job = Job::left(left);
            self.made.adds(page, job.id);
            self.ended.push(job);
        }
    }

    /// The pages that say they're worked on. If nobody takes that back, whoever comes next does.
    pub fn at_work(&self) -> Vec<AtWork> {
        let jobs = self.all().filter_map(Job::at_work);
        self.unended.iter().cloned().chain(jobs).collect()
    }

    /// Whether this `request` of the AI's own may go out. It shares what the server allows with the
    /// pages of its jobs.
    pub fn may_change(&mut self, request: Request, now: Instant) -> Result<(), &'static str> {
        if !self.pace.has_room(now, request) {
            return Err(match request {
                Request::Change(_) | Request::Look => LEAVE_ROOM,
                Request::NewPage(_) => LEAVE_PAGES,
            });
        }
        self.pace.sends(now, request);
        Ok(())
    }

    /// These went out besides what was reckoned with.
    pub fn sent_again(&mut self, requests: &[Request], now: Instant) {
        for request in requests {
            self.pace.sends(now, *request);
        }
    }

    /// Whether `changes` of the AI's own to `page` leave alone what the program says there.
    pub fn keeps_ours(&self, page: DocId, changes: &[DocChange]) -> Result<(), String> {
        self.all().try_for_each(|job| job.keeps_ours(page, changes))
    }

    /// A picture for `page` is on the server.
    pub fn adds_picture(&mut self, page: DocId, picture: DocPictureId, shows: &Checked) {
        // Another job may have begun meanwhile.
        if let Some(job) = &mut self.now
            && job.page() == Some(page)
        {
            job.adds_picture(picture, shows);
        }
    }

    /// What became of a [`Then::Write`].
    pub fn wrote(&mut self, job: DocEditId, came: Result<Option<DocId>, Not>, now: Instant) {
        if let Ok(Some(page)) = came {
            self.made.adds(page, job);
        }
        let is_shut = self.all_mut().find(|one| one.id == job).is_some_and(|job| {
            job.wrote(came, now);
            job.is_shut()
        });
        if is_shut {
            self.made.shuts(job);
        }
    }

    /// Whether what's on its way into the page of this `job` may still get there.
    pub fn writes(&self, job: DocEditId) -> bool {
        self.all().any(|one| one.id == job && one.is_wanted())
    }

    /// What's to be done by now. Those that are over are forgotten.
    pub fn next(&mut self, now: Instant) -> Vec<Then> {
        let mut then = Vec::new();
        for job in self.ended.iter_mut().chain(&mut self.now) {
            let write = job.next(now, &mut self.pace);
            then.extend(write.map(|write| Then::Write(job.id, write)));
        }
        for job in &mut self.ended {
            let owed = job.order.zip(job.owed());
            then.extend(owed.map(|(order, owed)| Then::Say(order, owed)));
        }
        let over = self.ended.extract_if(.., |job| job.is_over());
        self.unended.extend(over.filter_map(|job| job.at_work()));
        then
    }
}
