//! A workspace's icon: its letters over a darker shape, on one of the eight colours
//! people and roles have, or an emoji or a picture someone chose. What nobody chose comes
//! from the workspace's id, so everyone sees the same one and a new name doesn't change it.

use std::sync::Arc;

use gpui::{
    AnyElement, Div, FontWeight, Hsla, IntoElement as _, ParentElement as _, RenderImage,
    Styled as _, StyledImage as _, div, img, px, svg, white,
};
use yapp_domain::{IconShape, Known as _, LookPictureId, ProfileColour, WorkspaceId};
use yapp_protocol::look::{IconDto, LookDto};

use crate::avatar::{Paint, initials, spread};
use crate::role_look::COLOURS;
use crate::theme::contrast::{Need, darkened_under};

/// The corner of an icon, as a part of its size.
const ROUND: f32 = 0.24;

/// How big the letters are, as a part of the icon's size: up to two, and more.
const LETTERS: f32 = 0.35;
const MORE_LETTERS: f32 = 0.27;

/// How big an emoji is, as a part of the icon's size.
const EMOJI: f32 = 0.58;

/// How far the letters are lifted, as a part of their size, so capitals look centred.
const LIFT: f32 = 0.05;

/// How much darker than the colour the shape is.
const DEEPER: f32 = 0.10;

/// For a colour only a newer app knows: grey.
const UNKNOWN: Paint = Paint {
    hue: 0.0,
    chroma: 0.0,
    darken: 0.0,
};

/// What's drawn for `shape`, on a square of 36.
fn drawing(shape: IconShape) -> &'static str {
    match shape {
        IconShape::Slope => r#"<path d="M0 36 36 0v36z"/>"#,
        IconShape::Moon => r#"<circle cx="29" cy="30" r="19"/>"#,
        IconShape::Wave => r#"<path d="M0 25q9-9 18 0t18 0v11H0z"/>"#,
        IconShape::Band => r#"<path d="M0 0h10l26 26v10H26L0 10z"/>"#,
        IconShape::Arch => r#"<path d="M0 36V18a18 18 0 0 1 36 0v18z"/>"#,
        IconShape::Half => r#"<path d="M0 18h36v18H0z"/>"#,
        IconShape::Bow => r#"<path d="M18 18 36 0v36zM18 18 0 36V0z"/>"#,
        IconShape::Sweep => r#"<path d="M36 0v36H0A36 36 0 0 1 36 0z"/>"#,
        IconShape::Steps => r#"<path d="M0 36v-9h9v-9h9V9h9V0h9v36z"/>"#,
        IconShape::Dots => r#"<circle cx="5" cy="5" r="13"/><circle cx="33" cy="33" r="13"/>"#,
        IconShape::Peaks => r#"<path d="M0 36 13 13l9 13 5-7 9 17z"/>"#,
        IconShape::Stripe => r#"<path d="M12 0h12v36H12z"/>"#,
        // Never asked for: one this app doesn't know counts as none chosen.
        IconShape::Unknown => "",
    }
}

/// `shape` as an SVG, cut to the icon's rounded corners: GPUI clips to straight ones only.
fn shape_svg(shape: IconShape) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 36 36"><clipPath id="c"><rect width="36" height="36" rx="{}"/></clipPath><g clip-path="url(#c)">{}</g></svg>"#,
        36.0 * ROUND,
        drawing(shape),
    )
}

/// What's on an icon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    /// Over the shape.
    Letters(String),
    Emoji(String),
    /// Over all of it.
    Picture(Arc<RenderImage>),
}

/// How a workspace's icon looks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorkspaceIcon {
    pub mark: Mark,
    pub colour: ProfileColour,
    pub shape: IconShape,
}

