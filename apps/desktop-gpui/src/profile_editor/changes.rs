//! What Settings › Profile would save, decided without GPUI: a picture or banner picked
//! or removed but not yet saved, what the card shows for each, a status sentence typed
//! or a colour picked, and how the save bar says what changed.

use std::path::PathBuf;

use time::OffsetDateTime;
use yapp_domain::ProfileImageId;
use yapp_protocol::profile::StatusTextDto;

use crate::status_sentence::StatusEnd;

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

/// What Save does to your status sentence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatusChange {
    Clear,
    /// Show `text`, ending as `end` says (`None`: when the saved one ends, if it does).
    Set {
        text: String,
        end: Option<StatusEnd>,
    },
}

/// The change from the `saved` sentence to the one `typed`, with an `end` chosen or not:
/// nothing when it reads the same and no end was chosen; clearing it when the field was
/// emptied.
pub fn status_change(
    saved: Option<&StatusTextDto>,
    typed: &str,
    end: Option<StatusEnd>,
) -> Option<StatusChange> {
    let typed = typed.trim();
    let saved_text = saved.map_or("", |s| s.text.as_str());
    match (typed.is_empty(), saved.is_some()) {
        (true, true) => Some(StatusChange::Clear),
        (true, false) => None,
        _ if typed == saved_text && end.is_none() => None,
        _ => Some(StatusChange::Set {
            text: typed.to_owned(),
            end,
        }),
    }
}

/// When a sentence saved at `now` ends: the `end` chosen, or else the `saved` one's end
/// while it's still ahead.
pub fn clear_at(
    end: Option<StatusEnd>,
    saved: Option<&StatusTextDto>,
    now: OffsetDateTime,
) -> Option<OffsetDateTime> {
    match end {
        Some(end) => end.at(now),
        None => saved.and_then(|s| s.clear_at).filter(|at| *at > now),
    }
}

/// A choice `picked` that differs from the `saved` one, if it does.
pub fn changed_to<T: PartialEq + Copy>(saved: T, picked: Option<T>) -> Option<T> {
    picked.filter(|p| *p != saved)
}

/// What changed, by part, in the card's order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changed {
    pub picture: bool,
    pub banner: bool,
    pub name: bool,
    pub bio: bool,
    pub status: bool,
    pub colour: bool,
    pub local_time: bool,
}

impl Changed {
    pub fn any(self) -> bool {
        self.summary().is_some()
    }

    /// What the save bar says: "You changed your banner and bio"; nothing when nothing
    /// changed.
    pub fn summary(self) -> Option<String> {
        let parts: Vec<&str> = [
            (self.picture, "picture"),
            (self.banner, "banner"),
            (self.name, "name"),
            (self.bio, "bio"),
            (self.status, "status"),
            (self.colour, "colour"),
            (self.local_time, "local time"),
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
            ..none
        };
        assert_eq!(
            all.summary().as_deref(),
            Some("You changed your picture, banner, name and bio")
        );
        let extras = Changed {
            banner: true,
            status: true,
            colour: true,
            local_time: true,
            ..none
        };
        assert!(extras.any());
        assert_eq!(
            extras.summary().as_deref(),
            Some("You changed your banner, status, colour and local time")
        );
        assert!(
            Changed {
                colour: true,
                ..none
            }
            .any(),
            "a colour alone"
        );
    }

    fn sentence(text: &str, clear_at: Option<OffsetDateTime>) -> StatusTextDto {
        StatusTextDto {
            text: text.into(),
            clear_at,
        }
    }

    #[test]
    fn a_status_changes_only_when_its_words_or_end_do() {
        let saved = sentence("Focusing", None);
        assert_eq!(status_change(Some(&saved), " Focusing ", None), None);
        assert_eq!(
            status_change(Some(&saved), "Focusing", Some(StatusEnd::InAnHour)),
            Some(StatusChange::Set {
                text: "Focusing".into(),
                end: Some(StatusEnd::InAnHour)
            }),
            "a new end alone"
        );
        assert_eq!(
            status_change(Some(&saved), "On a train", None),
            Some(StatusChange::Set {
                text: "On a train".into(),
                end: None
            })
        );
        assert_eq!(
            status_change(Some(&saved), "  ", None),
            Some(StatusChange::Clear),
            "emptied: cleared"
        );
        assert_eq!(status_change(None, "", Some(StatusEnd::InAnHour)), None);
        assert_eq!(
            status_change(None, "Back Monday", None),
            Some(StatusChange::Set {
                text: "Back Monday".into(),
                end: None
            })
        );
    }

    #[test]
    fn a_sentence_keeps_its_saved_end_unless_another_is_chosen() {
        use time::macros::datetime;
        let now = datetime!(2026-12-19 13:00 UTC);
        let at_five = datetime!(2026-12-19 17:00 UTC);
        let saved = sentence("Focusing", Some(at_five));
        assert_eq!(clear_at(None, Some(&saved), now), Some(at_five));
        assert_eq!(
            clear_at(Some(StatusEnd::InAnHour), Some(&saved), now),
            Some(datetime!(2026-12-19 14:00 UTC))
        );
        assert_eq!(clear_at(Some(StatusEnd::Never), Some(&saved), now), None);
        assert_eq!(
            clear_at(None, Some(&saved), at_five),
            None,
            "an end that has passed isn't kept"
        );
        assert_eq!(clear_at(None, None, now), None);
    }

    #[test]
    fn a_pick_is_a_change_only_when_it_differs() {
        use yapp_domain::ProfileColour;
        assert_eq!(
            changed_to(None, Some(Some(ProfileColour::Teal))),
            Some(Some(ProfileColour::Teal))
        );
        assert_eq!(
            changed_to(Some(ProfileColour::Teal), Some(Some(ProfileColour::Teal))),
            None
        );
        assert_eq!(
            changed_to(Some(ProfileColour::Teal), Some(None)),
            Some(None),
            "back to none"
        );
        assert_eq!(changed_to(false, None), None);
        assert_eq!(changed_to(false, Some(true)), Some(true));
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
