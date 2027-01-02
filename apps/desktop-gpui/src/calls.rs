//! Calls in direct conversations (M2a slice 8): the call button in a conversation's
//! header, the incoming-call card, and the record a call leaves in the conversation.
//! The call itself is the voice machinery's: joining a conversation's room starts or
//! answers its call, and the voice bar shows it.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};
use std::time::Instant;

use yapp_client_core::cache::{DirectView, MessageView};
use yapp_client_core::{ClientError, ClientHandle, ConnectionState, IncomingCall};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::{CallRecordDto, UserDto};

use crate::blocking::shown_name;
use crate::escape::Layer;
use crate::icons::{Icon, icon};
use crate::notice::UNDER_HEADER;
use crate::people::conversation_name;
use crate::shell::Shell;
use crate::stage::RING_FOR;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::icon_button::icon_button;
use crate::ui::steady::Steady;

#[cfg(test)]
pub(crate) mod ringing_tests;

/// What a call record says in the conversation; `mine` when you started the call (a
/// call nobody answered wasn't missed by its caller).
pub(crate) fn record_line(call: &CallRecordDto, mine: bool) -> String {
    match (call.missed, mine) {
        (true, true) => return "No answer".to_owned(),
        (true, false) => return "Missed call".to_owned(),
        (false, _) => {}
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

/// How a person is named in a call: their display name, else their username, else
/// "Someone" (not known here yet).
pub(crate) fn person_name(user: Option<&UserDto>) -> String {
    let Some(user) = user else {
        return "Someone".to_owned();
    };
    [&user.display_name, &user.username]
        .into_iter()
        .map(|n| n.trim())
        .find(|n| !n.is_empty())
        .unwrap_or("Someone")
        .to_owned()
}

/// A ring card's accept button: it says when accepting moves you out of the call you're
/// in (`mine`, where your seat is).
pub(crate) fn accept_label(channel: ChannelId, mine: Option<ChannelId>) -> &'static str {
    match mine {
        Some(other) if other != channel => "Switch call",
        _ => "Accept",
    }
}

/// Who's already in a group's call, under its ring; `None` while only the caller is
/// (the ring names them).
pub(crate) fn in_call_line(names: &[String]) -> Option<String> {
    match names {
        [] | [_] => None,
        _ => Some(format!("{} are in the call", name_list(names))),
    }
}

/// Who declined the call you're in, quietly on its stage; `None` while nobody has.
pub(crate) fn declined_line(names: &[String]) -> Option<String> {
    match names {
        [] => None,
        _ => Some(format!("{} declined", name_list(names))),
    }
}

/// People in a line: "Bob", "Bob and Dan", "Bob, Dan and Eve", "Bob, Dan and 3 others".
fn name_list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [a] => a.clone(),
        [a, b] => format!("{a} and {b}"),
        [a, b, c] => format!("{a}, {b} and {c}"),
        [a, b, rest @ ..] => format!("{a}, {b} and {} others", rest.len()),
    }
}

/// Whether a conversation's header offers to start a call: only when none is going and
/// you aren't in one there. Otherwise the stage has Join, or the call's controls.
pub(crate) fn offers_start(here: bool, going: bool) -> bool {
    !here && !going
}

/// Whether you may call `user`, as far as this app knows: someone else, not an app, and not
/// someone you blocked. If they blocked you the server refuses, and that is said.
fn may_call(client: &ClientHandle, user: &UserDto) -> bool {
    user.id != client.user_id() && !user.bot && !client.is_blocked(user.id)
}

/// Whether to offer calling `user`, wherever that is: their menu, their card, and the header
/// of your messages with them (which has its own word for a call that's going on). Not in a
/// call with just them already.
pub(crate) fn offers_call(client: &ClientHandle, user: &UserDto) -> bool {
    client.connection() == ConnectionState::Online
        && may_call(client, user)
        && !in_call_with_just(client, user.id)
}

/// Whether you're in a call with `user` and nobody else, or calling them.
fn in_call_with_just(client: &ClientHandle, user: UserId) -> bool {
    let Some(mine) = client.my_voice_channel() else {
        return false;
    };
    let seats = client.voice_in(mine).into_iter().map(|seat| seat.user_id);
    let others: Vec<_> = seats.filter(|id| *id != client.user_id()).collect();
    if !others.is_empty() {
        return others == [user];
    }
    let directs = client.directs().unwrap_or_default();
    let ours = directs.iter().find(|direct| direct.id == mine);
    ours.is_some_and(|direct| matches!(direct.others.as_slice(), [other] if other.id == user))
}

