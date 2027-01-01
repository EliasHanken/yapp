//! Which pages in Docs the tab of a job names as what came of it, out of its
//! [`Results`]. The server refuses a picture that its page doesn't show, and the whole word with it. So
//! the page is looked at before it's named for the first time.
//!
//! **Nothing here holds the job's word up.** Without an answer the page waits for the next word, and what
//! the server refuses all the same is left out.

use std::collections::HashMap;
use std::time::Duration;

use tokio::time::{Instant, timeout};
use yapp_bot::Client;
use yapp_bot::types::{DocId, DocPictureId, JobMade, picture_address};

use super::{EVERY, fit};
use crate::job::Theirs;
use crate::results::{Came, MOST, Results, SAYS_CHARS};
use crate::yapp::passes;

/// So long one look may take.
const LOOK: Duration = Duration::from_secs(3);

pub(super) struct Names {
    client: Client,
    /// What the server took last. It doesn't ask again about those, also once a page is deleted. Then
    /// they stay, as the server wants it: it tells each reader what they may know.
    named: Vec<JobMade>,
    /// What each page showed, and when it was looked at: after so many changes, and whether the job was
    /// over.
    looked: HashMap<DocId, ((u32, bool), Look)>,
    /// Lists that the server didn't take.
    refused: Vec<Vec<JobMade>>,
    not_before: Instant,
}

#[derive(Debug, Clone)]
enum Look {
    /// It's there, with these of its pictures.
    Shows(Vec<DocPictureId>),
    /// It's gone, or closed to the agent.
    Gone,
}

impl Names {
    pub fn new(client: Client) -> Names {
        Names {
            client,
            named: Vec::new(),
            looked: HashMap::new(),
            refused: Vec::new(),
            not_before: Instant::now(),
        }
    }

    /// What's to be named now.
    pub async fn now(&mut self, results: &Results, is_over: bool) -> Vec<JobMade> {
        let (came, is_chosen) = results.came();
        let mut made: Vec<JobMade> = Vec::new();
        for came in &came {
            if made.len() == MOST {
                break;
            }
            let is_there = |one: &JobMade| {
                made.iter()
                    .any(|other| (other.doc, other.picture) == (one.doc, one.picture))
            };
            let one = self.names(came, is_over).await;
            made.extend(one.filter(|one| !is_there(one)));
        }
        // The newest were looked for first, and stand last, so that it fills up.
        if !is_chosen {
            made.reverse();
        }
        match self.refused.contains(&made) {
            true => self.named.clone(),
            false => made,
        }
    }

    async fn names(&mut self, came: &Came, is_over: bool) -> Option<JobMade> {
        let one = |picture, says: &Option<Theirs>| JobMade {
            doc: came.doc,
            picture,
            says: says
                .as_ref()
                .map(|says| fit(says.as_str(), SAYS_CHARS))
                .filter(|says| !says.is_empty()),
        };
        let newest = match came.pictures.first() {
            Some((picture, says)) => Some(one(Some(*picture), says)),
            None => came.alone.as_ref().map(|says| one(None, says)),
        }?;
        let is_it = |was: &JobMade| (was.doc, was.picture) == (newest.doc, newest.picture);
        if self.named.iter().any(is_it) {
            return Some(newest);
        }
        match self.look(came, is_over).await {
            Some(Look::Shows(there)) => {
                let mut pictures = came.pictures.iter();
                let shown = pictures.find(|(picture, _)| there.contains(picture));
                match shown {
                    Some((picture, says)) => Some(one(Some(*picture), says)),
                    None => came.alone.as_ref().map(|says| one(None, says)),
                }
            }
            Some(Look::Gone) | None => {
                let mut named = self.named.iter();
                named.find(|was| was.doc == came.doc).cloned()
            }
        }
    }

    /// What the page shows, if that's known. It's asked once for each change to it.
    async fn look(&mut self, came: &Came, is_over: bool) -> Option<Look> {
        let at = (came.written.wrapping_add(count(came)), is_over);
        if let Some((_, look)) = self.looked.get(&came.doc).filter(|(then, _)| *then == at) {
            return Some(look.clone());
        }
        if Instant::now() < self.not_before {
            return None;
        }
        let look = match timeout(LOOK, self.client.doc(came.doc)).await {
            Ok(Ok(page)) => {
                let shows = |picture: &DocPictureId| page.text.contains(&picture_address(*picture));
                let pictures = came.pictures.iter().map(|(picture, _)| *picture);
                Look::Shows(pictures.filter(shows).collect())
            }
            Ok(Err(why)) if !passes(&why) => Look::Gone,
            // The others aren't asked now either, or each of them would take as long.
            _ => {
                self.not_before = Instant::now() + EVERY;
                return None;
            }
        };
        self.looked.insert(came.doc, (at, look.clone()));
        Some(look)
    }

    /// The server took `made`.
    pub fn took(&mut self, made: &[JobMade]) {
        self.named = made.to_vec();
    }

    /// The server didn't take the word with `made`. What it's said with instead: with those that it took
    /// before, and then with none.
    pub fn instead_of(&mut self, made: Vec<JobMade>) -> Vec<JobMade> {
        if made == self.named {
            self.named.clear();
        }
        self.refused.push(made);
        // A page can be gone since.
        self.looked.clear();
        self.named.clone()
    }
}

/// Another picture that's known is looked for anew, too.
fn count(came: &Came) -> u32 {
    u32::try_from(came.pictures.len()).unwrap_or(u32::MAX)
}
