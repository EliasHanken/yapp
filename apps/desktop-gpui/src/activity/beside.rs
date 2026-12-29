//! What you opened from For you, beside the list: the channel, conversation or thread the row
//! is about, as in its own place but with a header that says where it is, and leads there. It's
//! on screen like any open channel, so it's read as you see it; going through the list with the
//! arrows opens nothing, and reads nothing.
//!
//! Where there's no room for both ([`split`]) it has the list's place, and Back leads to the
//! list as you left it. Something large in it, or a page over it, has all the room too.

use gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, px,
};
use yapp_client_core::InboxKey;

use super::{ActivityPage, Stand};
use crate::composer::ComposeTarget;
use crate::icons::{Icon, icon};
use crate::keys;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::icon_button::IconButton;
use crate::voice;

/// The list is never narrower than this beside something.
const LIST_LEAST: f32 = 400.0;
/// Nor is what's beside it.
const BESIDE_LEAST: f32 = 340.0;
/// Nor wider: a thread in it takes the messages' place, as there's no room for both.
const BESIDE_MOST: f32 = 560.0;
/// How much of the page it has between those.
const BESIDE_PART: f32 = 0.4;

/// How wide what's beside the list is on a page `room` wide, if both fit.
pub(super) fn split(room: f32) -> Option<f32> {
    let beside = (room * BESIDE_PART)
        .clamp(BESIDE_LEAST, BESIDE_MOST)
        .round();
    (room - beside >= LIST_LEAST).then_some(beside)
}

impl Shell {
    /// How wide what you opened from For you is beside the list, on a page `room` wide; `None`
    /// while there's nothing beside it.
    pub(crate) fn beside_for_you(&self, room: f32) -> Option<f32> {
        let opened = (self.activity.open.as_ref())
            .is_some_and(|open| matches!(open.stand, Stand::Beside(_)));
        let covered = || self.page_open() || self.gone.is_some() || self.watching_large();
        split(room).filter(|_| opened && !covered())
    }

    /// Whether the list is drawn with something beside it.
    pub(crate) fn for_you_is_beside(&self) -> bool {
        self.beside_for_you(self.room_of_the_page()).is_some()
    }

    /// The list and how wide it is, while something is beside it.
    pub(crate) fn for_you_with_room(&self) -> Option<(Entity<ActivityPage>, f32)> {
        let room = self.room_of_the_page();
        let beside = self.beside_for_you(room)?;
        let open = self.activity.open.as_ref()?;
        Some((open.page.clone(), room - beside))
    }

    /// `go` to the channel `row` is about, beside the list or in its place.
    pub(super) fn open_beside(
        &mut self,
        row: InboxKey,
        cx: &mut Context<Self>,
        go: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        self.putting_activity(Stand::Beside(row), cx, go);
    }

    /// Before each draw: once the list gives its place to what was beside it, so do its keys.
    pub(crate) fn settle_for_you(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let room = self.room_of_the_page();
        let list = room - self.beside_for_you(room).unwrap_or_default();
        if let Some(open) = &self.activity.open {
            open.page.update(cx, |page, _| page.is_as_wide_as(list));
        }
        if self.page_open() || self.for_you_is_beside() {
            return;
        }
        let page = self.activity.open.as_ref().map(|open| open.page.read(cx));
        if page.is_some_and(|page| page.has_keys(window, cx)) {
            self.keys_to_what_you_opened(window, cx);
        }
    }

    fn keys_to_what_you_opened(&self, window: &mut Window, cx: &mut Context<Self>) {
        let target = match self.thread {
            Some(_) => ComposeTarget::Thread,
            None => ComposeTarget::Channel,
        };
        self.focus_composer_of(target, window, cx);
    }

    /// Leave the list for what's beside it, in the place it has without For you.
    fn open_whole(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_menus();
        if let Some(open) = &mut self.activity.open {
            open.stand = Stand::Aside;
            open.page.update(cx, |page, cx| page.has_beside(None, cx));
        }
        self.keys_to_what_you_opened(window, cx);
        cx.notify();
    }

    /// Across the top of what's beside the list: what it is and where, the way there, and Close.
    pub(crate) fn render_beside_header(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let c = t.colors;
        let channel = self.channel?;
        let title = self.current_title();
        let community = (self.workspaces.iter())
            .find(|w| w.channels.iter().any(|c| c.id == channel))
            .map(|w| w.name.clone());
        let glyph = self.current_channel().map(voice::channel_icon);
        let (says, whole) = match &community {
            Some(community) => (
                format!("{title}, in {community}"),
                format!("Open in {community}"),
            ),
            None => (title.clone(), "Open on its own".to_owned()),
        };
        let header = div()
            .flex_none()
            .h(px(t.layout.header_height))
            .pl(Theme::space(4))
            .pr(Theme::space(2))
            .flex()
            .items_center()
            .gap(Theme::space(1))
            .border_b_1()
            .border_color(c.line)
            .child(
                div()
                    .id("beside-title")
                    .debug_selector(|| "beside-title".into())
                    .role(Role::Heading)
                    .aria_label(SharedString::from(says))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .children(glyph.map(|g| icon(g, 14.0, c.muted).flex_none()))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(title),
                    )
                    .children(community.map(|community| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(t.size.small))
                            .text_color(c.muted)
                            .child(community)
                    })),
            )
            .child(
                IconButton::new("beside-whole", Icon::Enlarge, whole)
                    .build(&t)
                    .debug_selector(|| "beside-whole".into())
                    .on_click(cx.listener(|this, _, window, cx| this.open_whole(window, cx))),
            )
            .child(
                IconButton::new("beside-close", Icon::Close, "Close")
                    .shortcut(keys::BACK.shown())
                    .build(&t)
                    .debug_selector(|| "beside-close".into())
                    .on_click(cx.listener(|this, _, window, cx| this.back_to_activity(window, cx))),
            );
        Some(header.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_fit_or_there_is_one() {
        for room in (300..3000).map(|w| w as f32) {
            let Some(beside) = split(room) else {
                assert!(room < LIST_LEAST + BESIDE_LEAST);
                continue;
            };
            assert!((BESIDE_LEAST..=BESIDE_MOST).contains(&beside));
            assert!(room - beside >= LIST_LEAST, "{room}");
        }
        assert_eq!(split(988.0), Some(395.0), "a window of 1280");
    }
}
