//! A YouTube video's card: its picture, title and channel, and where it's from, in words.
//! Nothing lies on the picture, and it shows whole: YouTube asks for both. The picture comes
//! from the server this app is signed in to, never from YouTube.

use std::path::PathBuf;

use gpui::{
    AnyElement, App, ClickEvent, Context, FontWeight, InteractiveElement as _, IntoElement,
    ObjectFit, ParentElement as _, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, Window, div, img, px,
};
use yapp_domain::{ChannelId, LinkPictureId, MessageId};
use yapp_protocol::link_cards::LinkCardDto;

use crate::attachments::LocalFile;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::reachable;

/// The widest a video's card gets.
const CARD_WIDTH: f32 = 440.0;
/// Its picture, half as large as it comes: sharp on a dense screen.
const PICTURE: (f32, f32) = (160.0, 90.0);
/// With less room than this beside the picture, the words go under it.
const WORDS_WIDTH: f32 = 150.0;

/// A video's picture, as far as it's here.
pub(super) enum Picture {
    /// There's none to show: the words have the card to themselves.
    None,
    /// On its way: its place is kept, so nothing moves when it comes.
    Coming,
    Here(PathBuf),
}

/// The card as a screen reader says it.
fn spoken(card: &LinkCardDto) -> String {
    match &card.author {
        Some(channel) => format!("Video on YouTube: {}. By {channel}.", card.title),
        None => format!("Video on YouTube: {}.", card.title),
    }
}

/// `card` as it's drawn, opening through `open`.
pub(super) fn draw(
    card: &LinkCardDto,
    id: SharedString,
    picture: Picture,
    t: &Theme,
    open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let c = t.colors;
    let quiet = |line: String| {
        div()
            .min_w_0()
            .truncate()
            .text_size(px(t.size.caption))
            .text_color(c.muted)
            .child(line)
    };
    let place = |picture: Option<PathBuf>| {
        let place = div().flex_none().w(px(PICTURE.0)).h(px(PICTURE.1));
        match picture {
            Some(file) => place.child(img(file).size_full().object_fit(ObjectFit::Contain)),
            None => place.bg(c.hover),
        }
    };
    let picture = match picture {
        Picture::None => None,
        Picture::Coming => Some(place(None)),
        Picture::Here(file) => Some(place(Some(file))),
    };
    reachable(div().id(id))
        .debug_selector(|| "video-card".into())
        .role(Role::Link)
        .aria_label(SharedString::from(spoken(card)))
        .w_full()
        .max_w(px(CARD_WIDTH))
        .p(Theme::space(3))
        .flex()
        .flex_wrap()
        .gap(Theme::space(3))
        .rounded(px(t.radius.md))
        .border_1()
        .border_color(c.line)
        .bg(c.panel)
        .cursor_pointer()
        .hover(|s| s.bg(c.hover))
        .on_click(open)
        .children(picture)
        .child(
            div()
                .flex_1()
                .min_w(px(WORDS_WIDTH))
                .flex()
                .flex_col()
                .gap(Theme::space(1))
                .child(quiet("YouTube".to_owned()))
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(t.size.small))
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_clamp(2)
                        .text_ellipsis()
                        .child(card.title.clone()),
                )
                .children(card.author.clone().map(quiet)),
        )
        .into_any_element()
}

impl Shell {
    /// The picture of a card on `message`, if it's here; otherwise start fetching it from
    /// the server (the list redraws when it arrives). One that can't be had is none: the
    /// card says enough without it.
    pub(super) fn video_picture(
        &mut self,
        channel: ChannelId,
        message: MessageId,
        picture: Option<LinkPictureId>,
        cx: &mut Context<Self>,
    ) -> Picture {
        let Some(id) = picture else {
            return Picture::None;
        };
        match self.link_pictures.get(&id) {
            Some(LocalFile::Ready(file)) => return Picture::Here(file.clone()),
            Some(LocalFile::Loading) => return Picture::Coming,
            Some(LocalFile::Failed | LocalFile::Damaged) => return Picture::None,
            None => {}
        }
        self.link_pictures.insert(id, LocalFile::Loading);
        let client = self.client.clone();
        let job =
            (self.rt).spawn(async move { client.link_picture_file(channel, message, id).await });
        cx.spawn(async move |this, cx| {
            let state = match job.await {
                Ok(Ok(file)) => LocalFile::Ready(file),
                Ok(Err(e)) => {
                    log::warn!("fetching a card's picture: {e}");
                    LocalFile::Failed
                }
                Err(e) => {
                    log::warn!("fetching a card's picture: {e}");
                    LocalFile::Failed
                }
            };
            let _ = this.update(cx, |s, cx| {
                s.link_pictures.insert(id, state);
                cx.notify();
            });
        })
        .detach();
        Picture::Coming
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::{ImgResourceLoader, Render, Resource, TestAppContext};
    use time::macros::datetime;
    use yapp_picture_notes::Kind;
    use yapp_picture_notes::samples::{cut_off, plain, progressive, two_sizes};
    use yapp_protocol::link_cards::{LinkCardKind, LinkCardState};

    use super::*;
    use crate::a11y_tree;

    fn video(title: &str, channel: Option<&str>) -> LinkCardDto {
        LinkCardDto {
            url: "https://www.youtube.com/watch?v=dQw4w9WgXcQ".into(),
            kind: LinkCardKind::YouTube,
            repo: String::new(),
            number: 0,
            title: title.into(),
            state: LinkCardState::Plain,
            assignees: Vec::new(),
            workflow: None,
            branch: None,
            name: None,
            author: channel.map(Into::into),
            lines: None,
            picture: None,
            as_of: datetime!(2026-12-31 14:05 UTC),
        }
    }

    struct Shown {
        card: LinkCardDto,
        picture: fn() -> Picture,
        width: f32,
        opened: Rc<Cell<u32>>,
    }

    impl Render for Shown {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let opened = self.opened.clone();
            div().w(px(self.width)).child(draw(
                &self.card,
                "card".into(),
                (self.picture)(),
                &Theme::load(true),
                move |_, _, _| opened.set(opened.get() + 1),
            ))
        }
    }

