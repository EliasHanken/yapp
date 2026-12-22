//! The first time, the system asks the person about the microphone: nothing is recorded, no
//! call goes quiet and no time runs until they answer.

use gpui::{Modifiers, MouseButton, TestAppContext};
use yapp_client_core::call::CallQuiet;

use super::super::pretend::{Pretend, answer};
use super::super::{PRESS_AGAIN, streams};
use super::in_a_call::join;
use super::*;

/// The system's question is there, on a server with voice messages.
fn asked(cx: &mut TestAppContext) -> Opened<'_> {
    let mut o = open(cx, true);
    Pretend::Asks.in_this_test();
    o.cx.simulate_keystrokes("cmd-shift-r");
    assert_eq!(o.now(), Now::Asking);
    o
}

/// Longer than any limit there is on a microphone that doesn't start.
fn a_while(o: &mut Opened<'_>) {
    for _ in 0..200 {
        o.cx.executor().advance_clock(TICK);
        o.cx.run_until_parked();
    }
    std::thread::sleep(Duration::from_millis(50));
}

fn no() -> &'static str {
    streams::denied(std::env::consts::OS)
}

#[gpui::test]
fn it_waits_for_the_answer_however_long_that_takes_and_then_records(cx: &mut TestAppContext) {
    let mut o = asked(cx);
    join(&mut o);
    a_while(&mut o);
    assert_eq!(o.now(), Now::Asking);
    assert_eq!(o.problem(), "");
    assert_eq!(o.client.call_quiet(), None, "the call goes on");
    assert!(o.client.mic_open());
    assert!(o.says("Allow the microphone to record"));
    assert!(!o.says("The call"));
    answer(true);
    o.wait_until("the recording", |o| {
        let quiet = o.client.call_quiet();
        let now = o.now();
        assert_eq!(now == Now::Recording, quiet == Some(CallQuiet::Everything));
        now == Now::Recording
    });
    assert_eq!(o.focused().as_deref(), Some("Stop"));
    o.wait_until("some sound", |o| !o.length().is_zero());
    // Asked once only.
    o.clear();
    o.record();
}

#[gpui::test]
fn a_no_is_said_with_where_to_change_it(cx: &mut TestAppContext) {
    let mut o = asked(cx);
    join(&mut o);
    a_while(&mut o);
    answer(false);
    o.wait_until("the end", |o| o.now() == Now::Nothing);
    assert_eq!(o.problem(), no());
    assert_eq!(o.client.call_quiet(), None);
    assert!(o.client.mic_open());
    // And at once from then on.
    o.update(|s, _, _| s.drop_problem_in(ComposeTarget::Channel));
    o.cx.simulate_keystrokes("cmd-shift-r");
    assert_eq!((o.now(), o.problem().as_str()), (Now::Nothing, no()));
    assert_eq!(o.client.call_quiet(), None);
}

/// Allowing it takes the mouse, so whoever held the button had to let it go.
#[gpui::test]
fn a_button_let_go_meanwhile_is_to_be_pressed_again(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    join(&mut o);
    Pretend::Asks.in_this_test();
    let at =
        o.cx.debug_bounds("composer-voice")
            .expect("the button")
            .center();
    o.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    assert_eq!(o.now(), Now::Asking);
    a_while(&mut o);
    o.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    a_while(&mut o);
    assert_eq!(o.now(), Now::Asking, "letting go is no answer");
    answer(true);
    o.wait_until("the end", |o| {
        assert_ne!(o.now(), Now::Recording, "nobody holds it");
        assert_eq!(o.client.call_quiet(), None);
        o.now() == Now::Nothing
    });
    assert_eq!(o.problem(), PRESS_AGAIN);
    o.record();
}

/// Held all along, as when the answer comes from the keyboard: letting go ends it.
#[gpui::test]
fn a_button_held_all_along_records_until_it_is_let_go(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    Pretend::Asks.in_this_test();
    let pressed = Instant::now();
    o.update(|s, window, cx| {
        s.record_voice_message(ComposeTarget::Channel, Some(pressed), window, cx)
    });
    a_while(&mut o);
    answer(true);
    o.wait_until("some sound", |o| !o.length().is_zero());
    o.update(|s, _, cx| s.voice_button_let_go(pressed + HELD, cx));
    o.wait_until("the recording", |o| o.now() == Now::Ready);
}

/// Whatever they answer later, nothing records.
#[gpui::test]
fn stop_escape_and_delete_end_the_wait(cx: &mut TestAppContext) {
    let mut o = asked(cx);
    type Way = fn(&mut Opened<'_>);
    let ways: [(&str, Way); 4] = [
        ("Stop", |o| {
            o.cx.simulate_keystrokes("enter");
            let keystroke = gpui::Keystroke::parse("enter").expect("a key");
            o.cx.simulate_event(gpui::KeyUpEvent { keystroke });
        }),
        ("Escape", |o| o.cx.simulate_keystrokes("escape")),
        ("Delete", |o| {
            o.update(|s, window, cx| s.delete_voice_message(window, cx))
        }),
        ("the shortcut", |o| o.cx.simulate_keystrokes("cmd-shift-r")),
    ];
    for (way, end) in ways {
        end(&mut o);
        o.cx.executor().advance_clock(TICK);
        o.cx.run_until_parked();
        assert_eq!(o.now(), Now::Nothing, "{way}");
        assert_eq!(o.problem(), "", "{way}");
        assert_eq!(o.focused().as_deref(), Some("Message #general"), "{way}");
        o.cx.simulate_keystrokes("cmd-shift-r");
        assert_eq!(o.now(), Now::Asking, "{way}");
    }
    o.update(|s, _, cx| s.stop_voice_message(cx));
    answer(true);
    a_while(&mut o);
    assert_eq!(o.now(), Now::Nothing);
}

/// What nobody can see doesn't begin to record.
#[gpui::test]
fn out_of_sight_it_isnt_waited_for(cx: &mut TestAppContext) {
    let mut o = asked(cx);
    let elsewhere = o.elsewhere;
    o.update(|s, _, cx| s.select_channel(elsewhere, cx));
    answer(true);
    a_while(&mut o);
    assert_eq!(o.now(), Now::Nothing);
    assert!(!o.update(|s, _, _| s.voice_messages.is_unsent()));
}
