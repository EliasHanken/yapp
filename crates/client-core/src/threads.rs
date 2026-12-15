//! Catching threads up (ADR-0015, threads plan slice 3). Replies only in a thread aren't
//! replayed on reconnect; their summaries are, and a summary that counts more replies
//! than the cache holds leaves a hole at the thread's end (`Cache::thread_hole`). It is
//! filled when the thread is opened, and at once for the thread the app shows and for
//! threads you're in (`engine::hole_filler`), as channel holes are.

use yapp_domain::{ChannelId, MessageId};
use yapp_protocol::http::{MessageDto, ThreadPageResponse};

use crate::api::{PAGE_LIMIT, Page};
use crate::cache::Timeline;
use crate::engine::Shared;
use crate::error::Result;

/// Fetch what the cache lacks of the thread under `root` (a message in `channel`), and
/// anything newer than its summary says: the replies after those held without gaps, a
/// page at a time, or, with none held or more than a page missing, the newest page
/// (older replies then load on scrolling up). Returns how many replies arrived.
pub(crate) async fn catch_up(sh: &Shared, channel: ChannelId, root: MessageId) -> Result<usize> {
    let from = match sh.cache.thread_cursor(root)? {
        Some((held, last))
            if held.get() > 0 && last.get() - held.get() <= i64::from(PAGE_LIMIT) =>
        {
            held
        }
        _ => {
            let page = sh.api.thread_page(channel, root, Page::Latest).await?;
            let n = page.messages.len();
            let timeline = Timeline::Thread { channel, root };
            let delta = sh
                .cache
                .adopt_latest_page(timeline, with_root(page))
                .await?;
            sh.applied(&delta);
            return Ok(n);
        }
    };
    let mut after = from;
    let mut arrived = 0;
    loop {
        let page = sh
            .api
            .thread_page(channel, root, Page::After(after))
            .await?;
        let more = page.has_more;
        let newest = page.messages.iter().filter_map(|m| m.thread_seq).max();
        arrived += page.messages.len();
        let delta = sh.cache.apply_messages(with_root(page)).await?;
        sh.applied(&delta);
        match newest {
            Some(newest) if more => after = newest,
            _ => return Ok(arrived),
        }
    }
}

/// Fetch the page of replies before the newest run held in the thread under `root`.
/// Returns how many arrived (0 once the thread's start is held).
pub(crate) async fn load_older(sh: &Shared, channel: ChannelId, root: MessageId) -> Result<usize> {
    let Some(before) = sh.cache.thread_older_cursor(root)? else {
        return Ok(0);
    };
    let page = sh
        .api
        .thread_page(channel, root, Page::Before(before))
        .await?;
    let n = page.messages.len();
    let delta = sh.cache.apply_messages(with_root(page)).await?;
    sh.applied(&delta);
    Ok(n)
}

/// A page's replies, and its root last: the root carries the thread's summary.
fn with_root(page: ThreadPageResponse) -> Vec<MessageDto> {
    let mut messages = page.messages;
    messages.push(page.root);
    messages
}
