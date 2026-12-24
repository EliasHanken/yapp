//! A look as it's being changed: plain data, until Save makes a [`LookDto`] of it.

use std::sync::Arc;

use gpui::RenderImage;
use yapp_domain::{
    IconShape, Known as _, LookPictureId, ProfileColour, UserId, WorkspaceId, made_up_look,
};
use yapp_protocol::look::{BannerDto, IconDto, LookDto, LookPageDto};

use crate::avatar::Cut;
use crate::blocking::shown_name;
use crate::role_look::listed;
use crate::workspace_icon::{Mark, WorkspaceIcon, picture_of};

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

/// Something changed here that was changed in the saved look too, and by whom.
#[derive(Clone, Debug)]
struct Too {
    what: &'static str,
    who: String,
    /// It was you, in another window or on another device.
    you: bool,
}

const ICON: &str = "the icon";
const COLOUR: &str = "the colour";

#[derive(Clone, Debug, Default)]
pub(super) struct Draft {
    pub shows: Shows,
    /// Those typed; `None` for the name's own, which follow the name.
    pub letters: Option<String>,
    pub emoji: Option<String>,
    pub picture: Option<Picture>,
    pub colour: Option<ProfileColour>,
    pub shape: Option<IconShape>,
    /// The look it's a change of, as the server last said, and which one that was.
    from: LookDto,
    version: u32,
    too: Vec<Too>,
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

    /// The look the server says it has, with nothing changed.
    pub(super) fn at(page: &LookPageDto) -> Draft {
        Draft {
            version: page.version,
            ..Draft::of(&page.look)
        }
    }

    /// It was saved as it was in `sent`, and `page` came of that. The letters typed since
    /// stay.
    pub(super) fn saved(&mut self, sent: &Draft, page: &LookPageDto) {
        let typed = (self.letters != sent.letters).then(|| self.letters.take());
        *self = Draft::at(page);
        if let Some(letters) = typed {
            self.letters = letters;
        }
    }

    /// The picture that has to be sent before this can be saved.
    pub(super) fn to_send(&self) -> Option<&Cut> {
        match (self.shows, &self.picture) {
            (Shows::Picture, Some(Picture::New(cut))) => Some(cut),
            _ => None,
        }
    }

