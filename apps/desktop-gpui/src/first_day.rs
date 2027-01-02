//! Help on somebody's first day (#749): a few lines that stand where they're needed, each with
//! the button that goes there. Nothing opens over what you're doing.

use gpui::{
    AnyElement, App, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    RenderOnce, Role, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window, div, px,
};
use yapp_domain::{ChannelId, ChannelUse};

use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::in_view::{follow, in_view};
use crate::ui::note::note;
use crate::ui::scrollbar::Scrolls as _;

#[cfg(test)]
mod tests;
pub(crate) mod ways;

/// The sentence of a [`line`], as it's drawn and as a screen reader says it.
pub(crate) struct About {
    drawn: AnyElement,
    spoken: SharedString,
}

impl<T: Into<SharedString>> From<T> for About {
    fn from(words: T) -> About {
        let spoken: SharedString = words.into();
        let drawn = spoken.clone().into_any_element();
        About { drawn, spoken }
    }
}

/// One line in a list of them: what it's about, a sentence on it, and its button, which goes
/// under the words where there's no room beside them.
pub(crate) fn line(
    glyph: Icon,
    title: &'static str,
    about: impl Into<About>,
    button: Stateful<Div>,
    t: &Theme,
) -> AnyElement {
    let c = t.colors;
    let about = about.into();
    let words = div()
        .flex_1()
        .min_w(px(220.0))
        .child(div().font_weight(FontWeight::MEDIUM).child(title))
        .child(
            div()
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .child(about.drawn),
        );
    let row = div()
        .id(title)
        .role(Role::ListItem)
        .aria_label(format!("{title}. {}", about.spoken))
        .flex()
        .items_center()
        .gap(Theme::space(3))
        .py(Theme::space(3))
        .border_t_1()
        .border_color(c.line)
        .child(icon(glyph, 16.0, c.muted))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(Theme::space(2))
                .child(words)
                .child(button.flex_none()),
        );
    in_view((title, 0_usize), row).into_any_element()
}

/// `area`, which scrolls with `page` in it, and follows the keys from line to line.
#[derive(IntoElement)]
pub(crate) struct Follows {
    pub(crate) area: Stateful<Div>,
    pub(crate) page: Div,
    pub(crate) theme: Theme,
}

impl RenderOnce for Follows {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scroll = window.use_keyed_state("follows-the-keys", cx, |_, _| ScrollHandle::new());
        let scroll = scroll.read(cx).clone();
        let page = self.page.on_children_prepainted(follow(&scroll));
        self.area.child(page).scrolls_with(&scroll, &self.theme)
    }
}

impl Shell {
    /// In a voice room that's empty and that you may join from here: what comes of it.
    pub(crate) fn render_nobody_yet(&self, channel: ChannelId, voice_room: bool) -> Option<Div> {
        let client = &self.client;
        let yours_to_begin = voice_room
            && client.voice_known()
            && client.voice_in(channel).is_empty()
            && client.my_voice_channel().is_none()
            && client.may_use(channel, ChannelUse::Join);
        let t = self.theme;
        yours_to_begin.then(|| {
            div()
                .flex_1()
                .min_w(px(200.0))
                .flex()
                .flex_wrap()
                .gap_x(Theme::space(1))
                .text_size(px(t.size.small))
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child("Nobody's here yet."),
                )
                .child(note(JOIN_AND_THEY_SEE, &t).min_w_0())
        })
    }
}

const JOIN_AND_THEY_SEE: &str = "Join, and the others see in the list that you're here.";
