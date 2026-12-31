//! The look before each write: whether those who'd read it now are those that the owner said yes to.
//! Anybody may open the place for jobs further at any time, or take a page out of it, so it's asked
//! before each request that writes, a second try too.

use tokio::time::sleep;
use yapp_bot::types::{AgentDocDto, ChangeDocRequest, DocId, MakePageRequest};
use yapp_bot::{Client, Error};

use super::{AFTER_A_FAILURE, Left, Sent, TRIES, came, not, not_changed};
use crate::config::PagesIn;
use crate::job_page::{Made, Not, weight};
use crate::pace::Request;
use crate::place::{self, Told};
use crate::words::Me;

/// Whose words they are.
#[derive(Clone, Copy)]
pub(super) enum By<'a> {
    /// Only our own fixed lines, with nothing of a job in them. Anybody may read those.
    Ours,
    /// The program's, for the page of a job.
    Job,
    /// The AI's own, with the pages that jobs made.
    Ai(&'a Made),
}

/// The only way to a request that writes.
#[derive(Clone, Copy)]
pub(super) struct Gate<'a> {
    pub client: &'a Client,
    pub me: &'a Me,
    pub sent: &'a Sent,
    pub by: By<'a>,
}

/// It may not go in.
#[derive(Debug)]
pub(crate) struct Held {
    pub why: Not,
    /// What the AI is told.
    pub told: String,
}

impl From<Not> for Held {
    fn from(why: Not) -> Held {
        let told = match why {
            Not::ForSomeOnly | Not::OthersSeeIt | Not::Ever => OTHERS,
            Not::CalledOff | Not::Lost | Not::Yet(_) => UNKNOWN,
        };
        let told = told.to_owned();
        Held { why, told }
    }
}

const OTHERS: &str = "Other people can see this page than your person said yes to for jobs, or not \
    everybody can read the channel. Give it to your person with your answer in the channel (reply).";
const OTHERS_BY_NOW: &str = "Others see the page it goes into by now than your person was told before their \
    yes. Call this again, so they're asked again.";
const UNKNOWN: &str = "YAPP doesn't say now who sees this page. Try it again in a while, or give it to \
    your person with your answer in the channel (reply).";
const SHUT: &str = "Nothing goes into this page any more: other people could see it than your person \
    said yes to, or not everybody could read the channel. Give it to your person with your answer in \
    the channel (reply).";
const MOVED: &str = "This is the page of a job, or in one, and it doesn't stand where your person wants \
    those any more. Give it to your person with your answer in the channel (reply).";
const LOST: &str = "Nobody knows now whether this is the page of a job, and it isn't in the place for those: the \
    list of them on your person's computer can't be read. The start of yapp-agent says what they can \
    do. Give it to your person with your answer in the channel (reply).";
const TOO_OLD: &str = "This YAPP server doesn't say who sees a page, so nothing of yours goes into one \
    while your person has a place for the pages of jobs. Tell them, and give it to them with your \
    answer in the channel (reply).";
/// The same, but there's no such place.
const TOO_OLD_FOR_ANY: &str = "This YAPP server doesn't say what a page is in, so nothing of yours goes into \
    one: it may be in the page of an earlier job. Tell your person, and give it to them with your \
    answer in the channel (reply).";