    /// The look this is, with the new picture as `sent`. As long as no emoji or no picture is
    /// picked, the icon stays the saved one.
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
            icon: icon.unwrap_or_else(|| match self.shows {
                Shows::Letters => IconDto::Name,
                Shows::Emoji | Shows::Picture => self.from.icon.clone(),
            }),
            ..self.from.clone()
        }
    }

    /// The look it's a change of is the one of `page` now. What isn't changed here follows
    /// it; what is stays, and [`changed_too`](Self::changed_too) says so.
    pub(super) fn follow(&mut self, page: &LookPageDto, you: UserId) {
        let now = Draft::at(page);
        let (was, is) = (&self.from, &now.from);
        let shape_too = self.shape != was.shape && is.shape != was.shape && self.shape != is.shape;
        let colour_too = self.colour != was.colour && is.colour != was.colour;
        let (sends, icon) = (self.to_send().is_some(), self.look(None).icon);
        let kept_icon = sends || icon != was.icon;
        let icon_too = kept_icon && is.icon != was.icon && (sends || icon != is.icon);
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
        // Of several changes only who made the last is known.
        let last = (page.changed_by.as_ref()).filter(|_| page.version <= self.version + 1);
        for (what, changed_too) in [(ICON, icon_too || shape_too), (COLOUR, colour_too)] {
            if !changed_too {
                continue;
            }
            self.too.retain(|too| too.what != what);
            self.too.push(Too {
                what,
                who: last.map_or("Someone", shown_name).to_owned(),
                you: last.is_some_and(|who| who.id == you),
            });
        }
        (self.from, self.version) = (now.from, now.version);
        let changes = self.changes();
        self.too.retain(|too| changes.contains(&too.what));
    }

    /// What was changed in the saved look too, a sentence for each who did: saving puts this
    /// in its place.
    pub(super) fn changed_too(&self) -> Vec<String> {
        let changes = self.changes();
        let mut said: Vec<(&Too, Vec<&'static str>)> = Vec::new();
        for too in self.too.iter().filter(|too| changes.contains(&too.what)) {
            match said.iter_mut().find(|(by, _)| by.who == too.who) {
                Some((_, parts)) => parts.push(too.what),
                None => said.push((too, vec![too.what])),
            }
        }
        let sentence = |(by, parts): (&Too, Vec<&'static str>)| match by.you {
            true => format!("You changed {} somewhere else too.", listed(&parts)),
            false => format!("{} changed {} too.", by.who, listed(&parts)),
        };
        said.into_iter().map(sentence).collect()
    }

    /// What's changed, in words.
    pub(super) fn changes(&self) -> Vec<&'static str> {
        let (look, from) = (self.look(None), &self.from);
        let icon = self.to_send().is_some() || (&look.icon, look.shape) != (&from.icon, from.shape);
        [(icon, ICON), (look.colour != from.colour, COLOUR)]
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
            self.colour.unwrap_or(made_up_look(id).0),
            self.shape.unwrap_or(made_up_look(id).1),
        );
        let other =
            std::iter::repeat_with(|| made_up_look(WorkspaceId::new())).find(|new| *new != now);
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
            version: self.version,
            too: std::mem::take(&mut self.too),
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
    use super::super::tests::page_of;
    use super::*;
    use crate::workspace_icon::tests::pixel;

    fn follow(draft: &mut Draft, look: &LookDto) {
        draft.follow(&page_of(look.clone()), UserId::new());
    }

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
    fn looking_at_a_kind_with_none_picked_changes_nothing() {
        let owl = LookDto {
            icon: IconDto::Emoji {
                emoji: "🦉".into()
            },
            ..LookDto::default()
        };
        let mut draft = Draft::of(&owl);
        draft.shows = Shows::Picture;
        assert!(draft.changes().is_empty());
        assert_eq!(draft.look(None), owl);
        draft.shows = Shows::Letters;
        assert_eq!(
            draft.changes(),
            ["the icon"],
            "the name's letters are a pick"
        );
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
        let mut draft = Draft::at(&page_of(teal.clone()));
        draft.colour = Some(ProfileColour::Rose);
        follow(&mut draft, &theirs);
        let mine = LookDto {
            colour: Some(ProfileColour::Rose),
            ..theirs.clone()
        };
        assert_eq!(draft.look(None), mine);
        assert_eq!(draft.changes(), ["the colour"]);
        assert_eq!(
            draft.changed_too(),
            ["Mira changed the colour too."],
            "the letters are only theirs"
        );
        follow(&mut draft, &mine);
        assert!(draft.changes().is_empty(), "they chose the same");
        assert!(draft.changed_too().is_empty());

        let mut picked = Draft::at(&page_of(teal));
        picked.picked(a_cut());
        follow(&mut picked, &theirs);
        assert_eq!(
            picked.changed_too(),
            ["Mira changed the icon and the colour too."]
        );
        assert_eq!(picked.changes(), ["the icon", "the colour"]);
        assert_eq!(picked.look(None).banner, BannerDto::Drawn);
    }

    #[test]
    fn who_changed_it_too_is_only_said_when_it_is_known() {
        let look = |colour| LookDto {
            colour: Some(colour),
            ..LookDto::default()
        };
        let mut start = Draft::at(&page_of(LookDto::default()));
        start.colour = Some(ProfileColour::Rose);
        let mut theirs = page_of(look(ProfileColour::Teal));
        let mira = theirs.changed_by.as_ref().expect("Mira").id;
        let mut mine = start.clone();
        mine.follow(&theirs, mira);
        assert_eq!(
            mine.changed_too(),
            ["You changed the colour somewhere else too."]
        );
        // Two looks further on: the last one may have changed something else.
        theirs.version += 2;
        start.follow(&theirs, UserId::new());
        assert_eq!(start.changed_too(), ["Someone changed the colour too."]);
        start.colour = Some(ProfileColour::Teal);
        assert!(start.changed_too().is_empty(), "theirs after all");
    }

    #[test]
    fn letters_typed_while_it_was_saved_stay() {
        let sent = Draft::of(&with_letters("GG"));
        let page = page_of(with_letters("GG"));
        let mut typed = sent.clone();
        typed.type_letters("GO");
        typed.saved(&sent, &page);
        assert_eq!(typed.look(None), with_letters("GO"));
        assert_eq!(typed.changes(), [ICON]);
        let mut untouched = sent.clone();
        untouched.saved(&sent, &page);
        assert!(untouched.changes().is_empty());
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
