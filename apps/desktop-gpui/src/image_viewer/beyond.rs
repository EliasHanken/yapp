//! Stepping on from the images the viewer has (#147): near either end it looks for more
//! among the messages held here, and when you step past the last of those, it loads
//! the history that isn't until there's an image, a stretch at a time.

use gpui::{Context, Task, Window};
use yapp_client_core::cache::{MessageView, Timeline};
use yapp_client_core::error::Result;
use yapp_client_core::{ClientError, MoreImages, Toward};
use yapp_domain::Seq;

use super::{ImageViewer, Note};
use crate::errors;
use crate::gallery::Sent;
use crate::image_zoom::Zoom;
use crate::job::Job;
use crate::shell::Shell;

/// How much history one step past the last image held loads at most, in pages of 100
/// messages: a channel without images isn't downloaded whole by one press.
const PAGES_A_STEP: usize = 10;

/// What there is beyond the images the viewer has, either way.
pub(super) struct Beyond {
    /// The channel or thread they're in. `None`: the image is seen by itself.
    timeline: Option<Timeline>,
    older: Side,
    newer: Side,
    /// A step that waits for an image to be found.
    wanted: Option<Toward>,
}

struct Side {
    /// Where the last message this way whose images the viewer has is.
    from: Option<Seq>,
    known: Known,
}

enum Known {
    /// Nothing: look at what's held here.
    Unknown,
    Looking {
        /// Loading history, not only looking at what's held.
        loading: bool,
        /// Dropped with the viewer: it goes no further, and a late answer changes nothing.
        _look: (Job, Task<()>),
    },
    /// There's none held, but history isn't all here that way.
    NoneHeld,
    /// The viewer has the last one.
    End,
}

impl Beyond {
    /// The images of `timeline` around those of `row` in it.
    pub(super) fn around(timeline: Timeline, row: &MessageView) -> Beyond {
        let from = timeline.place_of(row);
        let side = |known| Side { from, known };
        Beyond {
            timeline: Some(timeline),
            older: side(Known::Unknown),
            // One still being sent comes after all the others.
            newer: side(from.map_or(Known::End, |_| Known::Unknown)),
            wanted: None,
        }
    }

    /// None: an image seen by itself.
    pub(super) fn nothing() -> Beyond {
        let end = || Side {
            from: None,
            known: Known::End,
        };
        Beyond {
            timeline: None,
            older: end(),
            newer: end(),
            wanted: None,
        }
    }

    /// The channel or thread they're in, unless the image is seen by itself.
    pub(super) fn timeline(&self) -> Option<Timeline> {
        self.timeline
    }

    /// Whether there may be images the viewer doesn't have.
    pub(super) fn may_have_more(&self) -> bool {
        [&self.older, &self.newer]
            .iter()
            .any(|side| !matches!(side.known, Known::End))
    }

    #[cfg(test)]
    pub(super) fn is_looking(&self) -> bool {
        self.look().is_some()
    }

    /// The job that looks for images.
    #[cfg(test)]
    pub(super) fn look(&self) -> Option<tokio::task::AbortHandle> {
        ([&self.older, &self.newer].into_iter()).find_map(|side| match &side.known {
            Known::Looking {
                _look: (job, _), ..
            } => Some(job.0.clone()),
            _ => None,
        })
    }

    fn side(&mut self, toward: Toward) -> &mut Side {
        match toward {
            Toward::Older => &mut self.older,
            Toward::Newer => &mut self.newer,
        }
    }
}

impl ImageViewer {
    /// Whether a step `toward` leads somewhere: to an image, or to a look for one.
    pub(super) fn can_step(&self, toward: Toward) -> bool {
        let side = match toward {
            Toward::Older => &self.beyond.older,
            Toward::Newer => &self.beyond.newer,
        };
        self.gallery.left(toward) > 0
            || matches!(
                side.known,
                Known::NoneHeld | Known::Looking { loading: true, .. }
            )
    }

    /// Show the next image `toward`, fitted, if there is one.
    fn step(&mut self, toward: Toward) -> bool {
        let by = match toward {
            Toward::Older => -1,
            Toward::Newer => 1,
        };
        let moved = self.gallery.step(by);
        if moved {
            self.beyond.wanted = None;
            self.note = None;
            self.zoom = Zoom::FIT;
            self.press = None;
        }
        moved
    }
}

