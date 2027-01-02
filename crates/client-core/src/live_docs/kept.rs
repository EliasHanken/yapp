//! The pages opened last, kept on this device to be read without a connection (#1249).
//!
//! - **Only what the server said** is kept, and when. What you wrote on top has its own place.
//! - **Shown only without a connection**, and read only: with one, the page comes from the server,
//!   so nobody sees one they lost. Its whole text is asked for anew then, never what's missing in
//!   this one: a page that lay here for weeks may be from before a backup was restored.
//! - **The server decides** who sees a page. What it says is gone, or doesn't list any more, goes
//!   from the disk as well: it's asked on each connection ([`connected`]) and once a day
//!   ([`look_after`]). What it hasn't said for 30 days goes too.

#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;
use yapp_domain::{DocId, WorkspaceId};
use yapp_protocol::docs::{DocSummaryDto, DocsResponse};
use yapp_protocol::http::ErrorCode;

use super::{Going, LiveDocs};
use crate::api::ApiError;
use crate::cache::Cache;
use crate::cache::doc_pages::KeptPage;
use crate::client::ClientHandle;
use crate::engine::{Shared, now_ms};
use crate::fetching::fetch_until_held;
use crate::panels::a_moment;

/// What others write in a page is kept after so long, once for all of it.
const KEEP_PAGE_AFTER: Duration = Duration::from_secs(30);

/// After a page couldn't be deleted from the disk, until that's tried again.
pub(super) const FORGET_AGAIN: Duration = Duration::from_secs(5);

/// How often it's looked whether a list is a day old, or a page too old: a computer that sleeps
/// stops the clock that waits.
const LOOK_EVERY: Duration = Duration::from_secs(60 * 60);
const DAY_MS: i64 = 24 * 60 * 60 * 1_000;

/// How it goes with a page that's open, on this device's disk.
#[derive(Default)]
pub(super) struct Keeping {
    /// What's there of it, until it's shown or the server gives the page.
    on_disk: Option<KeptPage>,
    /// That's what is here, and the server had it so then.
    pub(super) shown_from: Option<i64>,
    /// When the page is to be kept as it is.
    pub(super) due: Option<Instant>,
    /// Somebody opened it since it was kept.
    is_new: bool,
    /// The server had it as it is here at least until then.
    seen_ms: i64,
    /// It's to go from the disk then. None once it has.
    pub(super) forget_at: Option<Instant>,
}

impl Keeping {
    /// The page is gone, or you don't see it any more.
    pub(super) fn forgotten() -> Keeping {
        Keeping {
            forget_at: Some(Instant::now()),
            ..Keeping::default()
        }
    }

    /// The server took it from this device, and may give it again. What's shown stays until it
    /// says more.
    pub(super) fn isnt_yours_for_now(&mut self) {
        *self = Keeping {
            shown_from: self.shown_from,
            ..Keeping::forgotten()
        };
    }
}

impl Going {
    pub(super) fn with_page(page: Option<KeptPage>, connected: bool) -> Going {
        let mut going = Going::new(connected);
        going.keeping.on_disk = page;
        if !connected {
            going.show_kept();
        }
        going
    }

    /// The server said what's here, and not only this device's disk.
    pub(super) fn is_known(&self) -> bool {
        self.doc.is_some() && self.keeping.shown_from.is_none()
    }

    /// The server can't be asked: without anything here, what's on the disk is shown.
    pub(super) fn show_kept(&mut self) {
        if self.doc.is_some() || self.gone {
            return;
        }
        if let Some(page) = self.keeping.on_disk.take() {
            self.page.start_anew(0, page.text);
            self.doc = Some(page.doc);
            self.keeping.shown_from = Some(page.seen_ms);
        }
    }

    /// The server gave the page. It's kept if it `is_open`: if this device was cut off since, the
    /// server may have said meanwhile that you don't see it.
    pub(super) fn was_given(&mut self, is_open: bool) {
        self.keeping = Keeping {
            due: is_open.then(Instant::now),
            forget_at: self.keeping.forget_at.filter(|_| !is_open),
            is_new: self.page.has_views(),
            seen_ms: now_ms(),
            ..Keeping::default()
        };
    }

    /// Others wrote in it, or it's called something else.
    pub(super) fn page_changed(&mut self) {
        if self.opened {
            let due = Instant::now() + KEEP_PAGE_AFTER;
            self.keeping.due.get_or_insert(due);
        }
    }

    /// Nobody may look at it here any more.
    pub(super) fn is_left(&mut self) {
        if self.opened && !self.page.has_views() {
            self.keeping.due = Some(Instant::now());
        }
    }

    /// From now on nobody tells this device what's new in it.
    pub(super) fn stops_being_live(&mut self) {
        if self.opened {
            (self.keeping.due, self.keeping.seen_ms) = (Some(Instant::now()), now_ms());
        }
    }

    /// The page as the server has it, if that's to be kept, and whether it was opened since that
    /// was done last.
    pub(super) fn newest_page(&mut self) -> Option<(KeptPage, bool)> {
        let due = self.keeping.due.take();
        if !self.is_known() || !(self.opened || due.is_some()) {
            return None;
        }
        let page = KeptPage {
            doc: self.doc.clone()?,
            text: self.page.theirs().to_owned(),
            seen_ms: match self.opened {
                true => now_ms(),
                false => self.keeping.seen_ms,
            },
        };
        Some((page, std::mem::take(&mut self.keeping.is_new)))
    }
}

