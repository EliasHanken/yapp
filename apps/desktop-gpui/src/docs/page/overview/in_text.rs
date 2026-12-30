//! What "Find a page" finds in the text of pages, on a server with `docs.search.v1`. The names are
//! in the list, so those are found at once and stand first; for this the server is asked, once
//! nobody has typed for a moment.
//!
//! A page that's found by its name isn't listed again. What's found is shown only while the page
//! is in the list, so one that's deleted or closed to you goes from here as it does there.

use std::time::Duration;

use gpui::{Context, Task};
use yapp_client_core::ConnectionState;
use yapp_domain::{DocId, SearchWords};

use super::super::DocsPage;
use super::sections::{Entry, Listed, Section};
use crate::docs::find;
use crate::docs::found::{Piece, Wanted};
use crate::remote::Remote;

/// Nobody typed for so long: as in the search for messages.
const PAUSE: Duration = Duration::from_millis(250);

const LOOKING: &str = "Looking in the pages…";
const NOT_CONNECTED: &str = "Not connected. Only names are found until you are.";
const NO_OTHER: &str = "No other page has it in its text.";
const HAS_MORE: &str = "More pages have it. Type another word to find the right one.";

/// A page with the words in its text.
pub(super) struct Hit {
    doc: DocId,
    at: usize,
    pub(super) piece: Piece,
}

struct Hits {
    all: Vec<Hit>,
    has_more: bool,
}

/// Where the question is that's about what's typed now.
#[derive(Default)]
enum Asked {
    /// There's nothing to ask, or nobody who'd know.
    #[default]
    Not,
    /// It's asked as soon as there's a connection.
    NotConnected,
    /// Its answer is on its way, or waits for a pause.
    Sent(Remote<Hits>),
}

/// The search that goes with the field.
#[derive(Default)]
pub(super) struct InText {
    words: SearchWords,
    asked: Asked,
    /// Taking it away drops the answer, so a late one never comes in place of a newer one.
    _asking: Option<Task<()>>,
}

impl DocsPage {
    /// Something else is typed, or may be asked now: ask, unless it's the same search.
    pub(in crate::docs::page) fn look_in_texts(&mut self, cx: &mut Context<Self>) {
        let words = SearchWords::typed(&self.overview.typed);
        let has_it = self.client.server_has_doc_search() && !words.is_empty();
        let Some(place) = self.place.as_ref().filter(|_| has_it) else {
            self.overview.in_text = InText::default();
            return;
        };
        let connected = self.client.connection() == ConnectionState::Online;
        let now = &self.overview.in_text;
        let goes_on = match now.asked {
            Asked::Sent(Remote::Loading | Remote::Loaded(_)) => true,
            Asked::Sent(Remote::Failed(_)) | Asked::Not | Asked::NotConnected => false,
        };
        if now.words == words && goes_on {
            return;
        }
        if !connected {
            self.overview.in_text = InText {
                words,
                asked: Asked::NotConnected,
                _asking: None,
            };
            return cx.notify();
        }
        let (client, rt, id) = (self.client.clone(), self.rt.clone(), place.id);
        let (query, looked_for) = (self.overview.typed.clone(), words.clone());
        let asking = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let job = rt.spawn(async move {
                let found = client.search_docs(id, &query).await?;
                let hits = found.hits.into_iter().map(|hit| Hit {
                    doc: hit.doc_id,
                    at: hit.at,
                    piece: Piece::of(&hit.piece, &looked_for),
                });
                Ok(Hits {
                    all: hits.collect(),
                    has_more: found.has_more,
                })
            });
            let found = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                this.overview.in_text.asked = Asked::Sent(found);
                // With nothing found by name, the keys go to the first of these.
                this.keep_cursor();
                cx.notify();
            });
        });
        self.overview.in_text = InText {
            words,
            asked: Asked::Sent(Remote::Loading),
            _asking: Some(asking),
        };
        cx.notify();
    }

    /// Ask again after it failed.
    pub(super) fn look_in_texts_again(&mut self, cx: &mut Context<Self>) {
        self.overview.in_text = InText::default();
        self.look_in_texts(cx);
    }

    /// The names say nothing of what's typed, and the text of pages doesn't either.
    pub(super) fn looked_in_texts(&self) -> bool {
        matches!(self.overview.in_text.asked, Asked::Sent(Remote::Loaded(_)))
    }

    /// What's found, but for pages that `is_named` says were found by name.
    fn hits<'a>(&'a self, is_named: impl Fn(DocId) -> bool + 'a) -> impl Iterator<Item = &'a Hit> {
        let hits = match &self.overview.in_text.asked {
            Asked::Sent(Remote::Loaded(hits)) => &hits.all[..],
            _ => &[],
        };
        hits.iter().filter(move |hit| !is_named(hit.doc))
    }

    /// The section under the names, of which there are `named`; `None` if there's nothing to say.
    pub(super) fn found_in_text(&self, named: &[DocId]) -> Option<Section<'_>> {
        let mut entries: Vec<Entry<'_>> = Vec::new();
        let mut count = None;
        match &self.overview.in_text.asked {
            Asked::Not => return None,
            Asked::NotConnected => entries.push(Entry::Said(NOT_CONNECTED)),
            Asked::Sent(Remote::Loading) => entries.push(Entry::Said(LOOKING)),
            Asked::Sent(Remote::Failed(why)) => entries.push(Entry::NotSearched(why)),
            Asked::Sent(Remote::Loaded(hits)) => {
                let is_named = named.to_vec();
                let hits_here = self.hits(move |doc| is_named.contains(&doc));
                let there: Vec<_> = hits_here
                    .filter_map(|hit| Some((self.find(hit.doc)?, hit)))
                    .collect();
                let all = there.len();
                entries.extend(there.into_iter().enumerate().map(|(ix, (doc, hit))| {
                    Entry::Doc(Listed {
                        piece: Some(&hit.piece),
                        ..Listed::alone(doc, (ix + 1, all))
                    })
                }));
                count = (all > 0).then_some(all);
                match (all, hits.has_more) {
                    (_, true) => entries.push(Entry::Said(HAS_MORE)),
                    (0, false) if named.is_empty() => return None,
                    (0, false) => entries.push(Entry::Said(NO_OTHER)),
                    _ => {}
                }
            }
        }
        Some(Section {
            name: "In the text".into(),
            count,
            is_top: false,
            entries,
        })
    }

    /// The words that `doc` was found by, if that's why it's in the list now.
    pub(in crate::docs::page) fn wanted_in(&self, doc: DocId) -> Option<Wanted> {
        let words = find::words(&self.overview.typed);
        let is_named = |doc| {
            let title = self.find(doc).map(|d| d.title.as_str());
            title.is_some_and(|title| find::rank(title, &words).is_some())
        };
        let hit = self.hits(is_named).find(|hit| hit.doc == doc)?;
        Some(Wanted {
            words: self.overview.in_text.words.clone(),
            at: hit.at,
        })
    }
}
