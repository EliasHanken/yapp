//! Where you were mentioned in docs (`docs.comments.v1`, docs/plans/2026-12-27-docs.md, slice
//! 16). The server keeps that list apart from the inbox; here it's held beside it and shown in
//! it, with [`merge`](super::merge).
//!
//! The server knows which you're done with, not which you've seen: that's kept on this device,
//! as is what you finished until the server took it. All of it is in the preferences.

use std::collections::HashSet;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use yapp_domain::{DocCommentId, DocId, DocMentionId, WorkspaceId};
use yapp_protocol::docs_comments::DocMentionDto;
use yapp_protocol::http::UserDto;

use super::board::Look;
use super::rows::InboxKey;
use super::sync::{Failed, is_final};
use crate::api::ApiError;
use crate::cache::Cache;
use crate::client::ClientEvent;
use crate::engine::Shared;
use crate::error::{ClientError, Result};

/// The preference that holds the server's list, so it shows before connecting.
const HELD: &str = "doc_mentions";
/// The preference that holds what you've seen, and what the server hasn't taken yet.
const MARKS: &str = "doc_mentions_marks";
/// Most that are remembered as seen: twice what the server lists. One of a page you lost isn't
/// listed, and isn't new again once you see the page.
const MOST_SEEN: usize = 400;

#[derive(Default)]
pub(super) struct DocMentions {
    /// As the server listed them, those you're done with too, the newest first.
    held: Vec<Arc<DocMentionDto>>,
    marks: Marks,
    /// Where any were since the app started: a page you lost there may come back.
    places: HashSet<WorkspaceId>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Marks {
    /// Those you've looked at, the latest last.
    seen: Vec<DocMentionId>,
    /// What you finished (`true`) or put back that the server hasn't taken yet, in that order.
    waiting: Vec<(DocMentionId, bool)>,
}

impl Marks {
    fn saw(&mut self, mentions: Vec<DocMentionId>) {
        self.seen.extend(mentions);
        let too_many = self.seen.len().saturating_sub(MOST_SEEN);
        self.seen.drain(..too_many);
    }

    /// Your last word on each is what counts.
    fn change(&mut self, mentions: &[DocMentionId], done: bool) {
        self.waiting.retain(|(id, _)| !mentions.contains(id));
        self.waiting.extend(mentions.iter().map(|id| (*id, done)));
    }

    fn done(&self, mention: &DocMentionDto) -> bool {
        let waiting = self.waiting.iter().find(|(id, _)| *id == mention.id);
        waiting.map_or(mention.done, |(_, done)| *done)
    }
}

impl DocMentions {
    /// What `cache` kept from last time.
    pub(super) fn restored(cache: &Cache) -> Self {
        fn kept<T: Default + for<'a> Deserialize<'a>>(cache: &Cache, key: &str) -> T {
            let json = cache.pref(key).unwrap_or_else(|e| {
                tracing::debug!(error = %e, key, "reading a preference failed");
                None
            });
            json.and_then(|json| serde_json::from_str(&json).ok())
                .unwrap_or_default()
        }
        let held: Vec<Arc<DocMentionDto>> = (kept::<Vec<DocMentionDto>>(cache, HELD).into_iter())
            .map(Arc::new)
            .collect();
        DocMentions {
            places: held.iter().map(|m| m.workspace_id).collect(),
            held,
            marks: kept(cache, MARKS),
        }
    }

    /// Those you aren't done with, and whether you've seen each.
    pub(super) fn open(&self) -> impl Iterator<Item = (&Arc<DocMentionDto>, bool)> {
        let seen: HashSet<DocMentionId> = self.marks.seen.iter().copied().collect();
        (self.held.iter())
            .filter(|m| !self.marks.done(m))
            .map(move |m| (m, seen.contains(&m.id)))
    }

    pub(super) fn waiting(&self) -> usize {
        self.marks.waiting.len()
    }

    /// Whether another list of docs in `workspace` may be one of mentions too.
    pub(super) fn are_in(&self, workspace: WorkspaceId) -> bool {
        self.places.contains(&workspace)
    }

    /// `user` is called something else now, or has another picture.
    pub(super) fn rename(&mut self, user: &UserDto) {
        for mention in &mut self.held {
            let by = mention.by.as_ref();
            if by.is_some_and(|by| by.id == user.id && by != user) {
                Arc::make_mut(mention).by = Some(user.clone());
            }
        }
    }
}

fn json<T: Serialize>(what: &T) -> Result<String> {
    serde_json::to_string(what)
        .map_err(|e| ClientError::Corrupt(format!("encoding mentions in docs: {e}")))
}

impl Shared {
    /// Change what's marked, once that's on its way to the disk.
    fn mark_doc_mentions(&self, change: impl FnOnce(&mut Marks)) -> Result<()> {
        let mut docs = self.inbox.docs();
        let mut marks = docs.marks.clone();
        change(&mut marks);
        if marks != docs.marks {
            self.cache.queue_pref(MARKS, &json(&marks)?)?;
            docs.marks = marks;
        }
        Ok(())
    }

