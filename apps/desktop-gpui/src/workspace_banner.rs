//! What's under a workspace's name in the channel list: a picture, or one drawn from the
//! icon's shape on its colour. Its lower third fades into the list, and nothing is ever
//! written on it. The open channel there has a little of the workspace's colour too.

use std::sync::Arc;

use gpui::{
    Context, Div, Hsla, Img, InteractiveElement as _, ParentElement as _, RenderImage, Styled as _,
    StyledImage as _, Window, div, img, linear_color_stop, linear_gradient, px, svg,
};
use yapp_domain::{Known as _, LookPictureId};
use yapp_protocol::look::{BannerDto, LookDto};

use crate::avatar::LookBanner;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::theme::contrast::{Need, legible_on, over, ratio};
use crate::workspace_icon::{WorkspaceIcon, drawing};

/// How many times wider than high it is.
const WIDER: f32 = 3.0;
/// The part of its height over which it fades.
/// The room at each side of the rows in the list.
const ROWS_INSET: f32 = 8.0;
const FADES: f32 = 1.0 / 3.0;

/// How much of the workspace's colour the open channel has at least, in hundredths, on a light
/// list and a dark one.
const TINT_LIGHT: u8 = 14;
const TINT_DARK: u8 = 22;

/// How high one `width` wide is.
pub(crate) fn height(width: f32) -> f32 {
    (width / WIDER).round()
}

/// The picture `look` has there, if it is one.
pub(crate) fn picture_of(look: &LookDto) -> Option<LookPictureId> {
    match look.banner {
        BannerDto::Picture { picture } => Some(picture),
        _ => None,
    }
}

/// Whether `look` has one to show, and to hide.
pub(crate) fn has_banner(look: &LookDto) -> bool {
    !matches!(look.banner, BannerDto::None | BannerDto::Unknown)
}

/// Where one goes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Room {
    pub width: f32,
    /// How round its upper corners are.
    pub corner: f32,
    /// The background it fades into.
    pub into: Hsla,
}

/// What's shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WorkspaceBanner {
    Drawn,
    Picture(Arc<RenderImage>),
    /// Its picture is on its way: the room is kept, so the list doesn't jump.
    Coming,
}

impl WorkspaceBanner {
    /// The one `look` has, with its picture as far as that is. None if nobody chose one, and
    /// no hole where a picture can't be had.
    pub(crate) fn of(look: &LookDto, picture: Option<LookBanner>) -> Option<WorkspaceBanner> {
        match (look.banner, picture) {
            (BannerDto::None | BannerDto::Unknown, _) => None,
            (BannerDto::Drawn, _) => Some(WorkspaceBanner::Drawn),
            (BannerDto::Picture { .. }, Some(LookBanner::Here(picture))) => {
                Some(WorkspaceBanner::Picture(picture))
            }
            (BannerDto::Picture { .. }, Some(LookBanner::Coming)) => Some(WorkspaceBanner::Coming),
            (BannerDto::Picture { .. }, Some(LookBanner::Missing) | None) => None,
        }
    }

    /// It, of the workspace whose icon this is.
    pub(crate) fn render(&self, icon: &WorkspaceIcon, room: Room) -> Div {
        let Room {
            width,
            corner,
            into,
        } = room;
        let height = height(width);
        let (fill, deep) = icon.fills();
        let banner = div()
            .debug_selector(|| "workspace-banner".to_owned())
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(height))
            .rounded_t(px(corner))
            .overflow_hidden();
        let banner = match self {
            WorkspaceBanner::Coming => return banner,
            WorkspaceBanner::Drawn => banner.bg(fill).child(
                svg()
                    .data(three_beside(drawing(icon.shape), corner / width).as_bytes())
                    .absolute()
                    .inset_0()
                    .size_full()
                    .text_color(deep),
            ),
            // The colour is behind it, for a drawing on nothing.
            WorkspaceBanner::Picture(picture) => {
                banner.bg(fill).child(across(picture.clone(), corner))
            }
        };
        let [from, to] = fade(into);
        banner.child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(height * FADES))
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(from, 0.0),
                    linear_color_stop(to, 1.0),
                )),
        )
    }
}

/// `picture` over all of it. Its corners are its own: GPUI clips to straight ones only.
fn across(picture: Arc<RenderImage>, corner: f32) -> Img {
    img(picture)
        .size_full()
        .rounded_t(px(corner))
        .object_fit(gpui::ObjectFit::Cover)
}

/// What's laid over its lower part, from top to bottom: at the edge it's the background there.
fn fade(into: Hsla) -> [Hsla; 2] {
    [into.opacity(0.0), into]
}

