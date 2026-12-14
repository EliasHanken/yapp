//! Calls in direct conversations (M2a slice 8): the call button in a conversation's
//! header, the incoming-call card, and the record a call leaves in the conversation.
//! The call itself is the voice machinery's: joining a conversation's room starts or
//! answers its call, and the voice bar shows it.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};
use yapp_client_core::cache::{DirectView, MessageView};
use yapp_domain::ChannelId;
use yapp_protocol::http::CallRecordDto;

use crate::form;
use crate::icons::{Icon, icon, icon_button};
use crate::people::conversation_name;
use crate::shell::Shell;
use crate::theme::Theme;

/// What a call record says in the conversation.
pub(crate) fn record_line(call: &CallRecordDto) -> String {
    if call.missed {
        return "Missed call".to_owned();
    }
    let minutes = (call.ended_at - call.started_at).whole_minutes().max(0);
    match (minutes / 60, minutes % 60) {
        (0, 0) => "Call, under a minute".to_owned(),
        (0, m) => format!("Call, {m} min"),
        (h, 0) => format!("Call, {h} h"),
        (h, m) => format!("Call, {h} h {m} min"),
    }
}

/// The incoming-call card's line: who's calling, and whether it's the group.
pub(crate) fn ring_line(from: &str, group: bool) -> String {
    match group {
        true => format!("{from} is calling the group"),
        false => format!("{from} is calling"),
    }
}

/// What a conversation's header offers for its call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallAction {
    /// No call going: start one (it rings the others).
    Start,
    /// A call is going without you: join it.
    Join,
}

/// The header's call action, from whether you're in the conversation's call (`here`) and
/// whether one is going (`going`). In it, the voice bar has the controls instead.
pub(crate) fn call_action(here: bool, going: bool) -> Option<CallAction> {
    match (here, going) {
        (true, _) => None,
        (false, true) => Some(CallAction::Join),
        (false, false) => Some(CallAction::Start),
    }
}

impl Shell {
    /// The direct or group conversation that's open, if one is.
    pub(crate) fn current_direct(&self) -> Option<&DirectView> {
        let id = self.channel?;
        self.directs.iter().find(|d| d.id == id)
    }

    /// The conversation `channel` by its people's names (direct calls), if it's one.
    pub(crate) fn direct_name(&self, channel: ChannelId) -> Option<String> {
        (self.directs.iter().find(|d| d.id == channel)).map(|d| conversation_name(&d.others))
    }