    /// Finish `mentions`, or put them back, here; the server hears of it in its turn.
    pub(super) fn change_doc_mentions(&self, mentions: &[DocMentionId], done: bool) -> Result<()> {
        self.mark_doc_mentions(|marks| marks.change(mentions, done))?;
        self.look_at_inbox(Look::doc_mentions());
        self.inbox.doc_sync.wake();
        Ok(())
    }

    /// You looked at the page `doc`, or at that `thread` of it.
    pub(super) fn saw_doc_mentions(&self, doc: DocId, thread: Option<DocCommentId>) {
        let unseen: Vec<DocMentionId> = (self.inbox.docs().open())
            .filter(|(m, seen)| !seen && m.doc_id == doc && m.thread == thread)
            .map(|(m, _)| m.id)
            .collect();
        if unseen.is_empty() {
            return;
        }
        if let Err(e) = self.mark_doc_mentions(|marks| marks.saw(unseen)) {
            tracing::debug!(error = %e, "noting a seen mention in a doc failed");
        }
        self.look_at_inbox(Look::doc_mentions());
    }

    /// The server lists `mentions` now.
    pub(super) fn hold_doc_mentions(&self, mentions: Vec<DocMentionDto>) {
        {
            let mut docs = self.inbox.docs();
            if docs.held.iter().map(|m| &**m).eq(&mentions) {
                return;
            }
            let kept = json(&mentions).and_then(|json| self.cache.queue_pref(HELD, &json));
            if let Err(e) = kept {
                tracing::debug!(error = %e, "keeping mentions in docs failed");
            }
            docs.places.extend(mentions.iter().map(|m| m.workspace_id));
            docs.held = mentions.into_iter().map(Arc::new).collect();
        }
        self.look_at_inbox(Look::doc_mentions());
    }

    /// This server has none: nothing of them is kept.
    pub(super) fn forget_doc_mentions(&self) {
        {
            let mut docs = self.inbox.docs();
            if docs.held.is_empty() && docs.marks == Marks::default() {
                return;
            }
            *docs = DocMentions::default();
            for key in [HELD, MARKS] {
                if let Err(e) = self.cache.queue_no_pref(key) {
                    tracing::debug!(error = %e, key, "forgetting mentions in docs failed");
                }
            }
        }
        self.look_at_inbox(Look::doc_mentions());
    }

    /// Read the server's list and hold it.
    pub(super) async fn read_doc_mentions(&self) -> Result<(), ApiError> {
        let _one = self.inbox.doc_sync.one_at_a_time().await;
        let mentions = self.doc_mentions().await?;
        self.hold_doc_mentions(mentions);
        Ok(())
    }

    /// Tell the server of the first change it hasn't taken. Returns whether there was one.
    pub(super) async fn send_doc_mention(&self) -> Result<bool, Failed> {
        // They wait while you try out a role; stopping wakes this.
        if self.api.trying_out().is_on() {
            return Ok(false);
        }
        // No list that was read before the server took it is held after.
        let _one = self.inbox.doc_sync.one_at_a_time().await;
        let first = self.inbox.docs().marks.waiting.first().copied();
        let Some((mention, done)) = first else {
            return Ok(false);
        };
        let taken = match self.set_doc_mention_done(mention, done).await {
            Ok(()) => true,
            // It's gone: there's nothing to be done with.
            Err(ApiError::Status { status: 404, .. }) => true,
            // Refused for good: the server's list says how things are.
            Err(e) if is_final(&e) => {
                tracing::warn!(error = %e, "the server refused a change to a mention in a doc");
                false
            }
            Err(e) => return Err(e.into()),
        };
        // Unless you changed your mind about it meanwhile.
        self.mark_doc_mentions(|marks| marks.waiting.retain(|w| *w != (mention, done)))?;
        if taken {
            let mut docs = self.inbox.docs();
            if let Some(held) = docs.held.iter_mut().find(|m| m.id == mention) {
                Arc::make_mut(held).done = done;
            }
        }
        self.look_at_inbox(Look::doc_mentions());
        if !taken {
            let rows = vec![InboxKey::DocMention(mention)];
            let refused = ClientEvent::InboxChangeRefused { rows, done };
            let _ = self.events.send(refused);
        }
        self.inbox.want_doc_mentions();
        Ok(true)
    }
}