    #[gpui::test]
    fn a_video_is_one_link_that_reads_whole_and_shows_markup_as_text(cx: &mut TestAppContext) {
        let opened = Rc::new(Cell::new(0));
        let shown = Shown {
            card: video("Fold a **paper** <b>boat</b>", Some("Slow Harbour Crafts")),
            picture: || Picture::None,
            width: 600.0,
            opened: opened.clone(),
        };
        let (view, cx) = cx.add_window_view(|_, _| shown);
        cx.run_until_parked();
        let tree = a11y_tree::tree(cx);
        let node = tree
            .labelled("Video on YouTube: Fold a **paper** <b>boat</b>. By Slow Harbour Crafts.");
        assert_eq!(node.role, "Link");
        assert!(node.accepts("Click"));
        let links = tree.nodes.iter().filter(|n| n.role == "Link");
        assert_eq!(links.count(), 1, "one stop");

        view.update(cx, |v, cx| {
            v.card = video("Fold a boat", None);
            cx.notify();
        });
        cx.run_until_parked();
        a11y_tree::tree(cx).labelled("Video on YouTube: Fold a boat.");
    }

    struct Pictured(PathBuf);

    impl Render for Pictured {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(600.0)).child(draw(
                &video("Fold a boat", None),
                "card".into(),
                Picture::Here(self.0.clone()),
                &Theme::load(true),
                |_, _, _| {},
            ))
        }
    }

    /// Our server keeps no picture that says a second size, but another could send one, and
    /// one cut off comes from ours too.
    #[gpui::test]
    fn a_picture_cut_off_or_of_two_sizes_is_small_or_none(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let small = plain(Kind::Jpeg);
        for (name, bytes) in [
            ("two sizes", two_sizes(small)),
            ("two sizes, in parts", two_sizes(progressive())),
            ("cut off", cut_off(Kind::Jpeg)),
            ("cut off, in parts", progressive()[..500].to_vec()),
        ] {
            let file = dir.path().join(name);
            std::fs::write(&file, bytes).unwrap();
            {
                let (_, cx) = cx.add_window_view(|_, _| Pictured(file.clone()));
                cx.run_until_parked();
                let card = cx.debug_bounds("video-card").expect("the card shows");
                assert!(card.size.height < px(130.0), "{name}: {card:?}");
            }
            let source = Resource::Path(file.as_path().into());
            let loaded = cx.update(|cx| cx.fetch_asset::<ImgResourceLoader>(&source));
            if let Ok(picture) = loaded.expect("the card loaded it") {
                let size = picture.size(0);
                let (width, height) = (size.width.0, size.height.0);
                assert!(width <= 24 && height <= 16, "{name}: {width} by {height}");
            }
        }
    }

    #[gpui::test]
    fn the_picture_keeps_its_place_and_a_narrow_card_puts_the_words_under_it(
        cx: &mut TestAppContext,
    ) {
        let shown = Shown {
            card: video("Fold a boat", Some("Slow Harbour Crafts")),
            picture: || Picture::None,
            width: 600.0,
            opened: Rc::default(),
        };
        let (view, cx) = cx.add_window_view(|_, _| shown);
        let mut size = |picture: fn() -> Picture, width: f32| {
            view.update(cx, |v, cx| {
                (v.picture, v.width) = (picture, width);
                cx.notify();
            });
            cx.run_until_parked();
            let card = cx.debug_bounds("video-card").expect("it shows");
            (card.size.width, card.size.height)
        };
        let bare = size(|| Picture::None, 600.0);
        let coming = size(|| Picture::Coming, 600.0);
        let narrow = size(|| Picture::Coming, 280.0);
        assert_eq!((bare.0, coming.0), (px(440.0), px(440.0)));
        assert!(
            bare.1 + px(15.0) < coming.1,
            "no gap where there's no picture: {bare:?}, {coming:?}"
        );
        assert!(
            coming.1 >= px(90.0) && coming.1 < px(130.0),
            "beside it: {coming:?}"
        );
        assert!(narrow.1 > coming.1 + px(30.0), "under it: {narrow:?}");
    }
}
