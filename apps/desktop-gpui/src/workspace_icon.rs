//! A workspace's icon: its letters over a darker shape, on one of the eight colours
//! people and roles have. Nobody has to choose it: colour and shape come from the
//! workspace's id, so everyone sees the same one and a new name doesn't change them.

use gpui::{Div, FontWeight, Hsla, ParentElement as _, Styled as _, div, px, svg, white};
use yapp_domain::{ProfileColour, WorkspaceId};

use crate::avatar::{Paint, initials, spread};
use crate::role_look::COLOURS;
use crate::theme::contrast::{Need, darkened_under};

/// The corner of an icon, as a part of its size.
const ROUND: f32 = 0.24;

/// How big the letters are, as a part of the icon's size.
const LETTERS: f32 = 0.35;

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

/// The darker shape on an icon. The order is part of how an icon is made: a new one goes
/// last, and changes every made-up icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shape {
    Slope,
    Moon,
    Wave,
    Band,
    Arch,
    Half,
    Bow,
    Sweep,
    Steps,
    Dots,
    Peaks,
    Stripe,
}

impl Shape {
    pub(crate) const ALL: [Shape; 12] = [
        Shape::Slope,
        Shape::Moon,
        Shape::Wave,
        Shape::Band,
        Shape::Arch,
        Shape::Half,
        Shape::Bow,
        Shape::Sweep,
        Shape::Steps,
        Shape::Dots,
        Shape::Peaks,
        Shape::Stripe,
    ];

    /// What's drawn, on a square of 36.
    fn drawing(self) -> &'static str {
        match self {
            Shape::Slope => r#"<path d="M0 36 36 0v36z"/>"#,
            Shape::Moon => r#"<circle cx="29" cy="30" r="19"/>"#,
            Shape::Wave => r#"<path d="M0 25q9-9 18 0t18 0v11H0z"/>"#,
            Shape::Band => r#"<path d="M0 0h10l26 26v10H26L0 10z"/>"#,
            Shape::Arch => r#"<path d="M0 36V18a18 18 0 0 1 36 0v18z"/>"#,
            Shape::Half => r#"<path d="M0 18h36v18H0z"/>"#,
            Shape::Bow => r#"<path d="M18 18 36 0v36zM18 18 0 36V0z"/>"#,
            Shape::Sweep => r#"<path d="M36 0v36H0A36 36 0 0 1 36 0z"/>"#,
            Shape::Steps => r#"<path d="M0 36v-9h9v-9h9V9h9V0h9v36z"/>"#,
            Shape::Dots => r#"<circle cx="5" cy="5" r="13"/><circle cx="33" cy="33" r="13"/>"#,
            Shape::Peaks => r#"<path d="M0 36 13 13l9 13 5-7 9 17z"/>"#,
            Shape::Stripe => r#"<path d="M12 0h12v36H12z"/>"#,
        }
    }

    /// It as an SVG, cut to the icon's rounded corners: GPUI clips to straight ones only.
    fn svg(self) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 36 36"><clipPath id="c"><rect width="36" height="36" rx="{}"/></clipPath><g clip-path="url(#c)">{}</g></svg>"#,
            36.0 * ROUND,
            self.drawing(),
        )
    }
}

/// How a workspace's icon looks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorkspaceIcon {
    pub letters: String,
    pub colour: ProfileColour,
    pub shape: Shape,
}

impl WorkspaceIcon {
    /// The one workspace `id`, called `name`, has when nobody chose another.
    pub(crate) fn made_up(id: WorkspaceId, name: &str) -> WorkspaceIcon {
        let kind = spread(id.as_uuid()) as usize % (COLOURS.len() * Shape::ALL.len());
        WorkspaceIcon {
            letters: initials(name),
            colour: COLOURS[kind % COLOURS.len()],
            shape: Shape::ALL[kind / COLOURS.len()],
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
        let text = size * LETTERS;
        div()
            .relative()
            .flex_none()
            .size(px(size))
            .rounded(px(corner(size)))
            .bg(fill)
            .flex()
            .items_center()
            .justify_center()
            .child(
                svg()
                    .data(self.shape.svg().as_bytes())
                    .absolute()
                    .inset_0()
                    .size_full()
                    .text_color(deep),
            )
            .child(
                div()
                    .relative()
                    .text_size(px(text))
                    .line_height(px(text))
                    .mt(px(-text * LIFT))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(white())
                    .child(self.letters.clone()),
            )
    }
}

/// The corner radius of an icon `size` across.
pub(crate) fn corner(size: f32) -> f32 {
    size * ROUND
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::theme::contrast::ratio;

    fn id(text: &str) -> WorkspaceId {
        serde_json::from_value(text.into()).expect("an id")
    }

    #[test]
    fn a_made_up_icon_never_changes_for_the_same_workspace() {
        let id = id("01941f29-7c00-7000-8000-000000000001");
        let icon = WorkspaceIcon::made_up(id, "Night Owls");
        assert_eq!(icon.letters, "NO");
        assert_eq!(icon, WorkspaceIcon::made_up(id, "Night Owls"));
        let renamed = WorkspaceIcon::made_up(id, "board games");
        assert_eq!(
            (renamed.colour, renamed.shape),
            (icon.colour, icon.shape),
            "a new name keeps the colour and the shape"
        );
        assert_eq!(renamed.letters, "BG");
    }

    #[test]
    fn workspaces_made_after_each_other_get_every_kind() {
        let kinds: HashSet<String> = (0..2000)
            .map(|_| WorkspaceIcon::made_up(WorkspaceId::new(), "x"))
            .map(|icon| format!("{:?} {:?}", icon.colour, icon.shape))
            .collect();
        assert_eq!(kinds.len(), COLOURS.len() * Shape::ALL.len());
    }

    #[test]
    fn white_letters_read_on_every_colour_and_on_its_shape() {
        for colour in COLOURS {
            let icon = WorkspaceIcon {
                letters: "A".into(),
                colour,
                shape: Shape::Slope,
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
        for (name, letters) in [("", "?"), ("🦊 fox", "🦊F"), ("élan", "É")] {
            let icon = WorkspaceIcon::made_up(WorkspaceId::new(), name);
            assert_eq!(icon.letters, letters);
        }
    }

    #[gpui::test]
    fn every_shape_can_be_drawn(cx: &mut gpui::TestAppContext) {
        let renderer = cx.update(|cx| cx.svg_renderer());
        for shape in Shape::ALL {
            let drawn = renderer.render_single_frame(shape.svg().as_bytes(), 1.0);
            assert!(drawn.is_ok(), "{shape:?}: {:?}", drawn.err());
        }
    }
}