/// The shape three times beside each other, which is as wide as a banner. Its upper corners
/// are as round as `corner` says, a part of its width.
fn three_beside(shape: &str, corner: f32) -> String {
    let r = 108.0 * corner;
    let right = 108.0 - r;
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 108 36"><clipPath id="a"><path d="M0 36V{r}A{r} {r} 0 0 1 {r} 0H{right}A{r} {r} 0 0 1 108 {r}V36z"/></clipPath><clipPath id="c"><path d="M0 0h36v36H0z"/></clipPath><g clip-path="url(#a)"><g clip-path="url(#c)">{shape}</g><g transform="translate(36)"><g clip-path="url(#c)">{shape}</g></g><g transform="translate(72)"><g clip-path="url(#c)">{shape}</g></g></g></svg>"#
    )
}

/// How the open channel looks in the list of the workspace with this icon.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Tint {
    pub background: Hsla,
    /// Its icon, on that.
    pub mark: Hsla,
}

/// The tint of the workspace with this icon. The open channel stands out from the list at
/// least as much as one without a colour does.
pub(crate) fn tint(icon: &WorkspaceIcon, t: &Theme) -> Tint {
    let c = t.colors;
    let list = c.sidebar;
    let (fill, _) = icon.fills();
    let least = match list.l < 0.5 {
        true => TINT_DARK,
        false => TINT_LIGHT,
    };
    let usual = ratio(over(c.selected, list), list.into());
    let background = (least..=100)
        .map(|much| over(fill.opacity(f32::from(much) / 100.0), list))
        .find(|tint| ratio(*tint, list.into()) >= usual)
        .map_or(over(c.selected, list).into(), Hsla::from);
    Tint {
        background,
        // It has the usual background under the pointer.
        mark: legible_on(
            t,
            fill,
            &[background, over(c.hover, list).into()],
            Need::Mark,
        ),
    }
}

impl Shell {
    /// What's under the open workspace's name, and the colour of its open channel.
    pub(crate) fn look_of_the_list(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Option<Div>, Option<Tint>) {
        let t = self.theme;
        // As wide as the rows under it.
        let width = t.layout.sidebar_width - 2.0 * ROWS_INSET;
        let open = (self.workspaces.get(self.ws_ix)).map(|w| (w.id, w.name.clone()));
        let look =
            (open.as_ref()).map_or_else(LookDto::default, |(id, _)| self.client.look_for_you(*id));
        let picture = self.look_banners.show(
            picture_of(&look),
            (width, height(width)),
            window.scale_factor(),
            (&self.client, &self.rt),
            cx,
            |s| &mut s.look_banners,
        );
        let Some((id, name)) = open else {
            return (None, None);
        };
        let icon = WorkspaceIcon::of(id, &name, &look, None);
        let banner = WorkspaceBanner::of(&look, picture).map(|banner| {
            let room = Room {
                width,
                corner: t.radius.md,
                into: t.colors.sidebar,
            };
            // Right under the name: past some of the room over the rows.
            banner.render(&icon, room).mt(-Theme::space(2))
        });
        // A colour nobody chose says nothing of the workspace, so its list has none.
        let chosen = look.colour.is_some_and(|colour| colour.is_known());
        let shows = chosen && !self.client.looks_shown().hides_colours;
        (banner, shows.then(|| tint(&icon, &t)))
    }
}

#[cfg(test)]
mod shell_tests;

#[cfg(test)]
mod tests {
    use yapp_domain::{IconShape, WorkspaceId};

    use super::*;
    use crate::role_look::COLOURS;
    use crate::theme::contrast::ratio;
    use crate::workspace_icon::tests::pixel;

    fn icons() -> impl Iterator<Item = WorkspaceIcon> {
        COLOURS.into_iter().map(|colour| {
            let look = LookDto {
                colour: Some(colour),
                ..LookDto::default()
            };
            WorkspaceIcon::of(WorkspaceId::new(), "Night Owls", &look, None)
        })
    }

