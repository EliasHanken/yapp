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
            let edge = self.held_until(timeline, toward, from)?;
            let mut rows = cache.rows_with_images(timeline, toward, from, edge, AT_ONCE)?;
            let farthest = match toward {
                Toward::Older => rows.first(),
                Toward::Newer => rows.last(),
            };
            let farthest = farthest.and_then(|row| timeline.place_of(row));
            let all_held = rows.len() < AT_ONCE;
            rows.retain(&shown);
            let end = all_held && edge.is_none();
            if end || !rows.is_empty() {
                return Ok(MoreImages { rows, end });
            }
            if let (false, Some(farthest)) = (all_held, farthest) {
                from = farthest;
                continue;
            }
            let Some(edge) = edge.filter(|_| pages_left > 0) else {
                return Ok(MoreImages { rows, end });
            };
            pages_left -= 1;
            // None as far as there: what's loaded next is beyond it.
            from = edge;
            self.load_beyond(timeline, toward, edge).await?;
        }
    }

    /// Where what's held of `timeline` without a gap ends, `toward` older or newer from the
    /// message at `from`; `None` if there's no more that way.
    fn held_until(&self, timeline: Timeline, toward: Toward, from: Seq) -> Result<Option<Seq>> {
        // All of it is held from there on.
        let Some(newest_stretch) = self.newest_stretch(timeline)? else {
            return Ok(None);
        };
        let edge = match (toward, newest_stretch <= from) {
            (Toward::Older, true) => Some(newest_stretch),
            (Toward::Newer, true) => None,
            (_, false) => (self.shared.cache.stretch_edge(timeline, toward, from))?,
        };
        // The first message there is.
        Ok(edge.filter(|edge| toward == Toward::Newer || edge.get() > 1))
    }

    /// Where the newest stretch held of `timeline` starts, if there's more before it.
    fn newest_stretch(&self, timeline: Timeline) -> Result<Option<Seq>> {
        match timeline {
            Timeline::Channel(channel) => self.shared.cache.older_cursor(channel),
            Timeline::Thread { root, .. } => self.shared.cache.thread_older_cursor(root),
        }
    }

    /// Load the page of history `toward` older or newer from the `edge` of what's held.
    async fn load_beyond(&self, timeline: Timeline, toward: Toward, edge: Seq) -> Result<()> {
        let sh = &self.shared;
        let page = match toward {
            Toward::Older => Page::Before(edge),
            Toward::Newer => Page::After(edge),
        };
        match timeline {
            // Nothing may be held yet: the newest page is another request.
            Timeline::Channel(channel)
                if toward == Toward::Older && self.newest_stretch(timeline)? == Some(edge) =>
            {
                self.load_older(channel).await?;
            }
            Timeline::Channel(channel) => {
                let page = sh.api.history(channel, page).await?;
                sh.cache.apply_messages(page.messages).await?;
                sh.messages_changed(channel);
            }
            Timeline::Thread { channel, root } => {
                crate::threads::load_page(sh, channel, root, page).await?;
            }
        }
        Ok(())
    }
}