impl Shell {
    /// ← or →: the next image `toward`, now or once it's found. A key `held` down goes
    /// through those the viewer has, and loads no history.
    pub(super) fn step_image(
        &mut self,
        toward: Toward,
        held: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(viewer) = &mut self.image_viewer else {
            return;
        };
        let ended = matches!(viewer.beyond.side(toward).known, Known::End);
        if !viewer.step(toward) && !ended && !held {
            viewer.beyond.wanted = Some(toward);
        }
        self.look_further(window, cx);
        cx.notify();
    }

    /// Look for more images where the viewer is about to run out: among the messages
    /// held here, and in history that isn't once a step waits for it.
    pub(super) fn look_further(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for toward in [Toward::Older, Toward::Newer] {
            let Some(viewer) = &mut self.image_viewer else {
                return;
            };
            let Some(timeline) = viewer.beyond.timeline else {
                return;
            };
            let wanted = viewer.beyond.wanted == Some(toward);
            let near_the_end = viewer.gallery.left(toward) <= 1;
            let side = viewer.beyond.side(toward);
            let pages = match side.known {
                Known::Unknown if near_the_end => 0,
                Known::NoneHeld if wanted => PAGES_A_STEP,
                _ => continue,
            };
            let from = side.from;
            let client = self.client.clone();
            let shown_anyway = self.shown_anyway.clone();
            let job = self.rt.spawn(async move {
                // As in the list: none from people you blocked, unless you chose to see
                // that message.
                let shown = |m: &MessageView| {
                    !client.is_blocked(m.author.id) || shown_anyway.contains(&m.local_id)
                };
                (client.more_images(timeline, toward, from, pages, shown)).await
            });
            let stops = Job(job.abort_handle());
            let look = cx.spawn_in(window, async move |this, cx| {
                let found = match job.await {
                    Ok(found) => found,
                    Err(e) => Err(ClientError::Io(std::io::Error::other(e))),
                };
                let _ = this.update_in(cx, |s, window, cx| {
                    s.images_found(toward, pages > 0, found, window, cx)
                });
            });
            side.known = Known::Looking {
                loading: pages > 0,
                _look: (stops, look),
            };
            if pages > 0 {
                viewer.note = Some(Note::Said(looking(toward).into()));
            }
        }
    }

    /// A look `toward` ended (`loaded`: it could load history).
    fn images_found(
        &mut self,
        toward: Toward,
        loaded: bool,
        found: Result<MoreImages>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(viewer) = &mut self.image_viewer else {
            return;
        };
        let wanted = viewer.beyond.wanted == Some(toward);
        let side = viewer.beyond.side(toward);
        // What to say if the step that waits for this can't be taken.
        let mut note = None;
        match found {
            Ok(more) => {
                let farthest = match toward {
                    Toward::Older => more.rows.first(),
                    Toward::Newer => more.rows.last(),
                };
                side.known = match (more.end, farthest.is_some()) {
                    (true, _) => Known::End,
                    (false, true) => Known::Unknown,
                    (false, false) => Known::NoneHeld,
                };
                if let Some(farthest) = farthest {
                    let timeline = viewer.beyond.timeline;
                    let from = timeline.and_then(|t| t.place_of(farthest));
                    viewer.beyond.side(toward).from = from;
                }
                if more.end || loaded {
                    note = Some(Note::Said(none_found(toward, more.end).into()));
                }
                let files = more.rows.into_iter().flat_map(Sent::in_message);
                viewer.gallery.extend(toward, files);
            }
            Err(e) => {
                log::warn!("looking for more images: {e}");
                side.known = Known::NoneHeld;
                if loaded {
                    let why = errors::user_message(&e, "the server");
                    let what = match toward {
                        Toward::Older => "older",
                        Toward::Newer => "newer",
                    };
                    let line = format!("Couldn't look for {what} images: {why}");
                    note = Some(Note::Failed(line));
                }
            }
        }
        if wanted
            && !viewer.step(toward)
            && let Some(note) = note
        {
            viewer.beyond.wanted = None;
            viewer.note = Some(note);
        }
        if wanted {
            self.keep_keys_from_arrow(toward, window, cx);
        }
        self.look_further(window, cx);
        cx.notify();
    }
}

/// While history is loaded for a step `toward`.
fn looking(toward: Toward) -> &'static str {
    match toward {
        Toward::Older => "Looking for older images…",
        Toward::Newer => "Looking for newer images…",
    }
}

/// After a step `toward` found none: at the `end`, or as far as one step looks.
fn none_found(toward: Toward, end: bool) -> &'static str {
    match (toward, end) {
        (Toward::Older, true) => "This is the oldest image here",
        (Toward::Newer, true) => "This is the newest image here",
        (_, false) => "No image found yet. Step again to look further.",
    }
}
