//! Reactions on messages (M1.5 slice 1). Under a message, its reactions with counts,
//! yours outlined; click one to add or take back yours. React, among a message's hover
//! actions, opens a row of quick emoji under it (`reactions/quick.rs`).

#[cfg(test)]
mod keyboard_tests;
mod quick;
#[cfg(test)]
mod waiting_tests;

use std::time::Duration;

use gpui::{
    AnimationExt as _, AnyElement, Context, Div, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::cache::MessageView;
use yapp_domain::{ChannelId, MessageId, ReactionEmoji};
use yapp_protocol::http::ReactionDto;

use crate::composer::ComposeTarget;
use crate::flags;
use crate::icons::{Icon, icon};
use crate::message_list::now_ms;
use crate::motion::{self, COLOUR};
use crate::moving_picture::moving_picture;
use crate::shell::Shell;
use crate::small_moves::{
    self,
    reacted::{Roll, Strip},
};
use crate::still_sending::GRACE_MS;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::press::pointed_fill;

pub(crate) use quick::{QUICK, QuickReactions};

/// A count's line height, in its text's size: what it rolls by when it changes.
const LINE: f32 = 1.4;

/// How a reaction is read out: "👍 2, including you". Yours may still wait for the server.
pub(crate) fn describe(r: &ReactionDto, waits: bool) -> String {
    let people = match r.count {
        1 => "1 person".to_owned(),
        n => format!("{n} people"),
    };
    let you = if r.me { ", including you" } else { "" };
    let waits = if waits { ", waiting to be sent" } else { "" };
    format!("{} by {people}{you}{waits}", r.emoji)
}

/// What you read when the server refuses a reaction that had waited for a connection: added
/// (`on`) or taken back.
pub(crate) fn refused(emoji: &ReactionEmoji, on: bool, why: &str) -> String {
    match on {
        true => format!("Your {emoji} wasn't added: {why}"),
        false => format!("Your {emoji} wasn't taken back: {why}"),
    }
}

/// Whether your change to `emoji` on `row` has waited for so long that it shows, as a message
/// that's on its way does.
fn waits(row: &MessageView, emoji: &ReactionEmoji) -> bool {
    let mut waiting = row.reactions_wait.iter();
    waiting.any(|(on, since)| on == emoji && now_ms().saturating_sub(*since) >= GRACE_MS)
}

impl Shell {
    /// Whether `row` can take reactions: on the server, with text or files to react to.
    pub(crate) fn can_react(row: &MessageView) -> bool {
        row.id.is_some() && row.state == yapp_client_core::cache::DeliveryState::Sent
    }

    /// The reactions under `row`, if it has any, or had until just now, and the quick emoji
    /// while they're open there. Of a `collapsed` one only those.
    pub(crate) fn render_reactions(
        &self,
        pane: ComposeTarget,
        row: &MessageView,
        collapsed: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (channel, message, local_id) = (self.channel?, row.id?, row.local_id);
        let now = small_moves::time();
        let moves = (self.moves_in(pane).filter(|_| !collapsed)).map(|moves| &moves.reactions);
        let reactions = if collapsed {
            &[][..]
        } else {
            &row.reactions[..]
        };
        let (t, c) = (self.theme, self.theme.colors);
        let mut strip = Strip::new(format!("reactions-{local_id}"), Theme::space(1));
        for (i, r) in reactions.iter().enumerate() {
            let (emoji, me) = (r.emoji.clone(), r.me);
            let waits = waits(row, &emoji);
            let roll = moves.and_then(|m| m.roll(local_id, &emoji, now));
            let chip = self
                .reaction_face(r, roll)
                .children(waits.then(|| {
                    let clock = icon(Icon::Pending, 12.0, c.muted);
                    div()
                        .child(clock)
                        .debug_selector(move || format!("reaction-waits-{i}"))
                }))
                .id(SharedString::from(format!("reaction-{local_id}-{emoji}")))
                .debug_selector(move || format!("reaction-{i}"))
                .role(Role::Button)
                .aria_label(SharedString::from(describe(r, waits)))
                .aria_selected(me)
                .map(reachable)
                .cursor_pointer()
                .hover(|s| s.bg(pointed_fill(Some(c.fill), &t)))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .on_click(cx.listener({
                    let emoji = emoji.clone();
                    move |this, _, _, cx| this.react(channel, message, emoji.clone(), !me, cx)
                }))
                .with_spring("yours", COLOUR.to(me), move |chip, at| {
                    let none = gpui::transparent_black();
                    chip.border_color(motion::mix(none, c.text, at.0))
                        .text_color(motion::mix(c.soft, c.text, at.0))
                });
            let is_new = moves.is_some_and(|m| m.came(local_id, &emoji, now));
            strip.chip(emoji, chip.into_any_element(), is_new);
        }
        for r in moves.into_iter().flat_map(|m| m.gone(local_id, now)) {
            let ink = if r.me { c.text } else { c.soft };
            let chip = self.reaction_face(r, None).text_color(ink);
            let chip = chip.when(r.me, |chip| chip.border_color(c.text));
            strip.gone(r.emoji.clone(), chip.into_any_element());
        }
        let quick = self.render_quick_reactions(pane, row, window, cx);
        strip.under = quick.map(|quick| quick.into_any_element());
        let closes = self.quick_reactions.just_closed(pane, local_id);
        (closes || !strip.is_empty()).then(|| strip.into_any_element())
    }

    /// The emoji and how many, without what shows whether it's yours.
    fn reaction_face(&self, r: &ReactionDto, roll: Option<Roll>) -> Div {
        let (t, c) = (self.theme, self.theme.colors);
        let line = px(t.size.small * LINE);
        let custom = (r.emoji.custom_name())
            .and_then(|name| self.emoji_here().and_then(|set| set.image(name.as_str())));
        let emoji = match custom {
            Some(path) => moving_picture("reaction-img", path, |picture| picture.size(px(16.0)))
                .into_any_element(),
            None => flags::word(&r.emoji.to_string()).into_any_element(),
        };
        let count = match roll {
            Some(roll) => roll.render(line),
            None => r.count.to_string().into_any_element(),
        };
        div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .px(Theme::space(2))
            .py(px(1.0))
            .rounded_full()
            .border_1()
            .border_color(gpui::transparent_black())
            .bg(c.fill)
            .text_size(px(t.size.small))
            .child(emoji)
            .child(div().line_height(line).child(count))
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

    /// Add (`on`) or take back your reaction: shown at once, kept until there's a connection,
    /// and back as it was if the server refuses, with why under the composer.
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
        // Drawn once more when it has waited for long enough to show that.
        cx.spawn(async move |this, cx| {
            let grace = Duration::from_millis(GRACE_MS as u64 + 20);
            cx.background_executor().timer(grace).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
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
        assert_eq!(describe(&r(1, false), false), "👍 by 1 person");
        let yours = "👍 by 3 people, including you";
        assert_eq!(describe(&r(3, true), false), yours);
        let waits = describe(&r(3, true), true);
        assert_eq!(waits, format!("{yours}, waiting to be sent"));
    }
}