    #[test]
    fn words_and_marks_read_on_every_tint() {
        for t in [true, false].map(Theme::load) {
            let c = t.colors;
            for icon in icons() {
                let tint = tint(&icon, &t);
                let on = tint.background.into();
                let is = format!("{:?}, dark: {}", icon.colour, c.sidebar.l < 0.5);
                let words = ratio(c.text.into(), on);
                assert!(words >= 7.0, "{is}: words {words:.2}");
                for (what, mark) in [
                    ("its icon", tint.mark),
                    ("the ring round it", c.focus_ring),
                    ("a small mark", c.muted),
                ] {
                    let got = ratio(over(mark, tint.background), on);
                    assert!(got >= 3.0, "{is}: {what} {got:.2}");
                }
                let pointed_at = ratio(tint.mark.into(), over(c.hover, c.sidebar));
                assert!(pointed_at >= 3.0, "{is}: its icon {pointed_at:.2}");
                let (stands_out, usual) = (
                    ratio(on, c.sidebar.into()),
                    ratio(over(c.selected, c.sidebar), c.sidebar.into()),
                );
                assert!(stands_out >= usual, "{is}: {stands_out:.2} of {usual:.2}");
                // The words on a pill read on the pill itself. Its shape stands out, or does so
                // as it does on an open channel without a colour.
                for (what, pill) in [("unread", c.accent_strong), ("mentions", c.danger_strong)] {
                    let (got, usual) = (
                        ratio(pill.into(), on),
                        ratio(pill.into(), over(c.selected, c.sidebar)),
                    );
                    assert!(
                        got >= 3.0_f32.min(usual - 0.05),
                        "{is}: {what} {got:.2} of {usual:.2}"
                    );
                }
            }
        }
    }

    #[test]
    fn it_fades_into_the_list_itself() {
        for t in [true, false].map(Theme::load) {
            let list = t.colors.sidebar;
            let [from, to] = fade(list);
            assert_eq!(to, list);
            assert_eq!(over(from, gpui::red()), over(gpui::red(), gpui::red()));
        }
    }

    #[test]
    fn a_picture_that_cant_be_had_leaves_no_hole() {
        let picture = LookPictureId::new();
        let look = |banner| LookDto {
            banner,
            ..LookDto::default()
        };
        let with = look(BannerDto::Picture { picture });
        assert_eq!(picture_of(&with), Some(picture));
        let of = |banner| WorkspaceBanner::of(&with, Some(banner));
        assert_eq!(of(LookBanner::Missing), None);
        assert_eq!(of(LookBanner::Coming), Some(WorkspaceBanner::Coming));
        let here = pixel();
        assert_eq!(
            of(LookBanner::Here(here.clone())),
            Some(WorkspaceBanner::Picture(here))
        );
        let drawn = WorkspaceBanner::of(&look(BannerDto::Drawn), None);
        assert_eq!(drawn, Some(WorkspaceBanner::Drawn));
        for nothing in [BannerDto::None, BannerDto::Unknown] {
            assert_eq!(WorkspaceBanner::of(&look(nothing), None), None);
        }
    }

    #[gpui::test]
    fn every_shape_makes_one(cx: &mut gpui::TestAppContext) {
        let renderer = cx.update(|cx| cx.svg_renderer());
        for shape in IconShape::ALL {
            let svg = three_beside(drawing(shape), 0.0);
            let drawn = renderer.render_single_frame(svg.as_bytes(), 1.0);
            assert!(drawn.is_ok(), "{shape:?}: {:?}", drawn.err());
        }
    }

    /// Whatever lies in the corners of a sheet with round ones is cut with them.
    #[gpui::test]
    fn the_upper_corners_are_round_where_they_should_be(cx: &mut gpui::TestAppContext) {
        let renderer = cx.update(|cx| cx.svg_renderer());
        let full = r#"<path d="M0 0h36v36H0z"/>"#;
        let solid = |corner| {
            let svg = three_beside(full, corner);
            let drawn = renderer.render_single_frame(svg.as_bytes(), 1.0);
            let drawn = drawn.expect("drawn");
            let size = drawn.size(0);
            let (width, height) = (size.width.0 as usize, size.height.0 as usize);
            let pixels = drawn.as_bytes(0).expect("pixels").to_vec();
            let at = |x: usize, y: usize| pixels[(y * width + x) * 4 + 3] == u8::MAX;
            let middle = at(width / 2, height / 2);
            let upper = [at(0, 0), at(width - 1, 0)];
            let lower = [at(0, height - 1), at(width - 1, height - 1)];
            (upper, middle, lower)
        };
        assert_eq!(solid(0.0), ([true; 2], true, [true; 2]));
        assert_eq!(solid(0.05), ([false; 2], true, [true; 2]));

        let mut picture = across(pixel(), 9.0);
        let corners = &picture.style().corner_radii;
        assert_eq!(corners.top_left, Some(px(9.0).into()));
        assert_eq!(corners.top_right, Some(px(9.0).into()));
        assert_eq!(corners.bottom_left, None);
    }
}
