//! Small rounded labels: a count on a row ("4"), or a tag beside a name ("Bot",
//! "Admin"). A count is filled so it's seen at a glance; a tag is quiet.

use gpui::{
    Div, FontWeight, ParentElement as _, SharedString, Styled as _, div,
    prelude::FluentBuilder as _, px,
};

use crate::icons::{Icon, icon};
use crate::theme::Theme;

/// What a count is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Count {
    /// New messages.
    Unread,
    /// What is for you: a mention, a reply, a message, a request.
    ForYou,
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
        .map(|d| match kind {
            Count::Unread => d.bg(c.accent_strong).text_color(c.on_strong),
            Count::ForYou => d.bg(c.danger_strong).text_color(c.on_danger),
        })
        .text_size(px(t.size.caption))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

/// A quiet tag beside a name.
pub fn tag(text: impl Into<SharedString>, t: &Theme) -> Div {
    let c = t.colors;
    div()
        .flex_none()
        .px(px(6.0))
        .rounded(px(t.radius.xs))
        .bg(c.fill)
        .text_size(px(t.size.caption))
        .text_color(c.soft)
        .child(text.into())
}

/// The word for YAPP's own bots, wherever it's shown or said. Only what the server says
/// about an app ([`crate::workspace_apps`]) puts it there, never a name.
pub const OFFICIAL: &str = "Official";

/// The tag beside a bot's name, wherever a bot appears (M3, ADR-0016): an app's bot is
/// never mistaken for a person. One of YAPP's own is "Official", with a tick as well as a
/// colour; any other is a Bot, and so is one we can't tell about.
pub fn bot_tag(official: bool, t: &Theme) -> Div {
    if !official {
        return tag("Bot", t);
    }
    let c = t.colors;
    tag(OFFICIAL, t)
        .flex()
        .items_center()
        .gap(px(2.0))
        .text_color(c.accent_text)
        .child(icon(Icon::Check, 10.0, c.accent_text))
}

/// The tag beside the name of a bot that's known to be an agent.
pub fn agent_tag(official: bool, t: &Theme) -> Div {
    match official {
        true => bot_tag(true, t),
        false => tag("Agent", t),
    }
}

/// The same for a screen reader, after a name: "Poll (bot)".
pub fn spoken(official: bool) -> String {
    match official {
        true => format!("({OFFICIAL} bot)"),
        false => "(bot)".to_owned(),
    }
}

/// The same of an agent: "Atlas (agent)".
pub fn spoken_agent(official: bool) -> String {
    match official {
        true => spoken(true),
        false => "(agent)".to_owned(),
    }
}

/// What [`OFFICIAL`] promises, on `server`: no more than that server is worth.
pub fn official_meaning(server: &str) -> String {
    format!("{OFFICIAL}: comes with YAPP and runs on this server, {server}.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_word_is_one_everywhere_and_says_whose_server() {
        assert_eq!(spoken(true), "(Official bot)");
        assert_eq!(spoken(false), "(bot)");
        let meaning = official_meaning("chat.example.org");
        assert!(meaning.starts_with("Official: "), "{meaning}");
        assert!(meaning.contains("chat.example.org"), "{meaning}");
    }
}
