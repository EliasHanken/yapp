//! Recordings that end by themselves, and microphones that give nothing.

use yapp_protocol::voice_messages::LONGEST;

use super::super::pretend::Pretend;
use super::*;

/// An Enter meant for Stop must not send what just ended by itself: Play has the keys.
#[gpui::test]
fn one_that_ends_by_itself_isnt_sent_by_the_enter_meant_for_stop(cx: &mut TestAppContext) {
    Pretend::Unplug.in_this_test();
    let mut o = open(cx, true);
    o.record();
    assert_eq!(o.focused().as_deref(), Some("Stop"));
    o.wait_until("its end", |o| o.now() == Now::Ready);
    assert!(o.problem().contains("ended early"), "{}", o.problem());
    assert_eq!(o.focused().as_deref(), Some("Play"));
    o.cx.simulate_keystrokes("enter");
    assert_eq!(o.now(), Now::Ready, "not sent");
}

/// Stopped by you, the text box has the keys, for a caption.
#[gpui::test]
fn after_stopping_you_can_type_its_caption(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.recorded();
    o.cx.simulate_input("a caption");
    assert_eq!(o.typed(), "a caption");
}

#[gpui::test]
fn it_ends_at_five_minutes_and_says_so(cx: &mut TestAppContext) {
    Pretend::Hurried.in_this_test();
    let mut o = open(cx, true);
    o.update(|s, window, cx| s.toggle_voice_message(window, cx));
    o.wait_until("its end", |o| o.now() == Now::Ready);
    assert!(o.problem().contains("at most 5 minutes"), "{}", o.problem());
    let length = o.update(
        |s, _, _| match s.voice_messages.now.as_ref().map(|v| &v.stage) {
            Some(Stage::Ready { recorded, .. }) => recorded.length,
            _ => Duration::ZERO,
        },
    );
    assert!(length <= LONGEST, "{length:?}");
    assert!(length > LONGEST - Duration::from_secs(10), "{length:?}");
}

/// Said to a screen reader too, not only shown.
#[gpui::test]
fn a_silent_microphone_is_said(cx: &mut TestAppContext) {
    Pretend::Silent.in_this_test();
    let mut o = open(cx, true);
    o.record();
    o.wait_until("it's noticed", |o| {
        o.says("No sound came from your microphone")
    });
}