impl ClientHandle {
    /// The pages of `workspace` that can be read without a connection, as a list of docs: what to
    /// show when the server's can't be had. By it you may change nothing: what you may is the
    /// server's to say, and it may say something else by now.
    pub fn kept_docs(&self, workspace: WorkspaceId) -> DocsResponse {
        let docs = self.shared.cache.kept_docs(workspace);
        let mut docs = docs.unwrap_or_else(|e| {
            tracing::warn!("reading which pages are kept failed: {e}");
            Vec::new()
        });
        for doc in &mut docs {
            (doc.may_change, doc.may_delete) = (Some(false), Some(false));
        }
        DocsResponse {
            docs,
            ..DocsResponse::default()
        }
    }
}

#[cfg(feature = "testing")]
impl ClientHandle {
    /// Pretend that the page `doc` was opened here before, and said `text` then, for an app's
    /// tests with an offline client.
    pub async fn pretend_doc_kept(&self, doc: DocSummaryDto, text: &str, seen_ms: i64) {
        let text = text.to_owned();
        keep(&self.shared, KeptPage { doc, text, seen_ms }, true).await;
    }

    /// The text that's kept of the page `doc` on this device's disk.
    pub fn keeps_doc_page(&self, doc: DocId) -> Option<String> {
        Some(read(&self.shared, doc)?.text)
    }
}

/// Whether a page is kept here. Then the server had docs when it was last asked, and people typed
/// in them together: right after a start that's all there is to know it by.
pub(crate) fn any(cache: &Cache) -> bool {
    let kept = cache.workspaces_of_doc_pages(i64::MAX).unwrap_or_else(|e| {
        tracing::warn!("reading whether pages are kept failed: {e}");
        Vec::new()
    });
    !kept.is_empty()
}

/// What's kept of the page `id`.
pub(super) fn read(sh: &Shared, id: DocId) -> Option<KeptPage> {
    let page = sh.cache.doc_page(id);
    page.unwrap_or_else(|e| {
        tracing::warn!("reading a kept page failed: {e}");
        None
    })
}

pub(super) async fn keep(sh: &Shared, page: KeptPage, is_new: bool) {
    if let Err(e) = sh.cache.keep_doc_page(page, is_new).await {
        tracing::warn!("keeping a page failed: {e}");
    }
}

/// Whether the page `id` is gone from the disk.
pub(super) async fn forget(sh: &Shared, id: DocId) -> bool {
    let forgotten = sh.cache.forget_doc_page(id).await;
    forgotten
        .inspect_err(|e| tracing::warn!("forgetting a page failed: {e}"))
        .is_ok()
}

/// The server lists these docs of `workspace` and no others: what's kept of the others goes, and
/// one that's open is asked for again.
pub(crate) async fn listed(
    sh: &Arc<Shared>,
    workspace: WorkspaceId,
    docs: &[DocSummaryDto],
) -> crate::error::Result<()> {
    let seen: HashSet<DocId> = docs.iter().map(|doc| doc.id).collect();
    for open in sh.live_docs.all() {
        let is_lost = {
            let going = open.lock();
            let of = going.doc.as_ref().map(|doc| doc.workspace_id);
            going.opened && of == Some(workspace) && !seen.contains(&open.id)
        };
        if is_lost {
            LiveDocs::over(sh, open.id);
        }
    }
    sh.cache.keep_only_docs(workspace, seen, now_ms()).await
}

/// The server says that what was asked for isn't there for you.
pub(crate) fn sees_none(error: &ApiError) -> bool {
    let code = match error {
        ApiError::Status { code, .. } => code,
        _ => return false,
    };
    matches!(code, ErrorCode::NotFound | ErrorCode::Forbidden)
}

/// There's a new connection: the server is asked which of the kept pages you still see, until it
/// has answered. Without docs there you see none.
pub(crate) fn connected(sh: &Arc<Shared>, has_docs: bool) {
    fetch_until_held(sh, "which kept pages you see", move |sh| async move {
        if !has_docs {
            return sh.cache.forget_doc_pages().await;
        }
        if !sh.cache.workspaces_of_doc_pages(i64::MAX)?.is_empty() {
            // Everyone connects again at once after the server restarted.
            tokio::time::sleep(a_moment()).await;
        }
        ask(&sh, i64::MAX).await
    });
}

/// Ask which docs there are in the workspaces of the kept pages that the server hasn't given or
/// listed since `before_ms`.
async fn ask(sh: &Arc<Shared>, before_ms: i64) -> crate::error::Result<()> {
    for workspace in sh.cache.workspaces_of_doc_pages(before_ms)? {
        let path = format!("/v1/workspaces/{workspace}/docs");
        let docs = match sh.api.get_json::<DocsResponse>(&path).await {
            Ok(answer) => answer.docs,
            Err(e) if sees_none(&e) => Vec::new(),
            Err(e) => return Err(e.into()),
        };
        listed(sh, workspace, &docs).await?;
    }
    Ok(())
}

/// See to what's kept now and then, until the client shuts down.
pub(crate) async fn look_after(sh: Arc<Shared>) {
    let mut tick = tokio::time::interval(LOOK_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            () = sh.cancel.cancelled() => return,
        }
        look(&sh, now_ms()).await;
    }
}

/// What the server hasn't said for too long goes. With a connection it's asked once a day: it
/// doesn't tell a device that shows neither the page nor the list.
async fn look(sh: &Arc<Shared>, now_ms: i64) {
    if let Err(e) = sh.cache.forget_old_doc_pages(now_ms).await {
        tracing::warn!("letting go of old pages failed: {e}");
    }
    if !sh.live_docs.lock().connected {
        return;
    }
    if let Err(e) = ask(sh, now_ms.saturating_sub(DAY_MS)).await {
        // The next time it's asked again.
        tracing::debug!("asking which kept pages you see failed: {e}");
    }
}
