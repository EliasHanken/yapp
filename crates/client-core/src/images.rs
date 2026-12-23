//! Stepping from image to image through a channel or a thread (#147), as the desktop's
//! image viewer does: the images held here first, then history loaded from the server
//! until there's one.

use yapp_domain::Seq;

use crate::api::Page;
use crate::cache::{MessageView, Timeline};
use crate::client::ClientHandle;
use crate::error::{ClientError, Result};

/// The most messages one look brings.
const AT_ONCE: usize = 20;

/// Which way to look in a timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toward {
    Older,
    Newer,
}

/// What [`ClientHandle::more_images`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoreImages {
    /// The nearest messages with an image, in the list's order.
    pub rows: Vec<MessageView>,
    /// There are no more that way after these.
    pub end: bool,
}

impl ClientHandle {
    /// The nearest messages in `timeline` with an image, `toward` older or newer ones
    /// than the message at `from` (`None`: one still being sent, which comes after them
    /// all), without those `shown` says no to. With none held, the history that's missing
    /// there is loaded until there's one, at most `pages` pages of it: 0 looks only at
    /// what's here.
    pub async fn more_images(
        &self,
        timeline: Timeline,
        toward: Toward,
        from: Option<Seq>,
        pages: usize,
        shown: impl Fn(&MessageView) -> bool,
    ) -> Result<MoreImages> {
        let cache = &self.shared.cache;
        let mut from = match from {
            Some(from) => from,
            None => Seq::try_from(i64::MAX).map_err(|e| ClientError::Corrupt(e.to_string()))?,
        };
        let mut pages_left = pages;
        loop {
            // Rows may be held beyond a stretch that isn't (an earlier visit's, or since
            // one): only as far as that, or the images missing there would be passed over.
            let gap = match toward {
                Toward::Older => self.older_start(timeline)?,
                Toward::Newer => self.newer_end(timeline, from)?,
            };
            let until = gap.filter(|edge| toward == Toward::Newer || *edge <= from);
            let mut rows = cache.rows_with_images(timeline, toward, from, until, AT_ONCE)?;
            let farthest = match toward {
                Toward::Older => rows.first(),
                Toward::Newer => rows.last(),
            };
            let farthest = farthest.and_then(|row| timeline.place_of(row));
            let all_held = rows.len() < AT_ONCE;
            rows.retain(&shown);
            let end = all_held && gap.is_none();
            if end || !rows.is_empty() {
                return Ok(MoreImages { rows, end });
            }
            if let (false, Some(farthest)) = (all_held, farthest) {
                from = farthest;
                continue;
            }
            if pages_left == 0 {
                return Ok(MoreImages { rows, end });
            }
            pages_left -= 1;
            // None as far as there: what's loaded next is beyond it.
            from = until.unwrap_or(from);
            match (toward, gap) {
                (Toward::Newer, Some(end)) => self.load_after(timeline, end).await?,
                _ => self.load_before(timeline).await?,
            }
        }
    }

    /// Where what's held of `timeline` without a gap starts, if there's more before it.
    fn older_start(&self, timeline: Timeline) -> Result<Option<Seq>> {
        match timeline {
            Timeline::Channel(channel) => self.shared.cache.older_cursor(channel),
            Timeline::Thread { root, .. } => self.shared.cache.thread_older_cursor(root),
        }
    }

    /// Where what's held of `timeline` from `from` on ends, if more is held after a gap.
    fn newer_end(&self, timeline: Timeline, from: Seq) -> Result<Option<Seq>> {
        match self.older_start(timeline)? {
            Some(newest_stretch) if newest_stretch > from => {
                self.shared.cache.stretch_end(timeline, from)
            }
            _ => Ok(None),
        }
    }

    /// Load the page of history before the newest stretch held.
    async fn load_before(&self, timeline: Timeline) -> Result<()> {
        match timeline {
            Timeline::Channel(channel) => self.load_older(channel).await?,
            Timeline::Thread { channel, root } => self.load_older_in_thread(channel, root).await?,
        };
        Ok(())
    }

    /// Load the page of history after `end`.
    async fn load_after(&self, timeline: Timeline, end: Seq) -> Result<()> {
        let sh = &self.shared;
        match timeline {
            Timeline::Channel(channel) => {
                let page = sh.api.history(channel, Page::After(end)).await?;
                sh.cache.apply_messages(page.messages).await?;
                sh.messages_changed(channel);
            }
            Timeline::Thread { channel, root } => {
                crate::threads::load_after(sh, channel, root, end).await?
            }
        }
        Ok(())
    }
}