impl WorkspaceIcon {
    /// The one workspace `id`, called `name`, has with `look`. Its picture is `picture` once
    /// that's ready; until then, and if it can't be had, letters stand in for it.
    pub(crate) fn of(
        id: WorkspaceId,
        name: &str,
        look: &LookDto,
        picture: Option<Arc<RenderImage>>,
    ) -> WorkspaceIcon {
        let mark = match (&look.icon, picture) {
            (IconDto::Letters { letters }, _) => Mark::Letters(letters.clone()),
            (IconDto::Emoji { emoji }, _) => Mark::Emoji(emoji.clone()),
            (IconDto::Picture { .. }, Some(picture)) => Mark::Picture(picture),
            (IconDto::Picture { .. } | IconDto::Name | IconDto::Unknown, _) => {
                Mark::Letters(initials(name))
            }
        };
        let (colour, shape) = made_up(id);
        WorkspaceIcon {
            mark,
            colour: (look.colour.filter(|c| c.is_known())).unwrap_or(colour),
            shape: (look.shape.filter(|s| s.is_known())).unwrap_or(shape),
        }
    }

    /// Its colour, dark enough for white letters, and its shape's.
    fn fills(&self) -> (Hsla, Hsla) {
        let paint = Paint::chosen(Some(self.colour)).unwrap_or(UNKNOWN);
        let fill = darkened_under(white(), paint.fill(), Need::Words);
        let deep = Hsla {
            l: (fill.l - DEEPER).max(0.0),
            ..fill
        };
        (fill, deep)
    }

    /// The icon at `size`.
    pub(crate) fn render(&self, size: f32) -> Div {
        let (fill, deep) = self.fills();
        let tile = div()
            .relative()
            .flex_none()
            .size(px(size))
            .rounded(px(corner(size)))
            .flex()
            .items_center()
            .justify_center();
        match &self.mark {
            // The colour is behind it, for a logo on nothing.
            Mark::Picture(picture) => tile.bg(fill).child(
                img(picture.clone())
                    .size_full()
                    .object_fit(gpui::ObjectFit::Cover)
                    .rounded(px(corner(size))),
            ),
            Mark::Emoji(emoji) => tile.bg(fill).child(words(emoji, size * EMOJI)),
            Mark::Letters(letters) => {
                let part = match letters.chars().count() {
                    0..=2 => LETTERS,
                    _ => MORE_LETTERS,
                };
                tile.bg(fill)
                    .child(
                        svg()
                            .data(shape_svg(self.shape).as_bytes())
                            .absolute()
                            .inset_0()
                            .size_full()
                            .text_color(deep),
                    )
                    .child(words(letters, size * part))
            }
        }
    }
}

/// `text` in white, `size` big, in the middle of an icon.
fn words(text: &str, size: f32) -> AnyElement {
    div()
        .relative()
        .text_size(px(size))
        .line_height(px(size))
        .mt(px(-size * LIFT))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(white())
        .child(text.to_owned())
        .into_any_element()
}

/// The colour and the shape workspace `id` has while nobody chose any.
pub(crate) fn made_up(id: WorkspaceId) -> (ProfileColour, IconShape) {
    let kind = spread(id.as_uuid()) as usize % (COLOURS.len() * IconShape::ALL.len());
    (
        COLOURS[kind % COLOURS.len()],
        IconShape::ALL[kind / COLOURS.len()],
    )
}

/// The picture on `look`'s icon, if it has one.
pub(crate) fn picture_of(look: &LookDto) -> Option<LookPictureId> {
    match look.icon {
        IconDto::Picture { picture } => Some(picture),
        _ => None,
    }
}

