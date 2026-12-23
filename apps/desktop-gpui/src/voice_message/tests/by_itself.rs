//! Recordings that end by themselves, and microphones that give nothing.

use yapp_protocol::voice_messages::LONGEST;

use super::super::STILL_STUCK;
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
    Pretend::NearlyFull.in_this_test();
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

/// However narrow it is, all of what it says can be read.
#[gpui::test]
fn what_it_says_wraps_inside_its_column(cx: &mut TestAppContext) {
    Pretend::Silent.in_this_test();
    let mut o = open(cx, true);
    (o.cx).simulate_resize(gpui::size(gpui::px(500.0), gpui::px(700.0)));
    in_a_call::join(&mut o);
    o.record();
    let fits = |o: &mut Opened<'_>, lines: [&'static str; 2]| {
        a11y_tree::tree(o.cx);
        let column = o.cx.debug_bounds("voice-status").expect("drawn");
        for line in lines {
            let line_at = o.cx.debug_bounds(line).expect(line);
            assert!(
                line_at.right() <= column.right(),
                "{line}: {line_at:?} in {column:?}"
            );
        }
    };
    fits(&mut o, ["voice-call", "voice-calm"]);
    o.wait_until("it's noticed", |o| {
        o.says("No sound came from your microphone")
    });
    fits(&mut o, ["voice-warning", "voice-call"]);
    let height = |o: &mut Opened<'_>, line| o.cx.debug_bounds(line).expect(line).size.height;
    assert!(height(&mut o, "voice-warning") > height(&mut o, "voice-call"));
}

/// Half a second is short, not nothing: in the composer and in its message.
#[gpui::test]
fn a_very_short_one_is_a_second_long(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let short = std::sync::Arc::new(listening::sound(0.5));
    let here = Timeline::Channel(o.channel);
    o.update(|s, _, cx| s.bring_back_voice_message(here, short, false, cx));
    assert!(o.cx.debug_bounds("time 0:01").is_some());
}

/// Threads that hang can't pile up: while one has the microphone, no other starts.
#[gpui::test]
fn a_microphone_that_is_stuck_isnt_opened_again(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    Pretend::Hanging.in_this_test();
    o.update(|s, window, cx| s.toggle_voice_message(window, cx));
    // Not stopped: that could come before it even begins to open, and then nothing hangs.
    o.wait_until("its end", |o| o.now() == Now::Nothing);
    Pretend::Speech.in_this_test();
    o.update(|s, window, cx| s.toggle_voice_message(window, cx));
    assert_eq!(o.now(), Now::Nothing);
    assert_eq!(o.problem(), STILL_STUCK);
    o.unstick();
    o.recorded();
    // One that closed as it should is in nobody's way.
    o.clear();
    o.recorded();
}
