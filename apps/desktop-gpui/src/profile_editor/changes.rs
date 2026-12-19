//! What Settings › Profile would save, decided without GPUI: a picture or banner picked
//! or removed but not yet saved, what the card shows for each, and how the save bar
//! says what changed.

use std::path::PathBuf;

use yapp_domain::ProfileImageId;

/// A new picture or banner waiting for Save, or its removal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageChange {
    /// This file, from your computer.
    Set(PathBuf),
    Remove,
}

/// What the card shows for a picture or banner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shown {
    /// The saved one.
    Saved(ProfileImageId),
    /// A file picked but not saved.
    Picked(PathBuf),
    /// None: initials for a picture, your colour's band for a banner.
    Nothing,
}

/// What shows for an image saved as `saved`, with `change` waiting.
pub fn shown(saved: Option<ProfileImageId>, change: Option<&ImageChange>) -> Shown {
    match (change, saved) {
        (Some(ImageChange::Set(path)), _) => Shown::Picked(path.clone()),
        (Some(ImageChange::Remove), _) | (None, None) => Shown::Nothing,
        (None, Some(id)) => Shown::Saved(id),
    }
}

/// What Remove does to an image: removes the saved one if there is one (`saved`),
/// otherwise only drops a picked one, leaving nothing to save.
pub fn removal(saved: bool) -> Option<ImageChange> {
    saved.then_some(ImageChange::Remove)
}

/// A picture or banner change kept in a draft made while `base` was saved: still
/// waiting if `now` is the same, dropped if what's saved moved on (the save went
/// through after Settings closed, or another device changed it).
pub fn still_waiting(
    change: Option<ImageChange>,
    base: Option<ProfileImageId>,
    now: Option<ProfileImageId>,
) -> Option<ImageChange> {
    change.filter(|_| base == now)
}

/// What changed, by part, in the card's order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changed {
    pub picture: bool,
    pub banner: bool,
    pub name: bool,
    pub bio: bool,
}

impl Changed {
    pub fn any(self) -> bool {
        self.picture || self.banner || self.name || self.bio
    }

    /// What the save bar says: "You changed your banner and bio"; nothing when nothing
    /// changed.
    pub fn summary(self) -> Option<String> {
        let parts: Vec<&str> = [
            (self.picture, "picture"),
            (self.banner, "banner"),
            (self.name, "name"),
            (self.bio, "bio"),
        ]
        .into_iter()
        .filter_map(|(changed, part)| changed.then_some(part))
        .collect();
        match parts.split_last()? {
            (only, []) => Some(format!("You changed your {only}")),
            (last, rest) => Some(format!("You changed your {} and {last}", rest.join(", "))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_save_bar_says_what_changed_in_the_cards_order() {
        let none = Changed::default();
        assert!(!none.any());
        assert_eq!(none.summary(), None);
        let bio = Changed { bio: true, ..none };
        assert!(bio.any());
        assert_eq!(bio.summary().as_deref(), Some("You changed your bio"));
        let banner_and_bio = Changed {
            banner: true,
            ..bio
        };
        assert_eq!(
            banner_and_bio.summary().as_deref(),
            Some("You changed your banner and bio")
        );
        let all = Changed {
            picture: true,
            banner: true,
            name: true,
            bio: true,
        };
        assert_eq!(
            all.summary().as_deref(),
            Some("You changed your picture, banner, name and bio")
        );
    }

    #[test]
    fn removing_clears_whats_saved_or_just_drops_the_pick() {
        assert_eq!(removal(true), Some(ImageChange::Remove));
        assert_eq!(removal(false), None, "nothing saved: nothing to remove");
    }

    #[test]
    fn the_card_shows_a_pick_over_whats_saved() {
        let id = ProfileImageId::new();
        let file = PathBuf::from("/tmp/me.png");
        assert_eq!(shown(Some(id), None), Shown::Saved(id));
        assert_eq!(shown(None, None), Shown::Nothing);
        assert_eq!(
            shown(Some(id), Some(&ImageChange::Set(file.clone()))),
            Shown::Picked(file)
        );
        assert_eq!(shown(Some(id), Some(&ImageChange::Remove)), Shown::Nothing);
    }

    #[test]
    fn a_kept_change_is_dropped_once_whats_saved_moved_on() {
        let (old, new) = (ProfileImageId::new(), ProfileImageId::new());
        let pick = Some(ImageChange::Set(PathBuf::from("/tmp/me.png")));
        assert_eq!(
            still_waiting(pick.clone(), Some(old), Some(old)),
            pick,
            "nothing saved since"
        );
        assert_eq!(
            still_waiting(pick, Some(old), Some(new)),
            None,
            "the save went through"
        );
        let remove = Some(ImageChange::Remove);
        assert_eq!(
            still_waiting(remove, Some(old), None),
            None,
            "already removed"
        );
        assert_eq!(still_waiting(None, Some(old), Some(new)), None);
    }
}