/// Why a call to `name`, one person, was refused with `e`, if it's a refusal and not
/// something that went wrong: a block, or who may write to them.
fn refused(name: &str, e: &ClientError) -> Option<String> {
    let forbidden = matches!(e, ClientError::Forbidden);
    forbidden.then(|| format!("{name} isn't taking calls from you."))
}

/// How long the buttons of a ringing call's card have been where they are: a card turns
/// up unasked, and a press on its way to something else mustn't answer or hang up.
#[derive(Clone)]
pub(crate) struct RingCard {
    call: IncomingCall,
    accept: Steady,
    decline: Steady,
}

impl RingCard {
    fn new(call: IncomingCall) -> Self {
        RingCard {
            call,
            accept: Steady::default(),
            decline: Steady::default(),
        }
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

    /// The conversation on screen, if a call can be started there: none is going, and you may
    /// call them.
    fn call_to_start(&self) -> Option<ChannelId> {
        if self.fixture {
            return None;
        }
        let channel = self.current_direct()?.id;
        if (self.one_to_one()).is_some_and(|other| !may_call(&self.client, other)) {
            return None;
        }
        let here = self.client.voice_here() == Some(channel);
        let going = !self.client.voice_in(channel).is_empty();
        offers_start(here, going).then_some(channel)
    }

    pub(crate) fn offers_call_here(&self) -> bool {
        self.call_to_start().is_some()
    }

    /// What the button that starts a call says. One here moves you out of a call you're in
    /// elsewhere.
    pub(crate) fn call_words(&self) -> &'static str {
        match self.client.my_voice_channel() {
            Some(_) => "Leave your call and start one here",
            None => "Start a call",
        }
    }

