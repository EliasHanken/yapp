//! The sizes a person's picture comes in, and their status badge on its corner. Pick
//! the size by where it sits; the badge scales with it and stays legible.

use gpui::{AnyElement, Hsla};
use yapp_domain::Status;

use crate::status;
use crate::theme::{LAYOUT, Theme};

/// Where a picture sits decides its size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AvatarSize {
    /// In a sidebar row: 18 px.
    Row,
    /// In a list of people: 24 px.
    List,
    /// In the lists beside a channel: 26 px.
    Beside,
    /// Beside a message, in the profile bar and in the Members dialog: 28 px.
    Message,
}

impl AvatarSize {
    /// Across, in px.
    pub const fn px(self) -> f32 {
        match self {
            AvatarSize::Row => 18.0,
            AvatarSize::List => 24.0,
            AvatarSize::Beside => 26.0,
            AvatarSize::Message => LAYOUT.avatar_size,
        }
    }
}

/// A status badge's measurements.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Badge {
    /// The dot across.
    pub dot: f32,
    /// The ring of background colour around the dot, cutting it out of the picture.
    pub ring: f32,
}

/// The badge for a picture `size` across: about a third of it, never smaller than a
/// shape you can still tell apart (6 px), ringed by 2 px or more.
pub fn badge_for(size: f32) -> Badge {
    Badge {
        dot: (size * 0.38).round().max(6.0),
        ring: (size * 0.08).round().max(2.0),
    }
}

/// `picture` with `status` on its corner, ringed in `ring` (the colour behind it).
pub fn with_status(
    picture: AnyElement,
    size: AvatarSize,
    shown: Status,
    ring: Hsla,
    t: &Theme,
) -> AnyElement {
    status::with_status(picture, size.px(), shown, ring, t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_grow_in_order() {
        let sizes = [
            AvatarSize::Row,
            AvatarSize::List,
            AvatarSize::Beside,
            AvatarSize::Message,
        ];
        assert!(sizes.windows(2).all(|w| w[0].px() < w[1].px()));
    }

    #[test]
    fn the_badge_stays_legible_and_never_swamps_the_picture() {
        for size in [12.0, 18.0, 24.0, 28.0, 36.0, 64.0] {
            let b = badge_for(size);
            assert!(b.dot >= 6.0, "{size}: dot {}", b.dot);
            assert!(b.ring >= 2.0, "{size}: ring {}", b.ring);
            if size >= 18.0 {
                assert!(b.dot + 2.0 * b.ring <= size * 0.65, "{size}: {b:?}");
            }
        }
        assert_eq!(
            badge_for(18.0),
            Badge {
                dot: 7.0,
                ring: 2.0
            }
        );
    }
}
