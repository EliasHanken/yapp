//! The card of a call ringing you turns up unasked: only a press meant for it answers.

use std::time::Duration;

use gpui::{
    App, Bounds, Focusable as _, Global, Modifiers, MouseButton, Pixels, Point, TestAppContext,
};
use time::OffsetDateTime;
use yapp_client_core::IncomingCall;
use yapp_domain::{ChannelId, Role, UserId};

use crate::room_row::tests::asked;
use crate::shell_fixture::{Opened, message, open, person, workspace};

/// The calls declined.
#[derive(Default)]
struct Declined(Vec<ChannelId>);

impl Global for Declined {}

pub(crate) fn declining(channel: ChannelId, cx: &mut App) {
    cx.default_global::<Declined>().0.push(channel);
}

fn declined(o: &mut Opened<'_>) -> Vec<ChannelId> {
    o.cx.update(|_, cx| std::mem::take(&mut cx.default_global::<Declined>().0))
}

/// Looking at general, full of messages, with the keys in the message box.
fn at_general(cx: &mut TestAppContext) -> Opened<'_> {
    let home = workspace("Home", Role::Member, &["general"]);
    let mira = person("Mira");
    let messages = (1..=60)
        .map(|n| message(home.channels[0].id, n, &mira, "hello"))
        .collect();
    let mut o = open(cx, vec![home], messages);
    o.shell(|s, window, cx| {
        s.left_at.details_open = false;
        s.focus_composer(window, cx);
        cx.notify();
    });
    o
}

/// A call that began `secs` in.
fn call(secs: i64) -> IncomingCall {
    IncomingCall {
        channel: ChannelId::new(),
        from: UserId::new(),
        since: OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(secs),
    }
}

/// `calls` ring you now, and no others.
fn ring(o: &mut Opened<'_>, calls: &[IncomingCall]) {
    let calls = calls.to_vec();
    o.shell(|s, _, cx| {
        s.client.pretend_rings(calls);
        cx.notify();
    });
}

fn wait(o: &mut Opened<'_>, ms: u64) {
    o.cx.executor().advance_clock(Duration::from_millis(ms));
    o.cx.run_until_parked();
}

fn button(o: &mut Opened<'_>, what: &str, call: IncomingCall) -> Bounds<Pixels> {
    let selector = format!("ring-{what}-{}", call.channel);
    // `debug_bounds` asks for a name that outlives the test.
    let bounds = o.cx.debug_bounds(selector.clone().leak());
    bounds.unwrap_or_else(|| panic!("{selector} drawn"))
}

fn click(o: &mut Opened<'_>, at: Point<Pixels>) {
    o.cx.simulate_click(at, Modifiers::none());
    o.cx.run_until_parked();
}

/// What was answered and declined since last asked.
fn done(o: &mut Opened<'_>) -> (Vec<ChannelId>, Vec<ChannelId>) {
    let joined = asked(o).into_iter().map(|(channel, _)| channel).collect();
    (joined, declined(o))
}

#[gpui::test]
fn a_press_as_the_card_appears_does_nothing(cx: &mut TestAppContext) {
    let mut o = at_general(cx);
    let bob = call(1);
    ring(&mut o, &[bob]);
    let accept = button(&mut o, "accept", bob).center();
    let decline = button(&mut o, "decline", bob).center();
    for at in [accept, decline] {
        wait(&mut o, 100);
        click(&mut o, at);
        assert_eq!(done(&mut o), (vec![], vec![]));
    }
    wait(&mut o, 400);
    click(&mut o, accept);
    assert_eq!(done(&mut o), (vec![bob.channel], vec![]));
    wait(&mut o, 400);
    click(&mut o, decline);
    assert_eq!(done(&mut o), (vec![], vec![bob.channel]));
}