    /// In a conversation's header with no call going: start one (it rings the others).
    pub(crate) fn render_call_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let channel = self.call_to_start()?;
        Some(
            icon_button("call-start", Icon::Call, self.call_words(), &self.theme)
                .on_click(cx.listener(move |this, _, _, cx| this.place_call(channel, cx)))
                .into_any_element(),
        )
    }

    /// Start the call in the conversation `channel`, which rings the others, or join it
    /// if one is going. The stage counts the ring from a call you start.
    pub(crate) fn place_call(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        if self.client.voice_in(channel).is_empty() {
            self.ring_clock.started(channel, Instant::now());
            // Redraw when it rings out, so its tiles say No answer.
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(RING_FOR).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
        #[cfg(test)]
        crate::room_row::tests::asked_to_join(channel, false, cx);
        let client = self.client.clone();
        let job = async move { client.join_voice(channel).await };
        let failed = move |this: &mut Self, e: &ClientError, cx: &mut Context<Self>| {
            let conversation = this.directs.iter().find(|d| d.id == channel);
            let others = conversation.map_or(&[][..], |d| d.others.as_slice());
            this.call_failed(&conversation_name(others), others.len() == 1, e, cx)
        };
        self.voice_job_or(job, failed, cx);
    }

    /// Open the one-to-one conversation with `user` (starting it if there is none) and
    /// start a call in it, which rings them.
    pub(crate) fn call_person(&mut self, user: &UserDto, cx: &mut Context<Self>) {
        let (client, id) = (self.client.clone(), user.id);
        let name = shown_name(user).to_owned();
        let press = client.pressed_to_join();
        let job = (self.rt).spawn(async move { client.open_direct(&[id]).await });
        cx.spawn(async move |this, cx| {
            let opened = job.await;
            let _ = this.update(cx, |this, cx| {
                match opened {
                    Ok(Ok(channel)) => {
                        this.reload_workspaces();
                        this.select_channel(channel, cx);
                        // Not if you've gone to a call on another server meanwhile.
                        if this.client.still_to_join(press) {
                            this.place_call(channel, cx);
                        }
                    }
                    Ok(Err(e)) => this.call_failed(&name, true, &e, cx),
                    Err(e) => this.show_problem(format!("Couldn't start the call: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The call to `name` (`one` person, or several) didn't happen: say why.
    fn call_failed(&mut self, name: &str, one: bool, e: &ClientError, cx: &mut Context<Self>) {
        match refused(name, e).filter(|_| one) {
            Some(why) => self.show_problem(why),
            None => self.show_failure(Some(&format!("Couldn't call {name}")), e, cx),
        }
    }

    /// Calls ringing you, one card each, over the top right of the window: who's calling,
    /// with Accept (joins the call) and Decline (stops the ring on all your devices). It
    /// leaves the keys where they are: Tab reaches it, and Enter in the message box
    /// still sends.
    pub(crate) fn render_incoming_calls(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let known = std::mem::take(&mut self.ring_cards);
        if self.fixture {
            return None;
        }
        // A card keeps its time for as long as its call rings.
        let kept = |call| known.iter().find(|card| card.call == call).cloned();
        self.ring_cards = (self.client.incoming_calls().into_iter())
            .map(|call| kept(call).unwrap_or_else(|| RingCard::new(call)))
            .collect();
        if self.ring_cards.is_empty() {
            return None;
        }
        // Under a dialog it isn't seen, but for a large one: it turns up when that closes.
        let covered = (self.has_modal() && !self.cards_lie_over_the_dialog())
            || [Layer::Confirm, Layer::ImageViewer]
                .into_iter()
                .any(|layer| self.is_open(layer, cx));
        let t = self.theme;
        let c = t.colors;
        let watched = |steady: &Steady, button| {
            if covered {
                steady.gone();
                return button;
            }
            steady.watch(button)
        };
        let cards = self.ring_cards.iter().map(|card| {
            let ring = card.call;
            let channel = ring.channel;
            let from = person_name(self.client.known_user(ring.from).as_ref());
            let direct = self.directs.iter().find(|d| d.id == channel);
            let group = direct.is_some_and(|d| d.others.len() > 1);
            let line = ring_line(&from, group);
            // In a group: who's already in the call, else whose group it is.
            let in_call: Vec<String> = self
                .client
                .voice_in(channel)
                .iter()
                .map(|v| person_name(self.client.known_user(v.user_id).as_ref()))
                .collect();
            let accept = accept_label(channel, self.client.my_voice_channel());
            // Ids are scoped by the card's own id.
            let accept = button::primary_button("ring-accept", accept, true, &t)
                .debug_selector(move || format!("ring-accept-{channel}"))
                .on_click(cx.listener({
                    let steady = card.accept.clone();
                    move |this, click, _, cx| {
                        cx.stop_propagation();
                        if steady.meant(click) {
                            this.join_voice(channel, cx)
                        }
                    }
                }));
            let decline = button::secondary_button("ring-decline", "Decline", &t)
                .debug_selector(move || format!("ring-decline-{channel}"))
                .on_click(cx.listener({
                    let steady = card.decline.clone();
                    move |this, click, _, cx| {
                        cx.stop_propagation();
                        if steady.meant(click) {
                            this.decline_call(channel, cx)
                        }
                    }
                }));
            let place = direct
                .filter(|_| group)
                .map(|d| in_call_line(&in_call).unwrap_or_else(|| conversation_name(&d.others)));
            div()
                .id(SharedString::from(format!("ring-{channel}")))
                .debug_selector(|| "ring-card".into())
                .role(Role::Dialog)
                .aria_label(SharedString::from(line.clone()))
                .w(px(300.0))
                .p(Theme::space(3))
                .flex()
                .flex_col()
                .gap(Theme::space(2))
                .bg(c.panel)
                .border_1()
                .border_color(c.edge_focus)
                .rounded(px(t.radius.md))
                .shadow_md()
                // Presses stop at the card, not at the messages under it.
                .occlude()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(Theme::space(2))
                        .child(icon(Icon::Call, 16.0, c.success))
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
                                        .text_color(c.muted)
                                        .truncate()
                                        .child(p)
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .gap(Theme::space(2))
                        .child(watched(&card.accept, accept))
                        .child(watched(&card.decline, decline)),
                )
        });
        // The buttons of something large are in a row of their own under the header.
        let under_header = match self.watching_large() && !self.picture_alone() {
            true => UNDER_HEADER,
            false => 12.0,
        };
        let cards = div()
            .track_focus(&self.cards.rings)
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .children(cards);
        Some(
            self.floats_under_bars(t.layout.header_height + under_header, cards)
                .right(Theme::space(4))
                .into_any_element(),
        )
    }

    /// Stop the call in `channel` ringing you, on all your devices.
    fn decline_call(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        #[cfg(test)]
        ringing_tests::declining(channel, cx);
        let client = self.client.clone();
        self.voice_job(async move { client.decline_call(channel).await }, cx);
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
        let mine = row.author.id == self.client.user_id();
        let (glyph, tint) = match (call.missed, mine) {
            (true, false) => (Icon::LeaveVoice, c.danger),
            (true, true) => (Icon::LeaveVoice, c.muted),
            (false, _) => (Icon::Call, c.muted),
        };
        let line = record_line(call, mine);
        div()
            .id(SharedString::from(format!("call-record-{}", row.local_id)))
            .role(Role::ListItem)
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
                    .text_color(c.muted)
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
        assert_eq!(
            record_line(&record(0, false), false),
            "Call, under a minute"
        );
        assert_eq!(record_line(&record(12, false), false), "Call, 12 min");
        assert_eq!(record_line(&record(60, false), true), "Call, 1 h");
        assert_eq!(record_line(&record(75, false), false), "Call, 1 h 15 min");
        assert_eq!(record_line(&record(3, true), false), "Missed call");
        assert_eq!(
            record_line(&record(3, true), true),
            "No answer",
            "the caller didn't miss it"
        );
    }

    #[test]
    fn a_ring_names_who_is_calling_and_whether_it_is_a_group() {
        assert_eq!(ring_line("Bob", false), "Bob is calling");
        assert_eq!(ring_line("Bob", true), "Bob is calling the group");
    }

    #[test]
    fn a_group_ring_says_who_is_already_in_the_call() {
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            in_call_line(&names(&["Bob"])),
            None,
            "the ring already names them"
        );
        assert_eq!(
            in_call_line(&names(&["Bob", "Dan"])).as_deref(),
            Some("Bob and Dan are in the call")
        );
        assert_eq!(
            in_call_line(&names(&["Bob", "Dan", "Eve"])).as_deref(),
            Some("Bob, Dan and Eve are in the call")
        );
        assert_eq!(
            in_call_line(&names(&["Bob", "Dan", "Eve", "Fay", "Gus"])).as_deref(),
            Some("Bob, Dan and 3 others are in the call")
        );
    }

    #[test]
    fn the_call_says_who_declined() {
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(declined_line(&[]), None, "nobody declined");
        assert_eq!(
            declined_line(&names(&["Bob"])).as_deref(),
            Some("Bob declined")
        );
        assert_eq!(
            declined_line(&names(&["Bob", "Carol"])).as_deref(),
            Some("Bob and Carol declined")
        );
        assert_eq!(
            declined_line(&names(&["Bob", "Carol", "Dan"])).as_deref(),
            Some("Bob, Carol and Dan declined")
        );
        assert_eq!(
            declined_line(&names(&["Bob", "Carol", "Dan", "Eve"])).as_deref(),
            Some("Bob, Carol and 2 others declined")
        );
    }

    #[test]
    fn accepting_says_when_it_moves_you_out_of_another_call() {
        let this = ChannelId::new();
        assert_eq!(accept_label(this, None), "Accept");
        assert_eq!(accept_label(this, Some(ChannelId::new())), "Switch call");
    }

    #[test]
    fn names_fall_back_to_the_username_then_someone() {
        let user = |name: &str, display: &str| UserDto {
            id: yapp_domain::UserId::new(),
            username: name.into(),
            display_name: display.into(),
            avatar: None,
            bot: false,
        };
        assert_eq!(person_name(Some(&user("bob", "Bob"))), "Bob");
        assert_eq!(person_name(Some(&user("bob", " "))), "bob");
        assert_eq!(person_name(Some(&user("", ""))), "Someone");
        assert_eq!(person_name(None), "Someone");
    }

    #[test]
    fn a_refused_call_says_whose_doing_it_is_and_another_failure_doesnt() {
        assert_eq!(
            refused("Kim", &ClientError::Forbidden).as_deref(),
            Some("Kim isn't taking calls from you.")
        );
        assert_eq!(refused("Kim", &ClientError::NotFound), None);
    }

    #[test]
    fn the_header_starts_a_call_only_when_none_is_going() {
        assert!(offers_start(false, false));
        assert!(
            !offers_start(false, true),
            "one is going: the stage has Join"
        );
        assert!(
            !offers_start(true, true),
            "you're in it: the stage has its controls"
        );
    }
}
