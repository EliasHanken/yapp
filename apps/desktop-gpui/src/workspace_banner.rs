//! What's under a workspace's name in the channel list: a picture, or one drawn from the
//! icon's shape on its colour. Its lower third fades into the list, and nothing is ever
//! written on it. The open channel there has a little of the workspace's colour too.

use std::sync::Arc;

use gpui::{
    Context, Div, Hsla, InteractiveElement as _, ParentElement as _, RenderImage, Styled as _,
    StyledImage as _, Window, div, img, linear_color_stop, linear_gradient, px, svg,
};
use yapp_domain::LookPictureId;
use yapp_protocol::look::{BannerDto, LookDto};

use crate::avatar::LookBanner;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::theme::contrast::{Need, legible_on, over};
use crate::workspace_icon::{WorkspaceIcon, drawing};

/// How many times wider than high it is.
const WIDER: f32 = 3.0;
/// The part of its height over which it fades.
const FADES: f32 = 1.0 / 3.0;

/// How much of the workspace's colour the open channel has, on a light list and a dark one.
const TINT_LIGHT: f32 = 0.14;
const TINT_DARK: f32 = 0.22;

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

    /// It, `width` wide, on a list whose background is `list`. It's of the workspace whose
    /// icon this is.
    pub(crate) fn render(&self, icon: &WorkspaceIcon, width: f32, list: Hsla) -> Div {
        let height = height(width);
        let (fill, deep) = icon.fills();
        let banner = div()
            .debug_selector(|| "workspace-banner".to_owned())
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(height))
            .overflow_hidden();
        let banner = match self {
            WorkspaceBanner::Coming => return banner,
            WorkspaceBanner::Drawn => banner.bg(fill).child(
                svg()
                    .data(three_beside(drawing(icon.shape)).as_bytes())
                    .absolute()
                    .inset_0()
                    .size_full()
                    .text_color(deep),
            ),
            // The colour is behind it, for a drawing on nothing.
            WorkspaceBanner::Picture(picture) => banner.bg(fill).child(
                img(picture.clone())
                    .size_full()
                    .object_fit(gpui::ObjectFit::Cover),
            ),
        };
        let [from, to] = fade(list);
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

/// What's laid over its lower part, from top to bottom: at the edge it's the list's own
/// background.
fn fade(list: Hsla) -> [Hsla; 2] {
    [list.opacity(0.0), list]
}

/// The shape three times beside each other, which is as wide as a banner.
fn three_beside(shape: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 108 36"><clipPath id="c"><path d="M0 0h36v36H0z"/></clipPath><g clip-path="url(#c)">{shape}</g><g transform="translate(36)"><g clip-path="url(#c)">{shape}</g></g><g transform="translate(72)"><g clip-path="url(#c)">{shape}</g></g></svg>"#
    )
}

/// How the open channel looks in the list of the workspace with this icon.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Tint {
    pub background: Hsla,
    /// Its icon, on that.
    pub mark: Hsla,
}

pub(crate) fn tint(icon: &WorkspaceIcon, t: &Theme) -> Tint {
    let list = t.colors.sidebar;
    let (fill, _) = icon.fills();
    let much = match list.l < 0.5 {
        true => TINT_DARK,
        false => TINT_LIGHT,
    };
    let background = over(fill.opacity(much), list).into();
    Tint {
        background,
        mark: legible_on(t, fill, &[background], Need::Mark),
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
        // Inside the line at its right.
        let width = t.layout.sidebar_width - 1.0;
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
            // As wide as the list, right under the name: past the room round the rows.
            (banner.render(&icon, width, t.colors.sidebar))
                .mx(-Theme::space(2))
                .mt(-Theme::space(3))
        });
        let shows = !self.client.looks_shown().hides_colours;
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
                assert_ne!(tint.background, c.sidebar, "{is}: it shows");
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
            let drawn = renderer.render_single_frame(three_beside(drawing(shape)).as_bytes(), 1.0);
            assert!(drawn.is_ok(), "{shape:?}: {:?}", drawn.err());
        }
    }
}
