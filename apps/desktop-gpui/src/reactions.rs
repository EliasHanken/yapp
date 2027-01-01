//! Reactions on messages (M1.5 slice 1). Under a message, its reactions with counts,
//! yours outlined; click one to add or take back yours. React, among a message's hover
//! actions, opens a row of quick emoji under it (`reactions/quick.rs`).

#[cfg(test)]
mod keyboard_tests;
mod quick;

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::cache::MessageView;
use yapp_domain::{ChannelId, MessageId, ReactionEmoji};
use yapp_protocol::http::ReactionDto;

use crate::composer::ComposeTarget;
use crate::flags;
use crate::moving_picture::moving_picture;
use crate::shell::Shell;
use crate::small_moves;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::press::pointed_fill;

pub(crate) use quick::{QUICK, QuickReactions};

/// A count's line height, in its text's size: what it rolls by when it changes.
const LINE: f32 = 1.4;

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
                .rounded_full()
                .border_1()
                .bg(c.fill)
                .border_color(if me {
                    c.text
                } else {
                    gpui::transparent_black()
                })
                .text_size(px(t.size.small))
                .cursor_pointer()
                .hover(|s| s.bg(pointed_fill(Some(c.fill), &t)))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.react(channel, message, emoji.clone(), !me, cx)
                }))
                .child(
                    match r.emoji.custom_name().and_then(|n| custom_image(n.as_str())) {
                        Some(path) => {
                            moving_picture("reaction-img", path, |picture| picture.size(px(16.0)))
                                .into_any_element()
                        }
                        None => flags::word(&r.emoji.to_string()).into_any_element(),
                    },
                )
                .child(
                    div()
                        .text_color(if me { c.text } else { c.soft })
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

    /// `.` on `row`: your last reaction, or taken back if it has that from you. The quick
    /// emoji while there's none to repeat, or it's another workspace's own.
    pub(crate) fn react_again(
        &mut self,
        pane: ComposeTarget,
        row: &MessageView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
            _ => self.open_quick_reactions(pane, row.local_id, true, window, cx),
        }
    }

    /// Add (`on`) or take back your reaction: shown at once, and back as it was if the
    /// server refuses, with why under the composer.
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
        let job = (self.rt).spawn(self.client.react(channel, message, &emoji, on));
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