    /// In a conversation's header: start a call, or join the one going.
    pub(crate) fn render_call_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.fixture {
            return None;
        }
        let channel = self.current_direct()?.id;
        let here = self.client.voice_here() == Some(channel);
        let going = !self.client.voice_in(channel).is_empty();
        let t = self.theme;
        let element = match call_action(here, going)? {
            CallAction::Start => icon_button("call-start", Icon::Call, "Start a call", &t)
                .on_click(cx.listener(move |this, _, _, cx| this.join_voice(channel, cx)))
                .into_any_element(),
            CallAction::Join => form::primary_button("call-join", "Join call", true, &t)
                .py(px(4.0))
                .on_click(cx.listener(move |this, _, _, cx| this.join_voice(channel, cx)))
                .into_any_element(),
        };
        Some(element)
    }

    /// Calls ringing you, one card each, over the top right of the window: who's calling,
    /// with Accept (joins the call) and Decline (stops the ring on all your devices).
    pub(crate) fn render_incoming_calls(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let rings = self.client.incoming_calls();
        if rings.is_empty() || self.fixture {
            return None;
        }
        let t = self.theme;
        let c = t.colors;
        let cards = rings.into_iter().map(|ring| {
            let channel = ring.channel;
            let caller = self.client.known_user(ring.from);
            let from = caller
                .as_ref()
                .map(|u| u.display_name.clone())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "Someone".to_owned());
            let direct = self.directs.iter().find(|d| d.id == channel);
            let group = direct.is_some_and(|d| d.others.len() > 1);
            let line = ring_line(&from, group);
            let place = direct
                .filter(|_| group)
                .map(|d| conversation_name(&d.others));
            div()
                .id(SharedString::from(format!("ring-{channel}")))
                .role(Role::Dialog)
                .aria_label(SharedString::from(line.clone()))
                .w(px(300.0))
                .p(Theme::space(3))
                .flex()
                .flex_col()
                .gap(Theme::space(2))
                .bg(c.surface_base)
                .border_1()
                .border_color(c.accent)
                .rounded(px(t.radius.md))
                .shadow_md()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(Theme::space(2))
                        .child(icon(Icon::Call, 16.0, c.accent))
                        .child(
                            div()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_size(px(t.size.small))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .truncate()
                                        .child(line),
                                )
                                .children(place.map(|p| {
                                    div()
                                        .text_size(px(t.size.caption))
                                        .text_color(c.ink_muted)
                                        .truncate()
                                        .child(p)
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .gap(Theme::space(2))
                        .child(
                            // Ids are scoped by the card's own id.
                            form::primary_button("ring-accept", "Accept", true, &t).on_click(
                                cx.listener(move |this, _, _, cx| this.join_voice(channel, cx)),
                            ),
                        )
                        .child(
                            form::secondary_button("ring-decline", "Decline", &t).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    let client = this.client.clone();
                                    this.voice_job(
                                        async move { client.decline_call(channel).await },
                                        cx,
                                    )
                                }),
                            ),
                        ),
                )
        });
        Some(
            div()
                .absolute()
                .top(px(56.0))
                .right(Theme::space(4))
                .flex()
                .flex_col()
                .gap(Theme::space(2))
                .children(cards)
                .into_any_element(),
        )
    }

    /// A call's record in the conversation: a quiet line with when, not a message.
    pub(crate) fn render_call_record(
        &self,
        row: &MessageView,
        call: &CallRecordDto,
        time: SharedString,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let (glyph, tint) = match call.missed {
            true => (Icon::LeaveVoice, c.danger),
            false => (Icon::Call, c.ink_muted),
        };
        let line = record_line(call);
        div()
            .id(SharedString::from(format!("call-record-{}", row.local_id)))
            .aria_label(SharedString::from(format!("{line}, {time}")))
            .px(Theme::space(4))
            .py(Theme::space(1))
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .text_size(px(t.size.small))
            .child(icon(glyph, 14.0, tint))
            .child(div().text_color(tint).child(line))
            .child(
                div()
                    .text_size(px(t.size.caption))
                    .text_color(c.ink_muted)
                    .child(time),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;
    use yapp_protocol::http::CallRecordDto;

    use super::*;

    fn record(minutes: i64, missed: bool) -> CallRecordDto {
        let started_at = datetime!(2026-12-15 10:00:00 UTC);
        CallRecordDto {
            started_at,
            ended_at: started_at + time::Duration::seconds(minutes * 60 + 20),
            missed,
        }
    }

    #[test]
    fn a_call_record_says_how_long_or_that_it_was_missed() {
        assert_eq!(record_line(&record(0, false)), "Call, under a minute");
        assert_eq!(record_line(&record(12, false)), "Call, 12 min");
        assert_eq!(record_line(&record(60, false)), "Call, 1 h");
        assert_eq!(record_line(&record(75, false)), "Call, 1 h 15 min");
        assert_eq!(record_line(&record(3, true)), "Missed call");
    }

    #[test]
    fn a_ring_names_who_is_calling_and_whether_it_is_a_group() {
        assert_eq!(ring_line("Bob", false), "Bob is calling");
        assert_eq!(ring_line("Bob", true), "Bob is calling the group");
    }

    #[test]
    fn the_header_offers_to_start_a_call_or_join_one_going() {
        assert_eq!(call_action(false, false), Some(CallAction::Start));
        assert_eq!(call_action(false, true), Some(CallAction::Join));
        assert_eq!(
            call_action(true, true),
            None,
            "you're in it: the voice bar has it"
        );
    }
}
