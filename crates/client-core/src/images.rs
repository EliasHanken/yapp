//! Stepping from image to image through a channel or a thread (#147), as the desktop's
//! image viewer does: the images held here first, then history loaded back from the
//! server until there's one.

use yapp_domain::Seq;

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
    /// all), without those `shown` says no to. With none held, older history is loaded
    /// until there's one, at most `pages` pages of it: 0 looks only at what's here.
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
            // Older rows may be held beyond a stretch that isn't (an earlier visit's):
            // only as far as that, or the images missing there would be passed over.
            let gap = match toward {
                Toward::Older => self.older_start(timeline)?,
                Toward::Newer => None,
            };
            let down_to = gap.filter(|start| *start <= from);
            let mut rows = cache.rows_with_images(timeline, toward, from, down_to, AT_ONCE)?;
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
            // None down to there: what's loaded next is before it.
            from = down_to.unwrap_or(from);
            match timeline {
                Timeline::Channel(channel) => self.load_older(channel).await?,
                Timeline::Thread { channel, root } => {
                    self.load_older_in_thread(channel, root).await?
                }
            };
        }
    }

    /// Where what's held of `timeline` without a gap starts, if there's more before it.
    fn older_start(&self, timeline: Timeline) -> Result<Option<Seq>> {
        match timeline {
            Timeline::Channel(channel) => self.shared.cache.older_cursor(channel),
            Timeline::Thread { root, .. } => self.shared.cache.thread_older_cursor(root),
        }
    }
}