/// The corner radius of an icon `size` across.
pub(crate) fn corner(size: f32) -> f32 {
    size * ROUND
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::theme::contrast::ratio;

    fn id(text: &str) -> WorkspaceId {
        serde_json::from_value(text.into()).expect("an id")
    }

    /// The icon of `id`, called `name`, that nobody chose.
    fn nobodys(id: WorkspaceId, name: &str) -> WorkspaceIcon {
        WorkspaceIcon::of(id, name, &LookDto::default(), None)
    }

    fn letters(text: &str) -> Mark {
        Mark::Letters(text.to_owned())
    }

    /// A picture of one pixel.
    pub(crate) fn pixel() -> Arc<RenderImage> {
        let frame = image::Frame::new(image::RgbaImage::new(1, 1));
        Arc::new(RenderImage::new(vec![frame]))
    }

    #[test]
    fn a_made_up_icon_never_changes_for_the_same_workspace() {
        let id = id("01941f29-7c00-7000-8000-000000000001");
        let icon = nobodys(id, "Night Owls");
        assert_eq!(icon.mark, letters("NO"));
        assert_eq!(icon, nobodys(id, "Night Owls"));
        let renamed = nobodys(id, "board games");
        assert_eq!(
            (renamed.colour, renamed.shape),
            (icon.colour, icon.shape),
            "a new name keeps the colour and the shape"
        );
        assert_eq!(renamed.mark, letters("BG"));
    }

    #[test]
    fn what_someone_chose_is_shown_and_the_rest_is_made_up() {
        let id = WorkspaceId::new();
        let mine = nobodys(id, "Night Owls");
        let look = |icon| LookDto {
            icon,
            colour: Some(ProfileColour::Rose),
            shape: Some(IconShape::Unknown),
            ..LookDto::default()
        };
        let with = |icon, picture| WorkspaceIcon::of(id, "Night Owls", &look(icon), picture);
        let chosen = with(
            IconDto::Letters {
                letters: "GGG".into(),
            },
            None,
        );
        assert_eq!(chosen.mark, letters("GGG"));
        assert_eq!(chosen.colour, ProfileColour::Rose);
        assert_eq!(chosen.shape, mine.shape, "one only a newer app knows");
        let emoji = with(
            IconDto::Emoji {
                emoji: "🦉".into()
            },
            None,
        );
        assert_eq!(emoji.mark, Mark::Emoji("🦉".into()));

        let picture = LookPictureId::new();
        let owl = with(IconDto::Picture { picture }, None);
        assert_eq!(owl.mark, letters("NO"), "until it's here");
        let here = pixel();
        let owl = with(IconDto::Picture { picture }, Some(here.clone()));
        assert_eq!(owl.mark, Mark::Picture(here));
        assert_eq!(with(IconDto::Unknown, None).mark, letters("NO"));
    }

    #[test]
    fn workspaces_made_after_each_other_get_every_kind() {
        let kinds: HashSet<String> = (0..2000)
            .map(|_| format!("{:?}", made_up(WorkspaceId::new())))
            .collect();
        assert_eq!(kinds.len(), COLOURS.len() * IconShape::ALL.len());
    }

    #[test]
    fn white_letters_read_on_every_colour_and_on_its_shape() {
        for colour in COLOURS {
            let icon = WorkspaceIcon {
                mark: letters("A"),
                colour,
                shape: IconShape::Slope,
            };
            let (fill, deep) = icon.fills();
            for part in [fill, deep] {
                let got = ratio(part.into(), white().into());
                assert!(got >= 4.5, "{colour:?}: {got:.2}");
            }
            let hue = Paint::chosen(Some(colour)).expect("one of the eight").hue;
            assert!((fill.h - hue).abs() < 0.01, "{colour:?} stays its hue");
            assert!(deep.l < fill.l, "{colour:?}: the shape shows");
        }
    }

    #[test]
    fn a_name_without_words_still_gets_an_icon() {
        for (name, shown) in [("", "?"), ("🦊 fox", "🦊F"), ("élan", "É")] {
            assert_eq!(nobodys(WorkspaceId::new(), name).mark, letters(shown));
        }
    }

    #[gpui::test]
    fn every_shape_can_be_drawn(cx: &mut gpui::TestAppContext) {
        let renderer = cx.update(|cx| cx.svg_renderer());
        for shape in IconShape::ALL {
            let drawn = renderer.render_single_frame(shape_svg(shape).as_bytes(), 1.0);
            assert!(drawn.is_ok(), "{shape:?}: {:?}", drawn.err());
        }
    }
}
