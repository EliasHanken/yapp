//! Small rounded labels: a count on a row ("4"), or a tag beside a name ("Bot",
//! "Admin"). A count is filled so it's seen at a glance; a tag is framed and quiet.

use gpui::{Div, FontWeight, ParentElement as _, SharedString, Styled as _, div, px};

use crate::theme::Theme;

/// What a count is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Count {
    /// New messages.
    Unread,
    /// Messages that mention you.
    Mentions,
}

/// A filled count, such as unread messages on a channel.
pub fn count(text: impl Into<SharedString>, kind: Count, t: &Theme) -> Div {
    let c = t.colors;
    div()
        .flex_none()
        .min_w(px(18.0))
        .flex()
        .justify_center()
        .px(px(6.0))
        .rounded_full()
        .bg(match kind {
            Count::Unread => c.accent_strong,
            Count::Mentions => c.danger_strong,
        })
        .text_color(c.on_strong)
        .text_size(px(t.size.caption))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

/// A framed tag beside a name.
pub fn tag(text: impl Into<SharedString>, t: &Theme) -> Div {
    let c = t.colors;
    div()
        .flex_none()
        .px(px(4.0))
        .rounded(px(t.radius.xs))
        .border_1()
        .border_color(c.line)
        .text_size(px(t.size.caption))
        .text_color(c.muted)
        .child(text.into())
}

/// The tag beside a bot's name, wherever a bot appears (M3, ADR-0016): an app's bot is
/// never mistaken for a person.
pub fn bot_tag(t: &Theme) -> Div {
    tag("Bot", t)
}
