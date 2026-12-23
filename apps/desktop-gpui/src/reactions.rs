//! Reactions on messages (M1.5 slice 1). Under a message, its reactions with counts,
//! yours outlined; click one to add or take back yours. React, among a message's hover
//! actions, opens a row of quick emoji under it. The full picker is slice 2.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, img,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::cache::MessageView;
use yapp_domain::{ChannelId, MessageId, ReactionEmoji};
use yapp_protocol::http::ReactionDto;

use crate::composer::ComposeTarget;
use crate::emoji_picker::EmojiTarget;
use crate::flags;
use crate::icons::Icon;
use crate::shell::Shell;
use crate::small_moves;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::icon_button::icon_button;

/// A count's line height, in its text's size: what it rolls by when it changes.
const LINE: f32 = 1.4;

/// The quick set offered by React.
pub(crate) const QUICK: [&str; 8] = ["👍", "❤️", "😂", "🎉", "😮", "😢", "🙏", "👀"];

/// How a reaction is read out: "👍 2, including you".
pub(crate) fn describe(r: &ReactionDto) -> String {
    let people = match r.count {
        1 => "1 person".to_owned(),
        n => format!("{n} people"),
    };
    match r.me {
        true => format!("{} by {people}, including you", r.emoji),
        false => format!("{} by {people}", r.emoji),
    }
}

impl Shell {
    /// Whether `row` can take reactions: on the server, with text or files to react to.
    pub(crate) fn can_react(row: &MessageView) -> bool {
        row.id.is_some() && row.state == yapp_client_core::cache::DeliveryState::Sent
    }

