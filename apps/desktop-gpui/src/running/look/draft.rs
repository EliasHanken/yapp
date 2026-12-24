//! A look as it's being changed: plain data, until Save makes a [`LookDto`] of it.

use std::sync::Arc;

use gpui::RenderImage;
use yapp_domain::{IconShape, Known as _, LookPictureId, ProfileColour, WorkspaceId};
use yapp_protocol::look::{BannerDto, IconDto, LookDto};

use crate::avatar::Cut;
use crate::workspace_icon::{Mark, WorkspaceIcon, made_up, picture_of};

/// What the icon shows. What was chosen for the others is kept while another is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Shows {
    #[default]
    Letters,
    Emoji,
    Picture,
}

impl Shows {
    pub(super) const ALL: [Shows; 3] = [Shows::Letters, Shows::Emoji, Shows::Picture];

    pub(super) fn label(self) -> &'static str {
        match self {
            Shows::Letters => "Letters",
            Shows::Emoji => "Emoji",
            Shows::Picture => "Picture",
        }
    }
}

/// A picture for the icon.
#[derive(Clone, Debug)]
pub(super) enum Picture {
    /// The server has it.
    Kept(LookPictureId),
    /// Picked here, and sent with Save.
    New(Cut),
}

#[derive(Clone, Debug, Default)]
pub(super) struct Draft {
    pub shows: Shows,
    /// Those typed; `None` for the name's own, which follow the name.
    pub letters: Option<String>,
    pub emoji: Option<String>,
    pub picture: Option<Picture>,
    pub colour: Option<ProfileColour>,
    pub shape: Option<IconShape>,
    /// The look it's a change of, as the server last said.
    from: LookDto,
}

impl Draft {
    pub(super) fn of(look: &LookDto) -> Draft {
        let look = known(look);
        let mut draft = Draft {
            colour: look.colour,
            shape: look.shape,
            from: look.clone(),
            ..Draft::default()
        };
        match &look.icon {
            IconDto::Name | IconDto::Unknown => {}
            IconDto::Letters { letters } => draft.letters = Some(letters.clone()),
            IconDto::Emoji { emoji } => {
                draft.shows = Shows::Emoji;
                draft.emoji = Some(emoji.clone());
            }
            IconDto::Picture { picture } => {
                draft.shows = Shows::Picture;
                draft.picture = Some(Picture::Kept(*picture));
            }
        }
        draft
    }

    /// The picture that has to be sent before this can be saved.
    pub(super) fn to_send(&self) -> Option<&Cut> {
        match (self.shows, &self.picture) {
            (Shows::Picture, Some(Picture::New(cut))) => Some(cut),
            _ => None,
        }
    }

    /// The look this is, with the new picture as `sent`. An emoji or a picture that isn't
    /// picked yet leaves the name's letters.
    pub(super) fn look(&self, sent: Option<LookPictureId>) -> LookDto {
        let icon = match self.shows {
            Shows::Letters => (self.letters.clone()).map(|letters| IconDto::Letters { letters }),
            Shows::Emoji => self.emoji.clone().map(|emoji| IconDto::Emoji { emoji }),
            Shows::Picture => match &self.picture {
                Some(Picture::Kept(picture)) => Some(IconDto::Picture { picture: *picture }),
                Some(Picture::New(_)) => sent.map(|picture| IconDto::Picture { picture }),
                None => None,
            },
        };
        LookDto {
            colour: self.colour,
            shape: self.shape,
            icon: icon.unwrap_or_default(),
            ..self.from.clone()
        }
    }

    /// The look it's a change of is `look` now. What isn't changed here follows it.
    pub(super) fn follow(&mut self, look: &LookDto) {
        let now = Draft::of(look);
        let kept_icon = self.to_send().is_some() || self.look(None).icon != self.from.icon;
        if !kept_icon && now.from.icon != self.from.icon {
            self.shows = now.shows;
            self.letters = now.letters;
            self.emoji = now.emoji;
            self.picture = now.picture;
        }
        if self.shape == self.from.shape {
            self.shape = now.shape;
        }
        if self.colour == self.from.colour {
            self.colour = now.colour;
        }
        self.from = now.from;
    }

    /// What's changed, in words.
    pub(super) fn changes(&self) -> Vec<&'static str> {
        let (look, from) = (self.look(None), &self.from);
        let icon = self.to_send().is_some() || (&look.icon, look.shape) != (&from.icon, from.shape);
        [
            (icon, "the icon"),
            (look.colour != from.colour, "the colour"),
        ]
        .into_iter()
        .filter_map(|(changed, what)| changed.then_some(what))
        .collect()
    }

    /// The icon it gives workspace `id`, called `name`; `kept` is the picture on the server,
    /// once that's here.
    pub(super) fn icon(
        &self,
        id: WorkspaceId,
        name: &str,
        kept: Option<Arc<RenderImage>>,
    ) -> WorkspaceIcon {
        let icon = WorkspaceIcon::of(id, name, &self.look(None), kept);
        match self.to_send() {
            Some(cut) => WorkspaceIcon {
                mark: Mark::Picture(cut.picture.clone()),
                ..icon
            },
            None => icon,
        }
    }

    /// The picture on the server it shows.
    pub(super) fn kept_picture(&self) -> Option<LookPictureId> {
        picture_of(&self.look(None))
    }

    /// Letters typed for the icon. Without any, they're the name's and follow it.
    pub(super) fn type_letters(&mut self, typed: &str) {
        let typed = typed.trim();
        self.letters = (!typed.is_empty()).then(|| typed.to_owned());
    }

    /// Another colour and shape, whatever they are now.
    pub(super) fn shuffle(&mut self, id: WorkspaceId) {
        let now = (
            self.colour.unwrap_or(made_up(id).0),
            self.shape.unwrap_or(made_up(id).1),
        );
        let other = std::iter::repeat_with(|| made_up(WorkspaceId::new())).find(|new| *new != now);
        if let Some((colour, shape)) = other {
            (self.colour, self.shape) = (Some(colour), Some(shape));
        }
    }

    /// A picture was picked: it's shown, and its colour comes along.
    pub(super) fn picked(&mut self, cut: Cut) {
        self.shows = Shows::Picture;
        self.colour = Some(cut.colour);
        self.picture = Some(Picture::New(cut));
    }

    /// Back to what nobody chose.
    pub(super) fn make_up(&mut self) {
        *self = Draft {
            from: std::mem::take(&mut self.from),
            ..Draft::default()
        };
    }
}