impl Gate<'_> {
    /// Whether it may go into `page` now, or into another one made inside.
    pub async fn may(&self, page: DocId) -> Result<(), Held> {
        match self.by {
            By::Ours => Ok(()),
            By::Job => self.job_may(page).await,
            By::Ai(made) => self.ai_may(page, made).await,
        }
    }

    async fn job_may(&self, page: DocId) -> Result<(), Held> {
        // No job has a page then.
        let place = self.me.pages_in.as_ref().ok_or(Not::Ever)?;
        let within = self.within(page).await.map_err(|left| not(&left))?;
        if !within.contains(&place.page) {
            return Err(Not::OthersSeeIt.into());
        }
        self.fits(place).await
    }

    /// The place for jobs, and what's in it, goes by the same rule as the jobs: by where a page stands,
    /// so it's no matter who made it, when, and whether we heard of it. The page of a job has to stand
    /// there. In all other pages the AI may what the server lets it.
    async fn ai_may(&self, page: DocId, made: &Made) -> Result<(), Held> {
        let place = self.me.pages_in.as_ref();
        if place.is_none() && made.is_empty() && !made.is_lost() {
            return Ok(());
        }
        let within = match self.within(page).await {
            Ok(within) => within,
            Err(left) => return Err(self.not_known(page, &left).await),
        };
        let held = |told: &str| Held {
            why: Not::OthersSeeIt,
            told: told.to_owned(),
        };
        if made.has_shut_one_of(&within) {
            return Err(held(SHUT));
        }
        match place.filter(|place| within.contains(&place.page)) {
            Some(place) => self.fits(place).await,
            None if made.has_one_of(&within) => Err(held(MOVED)),
            None if made.is_lost() => Err(held(LOST)),
            None => Ok(()),
        }
    }

    /// `page` and those it's in, as far as it matters: what the place for jobs is in doesn't.
    async fn within(&self, page: DocId) -> Result<Vec<DocId>, Left> {
        let mut within = vec![page];
        let is_the_place = |place: &PagesIn| place.page == page;
        if !self.me.pages_in.as_ref().is_some_and(is_the_place) {
            within.extend(place::above(self.client, page, || self.looks()).await?);
        }
        Ok(within)
    }

    async fn fits(&self, place: &PagesIn) -> Result<(), Held> {
        let who = place::who(self.client, place.page, self.me.channel, || self.looks()).await;
        Ok(who.map_err(|left| not(&left))?.fit(place)?)
    }

    /// A yes to a page of the AI's own is one to those who saw then where it goes.
    async fn still_fits(&self, page: DocId, told: &Told) -> Result<(), Held> {
        let readers = place::of_page(self.client, page, &|| self.looks()).await;
        match told.fits(&readers.map_err(|left| not(&left))?) {
            true => Ok(()),
            false => Err(Held {
                why: Not::OthersSeeIt,
                told: OTHERS_BY_NOW.to_owned(),
            }),
        }
    }

    /// The server didn't say what `page` is in. One that's too old for that says it as if there were no
    /// such page.
    async fn not_known(&self, page: DocId, left: &Left) -> Held {
        let told = match left {
            Left::Refused {
                why: Error::Api { status: 404, .. },
                ..
            } => {
                self.looks();
                match self.client.doc(page).await {
                    Ok(_) if self.me.pages_in.is_none() => TOO_OLD_FOR_ANY.to_owned(),
                    Ok(_) => TOO_OLD.to_owned(),
                    Err(_) => not_changed(left),
                }
            }
            Left::Refused { .. } => not_changed(left),
            _ => return Not::Lost.into(),
        };
        let why = not(left);
        Held { why, told }
    }

    fn looks(&self) {
        self.sent.one(Request::Look);
    }

    /// `ask` until there's an answer, a few times at most, never once it's called off, and each time
    /// only if it may go into `page` then, and if those who see that are the ones its owner was `told`
    /// of. Each try counts as `request`, if the server counts it.
    async fn sends<T, F: Future<Output = yapp_bot::Result<T>>>(
        &self,
        page: DocId,
        told: Option<&Told>,
        request: Option<Request>,
        goes_on: impl Fn() -> bool,
        ask: impl Fn() -> F,
    ) -> Result<T, Left> {
        for tried in 0..TRIES {
            let lost = tried > 0;
            if lost {
                sleep(AFTER_A_FAILURE).await;
            }
            if goes_on() {
                let mut may = self.may(page).await;
                if let (Ok(()), Some(told)) = (&may, told) {
                    may = self.still_fits(page, told).await;
                }
                may.map_err(|held| Left::Held { held, lost })?;
            }
            // Also if that was meanwhile.
            if !goes_on() {
                return Err(if lost { Left::Lost } else { Left::CalledOff });
            }
            request.into_iter().for_each(|one| self.sent.one(one));
            if let Some(came) = came(ask().await, lost) {
                return came;
            }
        }
        Err(Left::Lost)
    }

    pub async fn sends_change(
        &self,
        page: DocId,
        request: &ChangeDocRequest,
        goes_on: impl Fn() -> bool,
    ) -> Result<(), Left> {
        let counts = Some(Request::Change(weight(&request.changes)));
        let ask = || self.client.change_doc(page, request);
        self.sends(page, None, counts, goes_on, ask).await
    }

    pub async fn sends_page(
        &self,
        page: &MakePageRequest,
        told: Option<&Told>,
        goes_on: impl Fn() -> bool,
    ) -> Result<AgentDocDto, Left> {
        let counts = Some(Request::NewPage(page.text.len()));
        let ask = || self.client.make_page(page);
        self.sends(page.parent, told, counts, goes_on, ask).await
    }

    pub async fn sends_picture(
        &self,
        page: DocId,
        file: &[u8],
        goes_on: impl Fn() -> bool,
    ) -> Result<yapp_bot::types::DocPictureDto, Left> {
        let ask = || self.client.add_picture(page, file.to_vec());
        self.sends(page, None, None, goes_on, ask).await
    }
}

#[cfg(test)]
mod tests;