#[gpui::test]
fn the_card_keeps_presses_from_whats_under_it(cx: &mut TestAppContext) {
    let mut o = at_general(cx);
    let bob = call(1);
    ring(&mut o, &[bob]);
    let at = button(&mut o, "accept", bob).center();
    let menu_opens = |o: &mut Opened<'_>| {
        o.cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        o.cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
        o.cx.run_until_parked();
        o.shell(|s, _, _| s.row_menu.target().is_some())
    };
    assert!(!menu_opens(&mut o), "the message under the card");
    ring(&mut o, &[]);
    assert!(menu_opens(&mut o), "there is one there");
}

#[gpui::test]
fn a_card_that_moves_starts_over(cx: &mut TestAppContext) {
    let mut o = at_general(cx);
    let (bob, ida) = (call(1), call(2));
    ring(&mut o, &[bob, ida]);
    wait(&mut o, 900);
    let was = button(&mut o, "accept", bob);
    // Bob gives up, and Ida's card takes the place of theirs.
    ring(&mut o, &[ida]);
    assert_eq!(button(&mut o, "accept", ida), was);
    click(&mut o, was.center());
    let decline = button(&mut o, "decline", ida).center();
    click(&mut o, decline);
    assert_eq!(done(&mut o), (vec![], vec![]));
    wait(&mut o, 400);
    click(&mut o, was.center());
    assert_eq!(done(&mut o), (vec![ida.channel], vec![]));
}

#[gpui::test]
fn another_call_in_the_same_place_is_a_new_one(cx: &mut TestAppContext) {
    let mut o = at_general(cx);
    let first = call(1);
    ring(&mut o, &[first]);
    wait(&mut o, 900);
    let again = IncomingCall {
        channel: first.channel,
        ..call(60)
    };
    ring(&mut o, &[again]);
    let accept = button(&mut o, "accept", again).center();
    click(&mut o, accept);
    assert_eq!(done(&mut o), (vec![], vec![]));
}

#[gpui::test]
fn a_card_a_dialog_covered_has_only_just_turned_up(cx: &mut TestAppContext) {
    let mut o = at_general(cx);
    let bob = call(1);
    o.shell(|s, window, cx| s.toggle_settings(window, cx));
    ring(&mut o, &[bob]);
    wait(&mut o, 900);
    o.shell(|s, window, cx| s.close_modal(window, cx));
    let accept = button(&mut o, "accept", bob).center();
    click(&mut o, accept);
    assert_eq!(done(&mut o), (vec![], vec![]));
    wait(&mut o, 400);
    click(&mut o, accept);
    assert_eq!(done(&mut o), (vec![bob.channel], vec![]));
}

fn writing(o: &mut Opened<'_>) -> bool {
    o.shell(|s, window, cx| s.composer.input.focus_handle(cx).is_focused(window))
}

#[gpui::test]
fn the_keys_stay_in_the_message_box_when_a_call_rings(cx: &mut TestAppContext) {
    let mut o = at_general(cx);
    o.cx.simulate_input("on my");
    ring(&mut o, &[call(1)]);
    assert!(writing(&mut o));
    o.press("space");
    o.press("enter");
    assert_eq!(done(&mut o), (vec![], vec![]));
    assert!(writing(&mut o));
}

#[gpui::test]
fn from_the_keyboard_a_call_is_answered_at_once(cx: &mut TestAppContext) {
    let mut o = at_general(cx);
    let bob = call(1);
    ring(&mut o, &[bob]);
    o.tab_to("Accept");
    o.press("enter");
    assert_eq!(done(&mut o), (vec![bob.channel], vec![]));
}

#[gpui::test]
fn the_keys_dont_pass_from_a_call_that_ended_to_the_next(cx: &mut TestAppContext) {
    let mut o = at_general(cx);
    let (bob, ida) = (call(1), call(2));
    ring(&mut o, &[bob]);
    o.tab_to("Accept");
    ring(&mut o, &[ida]);
    o.press("enter");
    o.press("space");
    assert_eq!(done(&mut o), (vec![], vec![]));
    assert!(!writing(&mut o), "nor is what's written there sent");
}