    /// The reactions under `row`, if it has any.
    pub(crate) fn render_reactions(
        &self,
        pane: ComposeTarget,
        row: &MessageView,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (channel, message) = (self.channel?, row.id?);
        if row.reactions.is_empty() {
            return None;
        }
        let t = self.theme;
        let c = t.colors;
        let local_id = row.local_id;
        let moves = self.moves_in(pane);
        let custom_image = |name: &str| self.emoji_here().and_then(|set| set.image(name));
        let chips = row.reactions.iter().enumerate().map(|(i, r)| {
            let (emoji, me) = (r.emoji.clone(), r.me);
            div()
                .id(SharedString::from(format!("reaction-{local_id}-{i}")))
                .debug_selector(move || format!("reaction-{i}"))
                .role(Role::Button)
                .aria_label(SharedString::from(describe(r)))
                .aria_selected(me)
                .map(reachable)
                .flex()
                .items_center()
                .gap(px(4.0))
                .px(Theme::space(2))
                .py(px(1.0))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(if me { c.accent } else { c.line })
                .when(me, |d| d.bg(c.hover))
                .text_size(px(t.size.small))
                .cursor_pointer()
                .hover(|s| s.bg(c.hover))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.react(channel, message, emoji.clone(), !me, cx)
                }))
                .child(
                    match r.emoji.custom_name().and_then(|n| custom_image(n.as_str())) {
                        Some(path) => img(path)
                            .id("reaction-img")
                            .size(px(16.0))
                            .into_any_element(),
                        None => flags::word(&r.emoji.to_string()).into_any_element(),
                    },
                )
                .child(
                    div()
                        .text_color(if me { c.accent_text } else { c.muted })
                        .line_height(px(t.size.small * LINE))
                        .child(
                            match moves.and_then(|m| m.rolled_from(local_id, &r.emoji)) {
                                Some(was) => {
                                    small_moves::rolling(was, r.count, px(t.size.small * LINE))
                                }
                                None => r.count.to_string().into_any_element(),
                            },
                        ),
                )
        });
        Some(
            div()
                .flex()
                .flex_wrap()
                .gap(Theme::space(1))
                .pt(Theme::space(1))
                .children(chips)
                .into_any_element(),
        )
    }

    /// The quick emoji under `row` while React is open for it.
    pub(crate) fn render_quick_reactions(
        &self,
        row: &MessageView,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.reacting != Some(row.local_id) {
            return None;
        }
        let (channel, message) = (self.channel?, row.id?);
        let t = self.theme;
        let c = t.colors;
        let local_id = row.local_id;
        let mine = |emoji: &ReactionEmoji| row.reactions.iter().any(|r| r.emoji == *emoji && r.me);
        let choices = QUICK
            .iter()
            .filter_map(|s| ReactionEmoji::parse(s).ok())
            .map(|emoji| {
                let had = mine(&emoji);
                div()
                    .id(SharedString::from(format!("quick-{local_id}-{emoji}")))
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("React with {emoji}")))
                    .map(reachable)
                    .size(px(30.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(t.radius.sm))
                    .text_size(px(t.size.title))
                    .cursor_pointer()
                    .hover(|s| s.bg(c.hover))
                    .focus_visible(|s| s.border_1().border_color(c.focus_ring))
                    .child(emoji.to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.reacting = None;
                        this.react(channel, message, emoji.clone(), !had, cx)
                    }))
            });
        Some(
            div()
                .id(SharedString::from(format!("quick-reactions-{local_id}")))
                .role(Role::Toolbar)
                .aria_label("Quick reactions")
                .flex()
                .items_center()
                .gap(px(2.0))
                .mt(Theme::space(1))
                .p(px(2.0))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(c.line)
                .bg(c.bg)
                .children(choices)
                .child(
                    icon_button(
                        SharedString::from(format!("quick-more-{local_id}")),
                        Icon::Emoji,
                        "More emoji",
                        &t,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.reacting = None;
                        let target = EmojiTarget::Reaction { channel, message };
                        this.open_emoji_picker(target, window, cx)
                    })),
                )
                .child(
                    icon_button(
                        SharedString::from(format!("quick-close-{local_id}")),
                        Icon::Close,
                        "Close",
                        &t,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reacting = None;
                        cx.notify();
                    })),
                )
                .into_any_element(),
        )
    }

    /// Open or close the quick emoji under the row `local_id`.
    pub(crate) fn toggle_quick_reactions(&mut self, local_id: i64, cx: &mut Context<Self>) {
        self.reacting = (self.reacting != Some(local_id)).then_some(local_id);
        cx.notify();
    }

    /// `.` on `row`: your last reaction, or taken back if it has that from you. The quick
    /// emoji while there's none to repeat, or it's another workspace's own.
    pub(crate) fn react_again(&mut self, row: &MessageView, cx: &mut Context<Self>) {
        let known = |emoji: &ReactionEmoji| match emoji.custom_name() {
            Some(name) => {
                (self.emoji_here()).is_some_and(|e| e.by_name.contains_key(name.as_str()))
            }
            None => true,
        };
        let again = self.last_reaction.clone().filter(known);
        match (again, self.channel, row.id) {
            (Some(emoji), Some(channel), Some(message)) => {
                let had = row.reactions.iter().any(|r| r.me && r.emoji == emoji);
                self.react(channel, message, emoji, !had, cx);
            }
            _ => {
                self.reacting = Some(row.local_id);
                cx.notify();
            }
        }
    }

    pub(crate) fn react(
        &mut self,
        channel: ChannelId,
        message: MessageId,
        emoji: ReactionEmoji,
        on: bool,
        cx: &mut Context<Self>,
    ) {
        if on {
            self.last_reaction = Some(emoji.clone());
        }
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.react(channel, message, &emoji, on).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => this.show_failure(None, &e, cx),
                    Err(e) => this.show_problem(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quick_set_is_all_valid_reactions() {
        for s in QUICK {
            assert!(ReactionEmoji::parse(s).is_ok(), "{s}");
        }
    }

    #[test]
    fn reactions_are_read_out_with_counts_and_yours() {
        let r = |count, me| ReactionDto {
            emoji: ReactionEmoji::parse("👍").unwrap(),
            count,
            me,
        };
        assert_eq!(describe(&r(1, false)), "👍 by 1 person");
        assert_eq!(describe(&r(3, true)), "👍 by 3 people, including you");
    }
}
