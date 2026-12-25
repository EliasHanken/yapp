//! The last pictures of videos you stopped by playing another: one each, and only of the
//! last few, as each takes the memory of a whole picture.

use std::collections::VecDeque;
use std::rc::Rc;

use gpui::{App, Entity};

use super::Seen;
use crate::share_video::Video;

/// At 1080p, the most a video is decoded at, that's about 12 MB.
pub(super) const KEPT: usize = 4;

/// The newest last. Whatever leaves it is let go of.
#[derive(Default)]
pub(super) struct Stills(VecDeque<(Rc<Seen>, Entity<Video>)>);

impl Stills {
    pub(super) fn keep(&mut self, seen: Rc<Seen>, picture: Entity<Video>, cx: &mut App) {
        self.0.push_back((seen, picture));
        if self.0.len() > KEPT
            && let Some((_, oldest)) = self.0.pop_front()
        {
            Video::end(&oldest, cx);
        }
    }

    pub(super) fn of(&self, seen: &Seen) -> Option<&Entity<Video>> {
        let (_, picture) = self.0.iter().find(|(kept, _)| kept.is(seen))?;
        Some(picture)
    }

    /// Hands it back, to go on from.
    pub(super) fn take(&mut self, seen: &Seen) -> Option<Entity<Video>> {
        let at = self.0.iter().position(|(kept, _)| kept.is(seen))?;
        Some(self.0.remove(at)?.1)
    }

    pub(super) fn keep_only(&mut self, is_there: impl Fn(&Seen) -> bool, cx: &mut App) {
        self.0.retain(|(seen, picture)| {
            let stays = is_there(seen);
            if !stays {
                Video::end(picture, cx);
            }
            stays
        });
    }

    #[cfg(test)]
    pub(super) fn count(&self) -> usize {
        self.0.len()
    }
}