/// `look` without what only a newer app knows: that's shown as if nobody chose it, and can't
/// be sent back.
fn known(look: &LookDto) -> LookDto {
    LookDto {
        colour: look.colour.filter(|colour| colour.is_known()),
        shape: look.shape.filter(|shape| shape.is_known()),
        icon: match &look.icon {
            IconDto::Unknown => IconDto::Name,
            icon => icon.clone(),
        },
        banner: match look.banner {
            BannerDto::Unknown => BannerDto::None,
            banner => banner,
        },
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::workspace_icon::tests::pixel;

    /// A picture picked here.
    pub(crate) fn a_cut() -> Cut {
        Cut {
            file: vec![1, 2, 3],
            picture: pixel(),
            colour: ProfileColour::Coral,
        }
    }

    pub(crate) fn with_letters(letters: &str) -> LookDto {
        LookDto {
            icon: IconDto::Letters {
                letters: letters.into(),
            },
            ..LookDto::default()
        }
    }

    #[test]
    fn a_look_comes_back_as_it_was() {
        let emoji = IconDto::Emoji {
            emoji: "🦉".into()
        };
        let picture = LookPictureId::new();
        let banner = BannerDto::Drawn;
        for icon in [
            IconDto::Name,
            with_letters("GG").icon,
            emoji,
            IconDto::Picture { picture },
        ] {
            let look = LookDto {
                colour: Some(ProfileColour::Teal),
                shape: Some(IconShape::Moon),
                icon,
                banner,
            };
            let draft = Draft::of(&look);
            assert_eq!(draft.look(None), look);
            assert!(draft.changes().is_empty(), "{look:?}");
        }
    }

    #[test]
    fn what_only_a_newer_app_knows_is_no_change_and_isnt_sent_back() {
        let newer = LookDto {
            colour: Some(ProfileColour::Unknown),
            shape: Some(IconShape::Unknown),
            icon: IconDto::Unknown,
            banner: BannerDto::Unknown,
        };
        let draft = Draft::of(&newer);
        assert!(draft.changes().is_empty());
        assert!(draft.look(None).is_known());
    }

    #[test]
    fn without_letters_of_its_own_the_icon_has_the_names() {
        let mut draft = Draft::of(&with_letters("GG"));
        draft.type_letters("  ");
        assert_eq!(draft.look(None).icon, IconDto::Name);
        draft.type_letters(" 7 ");
        assert_eq!(draft.look(None), with_letters("7"));
    }

    #[test]
    fn a_picture_counts_as_a_change_before_it_is_sent() {
        let saved = LookDto::default();
        let mut draft = Draft::of(&saved);
        draft.shows = Shows::Picture;
        assert!(draft.changes().is_empty(), "none is picked yet");
        draft.picked(a_cut());
        assert_eq!(draft.changes(), ["the icon", "the colour"]);
        assert_eq!(draft.look(None).colour, Some(ProfileColour::Coral));
        let sent = LookPictureId::new();
        assert_eq!(
            draft.look(Some(sent)).icon,
            IconDto::Picture { picture: sent }
        );

        // Looking at the letters again doesn't lose it.
        draft.shows = Shows::Letters;
        assert!(draft.to_send().is_none());
        draft.shows = Shows::Picture;
        assert!(draft.to_send().is_some());
    }

    #[test]
    fn what_isnt_changed_follows_and_what_is_stays() {
        let teal = LookDto {
            colour: Some(ProfileColour::Teal),
            ..with_letters("GG")
        };
        let theirs = LookDto {
            shape: Some(IconShape::Moon),
            banner: BannerDto::Drawn,
            ..with_letters("OK")
        };
        let mut draft = Draft::of(&teal);
        draft.colour = Some(ProfileColour::Rose);
        draft.follow(&theirs);
        let mine = LookDto {
            colour: Some(ProfileColour::Rose),
            ..theirs.clone()
        };
        assert_eq!(draft.look(None), mine);
        assert_eq!(draft.changes(), ["the colour"]);
        draft.follow(&mine);
        assert!(draft.changes().is_empty(), "they chose the same");

        let mut picked = Draft::of(&teal);
        picked.picked(a_cut());
        picked.follow(&theirs);
        assert_eq!(picked.changes(), ["the icon", "the colour"]);
        assert_eq!(picked.look(None).banner, BannerDto::Drawn);
    }

    #[test]
    fn shuffling_always_gives_another_and_making_up_forgets_all_but_the_banner() {
        let id = WorkspaceId::new();
        let saved = LookDto {
            banner: BannerDto::Drawn,
            ..LookDto::default()
        };
        let mut draft = Draft::of(&saved);
        for _ in 0..50 {
            let before = (draft.colour, draft.shape);
            draft.shuffle(id);
            assert_ne!((draft.colour, draft.shape), before);
        }
        draft.make_up();
        assert_eq!(draft.look(None), saved);
    }
}
