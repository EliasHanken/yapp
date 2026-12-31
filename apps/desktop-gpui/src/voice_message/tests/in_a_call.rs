//! What a call you're in hears and plays meanwhile. What the call does with it is
//! client-core's to test (`a_call_kept_quiet_is_quiet_whatever_you_press_and_then_as_you_chose`).

use yapp_client_core::VoiceChoice;
use yapp_client_core::call::CallQuiet;
use yapp_protocol::http::VoiceStateDto;

use super::super::pretend::Pretend;
use super::super::{DIDNT_CLOSE, LAST_SOUND};
use super::*;

/// You, in a call.
pub(crate) fn join(o: &mut Opened<'_>) {
    let room = ChannelId::new();
    let you = VoiceStateDto {
        user_id: o.client.user_id(),
        channel_id: room,
        self_mute: false,
        self_deaf: false,
        sharing: None,
        camera: false,
        muted_by_staff: false,
        terminal: None,
        aside: None,
        second_share: None,
        asking: None,
    };
    o.client.pretend_in_voice(room, vec![you]);
}

#[gpui::test]
fn it_hears_neither_and_is_silent_while_you_record(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    join(&mut o);
    assert_eq!(o.client.call_quiet(), None);
    o.update(|s, window, cx| s.toggle_voice_message(window, cx));
    assert_eq!(
        o.client.call_quiet(),
        Some(CallQuiet::Everything),
        "at once"
    );
    assert!(o.says("The call can't hear you, and is silent, while you record"));
    o.wait_until("some sound", |o| !o.length().is_zero());
    o.update(|s, _, cx| s.stop_voice_message(cx));
    o.wait_until("the recording", |o| {
        let quiet = o.client.call_quiet();
        let now = o.now();
        assert!(now == Now::Ready || quiet == Some(CallQuiet::Everything));
        now == Now::Ready
    });
    assert_eq!(o.client.call_quiet(), None, "back as it was");

    o.update(|s, window, cx| s.play_voice_message(window, cx));
    assert_eq!(o.client.call_quiet(), Some(CallQuiet::Microphone));
    assert!(o.says("The call can't hear you while you listen"));
    // Its last sound is in the air still.
    o.update(|s, window, cx| s.play_voice_message(window, cx));
    assert_eq!(o.client.call_quiet(), Some(CallQuiet::Microphone));
    assert!(!o.says("while you listen"));
    o.cx.executor().advance_clock(LAST_SOUND);
    o.cx.run_until_parked();
    assert_eq!(o.client.call_quiet(), None);
    // From one straight into the next: never open in between.
    o.update(|s, window, cx| {
        s.play_voice_message(window, cx);
        s.play_voice_message(window, cx);
    });
    o.clear();
    o.record();
    assert_eq!(o.client.call_quiet(), Some(CallQuiet::Everything));
    assert_eq!(
        o.client.voice_choice(),
        VoiceChoice::default(),
        "your own mute isn't touched"
    );
    o.update(|s, _, cx| s.end_session(None, cx));
    assert_eq!(o.client.call_quiet(), None, "signed out");
}

/// A call joined meanwhile finds it quiet already.
#[gpui::test]
fn a_call_joined_while_recording_starts_quiet(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.record();
    assert_eq!(o.client.call_quiet(), Some(CallQuiet::Everything));
    assert!(!o.says("The call"), "there is none");
    join(&mut o);
    assert!(o.says("The call can't hear you"));
}

/// Unmuting doesn't let the call hear a recording: it counts for afterwards, and says so.
#[gpui::test]
fn unmuting_meanwhile_says_that_it_counts_for_afterwards(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    join(&mut o);
    o.record();
    o.update(|s, _, cx| s.toggle_microphone(cx));
    assert_eq!(o.toast(), None);
    o.wait_until("the mute", |o| o.client.voice_choice().self_mute);
    o.update(|s, _, cx| s.toggle_microphone(cx));
    let toast = o.toast().unwrap_or_default();
    assert!(toast.contains("can't hear you until"), "{toast}");
    assert!(!o.client.mic_open());
}

/// Listening to a message is as private to you, wherever its line is.
#[gpui::test]
fn it_doesnt_hear_a_message_you_play(cx: &mut TestAppContext) {
    let mut o = listening::open(cx);
    Pretend::Slow.in_this_test();
    join(&mut o);
    o.update(|s, window, cx| s.press_play(&listening::heard(s, 0), window, cx));
    assert_eq!(o.client.call_quiet(), None, "nothing sounds while it loads");
    o.wait_until("the sound", |o| listening::is_playing(o));
    assert_eq!(o.client.call_quiet(), Some(CallQuiet::Microphone));
    assert!(o.says("The call can't hear you while you listen"));
    let elsewhere = o.elsewhere;
    o.update(|s, _, cx| s.select_channel(elsewhere, cx));
    o.wait_until("the line on top", |o| {
        o.says("Playing. The call can't hear you while you listen")
    });
    o.update(|s, _, cx| s.stop_listening(cx));
    o.wait_until("the call", |o| o.client.call_quiet().is_none());
}

/// Play a message in a call on `speakers` until that ends by itself.
fn played_to_an_end(o: &mut Opened<'_>, speakers: Pretend) {
    speakers.in_this_test();
    o.update(|s, window, cx| s.press_play(&listening::heard(s, 0), window, cx));
    o.wait_until("the speakers", |o| {
        o.client.call_quiet() == Some(CallQuiet::Microphone)
    });
    assert!(!o.client.mic_open(), "{speakers:?}");
    o.wait_until("its end", |o| o.client.call_quiet().is_none());
    assert!(!listening::is_playing(o), "{speakers:?}");
}

/// However it ends, the call hears you again.
#[gpui::test]
fn it_hears_you_again_however_playing_ends(cx: &mut TestAppContext) {
    let mut o = listening::open_short(cx);
    join(&mut o);
    assert!(o.client.mic_open());
    for (speakers, says) in [
        (Pretend::Speech, None),
        (Pretend::Stuck, Some("no sound got to the speakers")),
        (Pretend::Hanging, Some("no sound got to the speakers")),
        (Pretend::Panicking, Some("something went wrong")),
    ] {
        played_to_an_end(&mut o, speakers);
        assert!(o.client.mic_open(), "{speakers:?}");
        let says = says.map(|why| format!("Couldn't play it: {why}"));
        assert_eq!(o.toast(), says, "{speakers:?}");
        o.update(|s, _, _| s.toasts = Default::default());
    }
}

/// Not if you muted yourself meanwhile.
#[gpui::test]
fn it_doesnt_hear_you_after_that_if_you_muted_yourself(cx: &mut TestAppContext) {
    let mut o = listening::open_short(cx);
    join(&mut o);
    Pretend::Stuck.in_this_test();
    o.update(|s, window, cx| s.press_play(&listening::heard(s, 0), window, cx));
    o.wait_until("the speakers", |o| listening::is_playing(o));
    o.update(|s, _, cx| s.toggle_microphone(cx));
    o.wait_until("the mute", |o| o.client.voice_choice().self_mute);
    o.wait_until("its end", |o| o.client.call_quiet().is_none());
    assert!(!o.client.mic_open());
}

/// Record in a call from `microphone` until the call hears you again.
fn recorded_to_an_end(o: &mut Opened<'_>, microphone: Pretend, meanwhile: fn(&mut Opened<'_>)) {
    microphone.in_this_test();
    o.update(|s, window, cx| s.toggle_voice_message(window, cx));
    assert_eq!(o.client.call_quiet(), Some(CallQuiet::Everything));
    assert!(!o.client.mic_open(), "{microphone:?}");
    meanwhile(o);
    o.wait_until("its end", |o| o.client.call_quiet().is_none());
    o.unstick();
}

/// However it ends, the call hears you and plays again, and the line says what happened.
#[gpui::test]
fn it_hears_you_again_however_recording_ends(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    join(&mut o);
    let kept = "The recording ended early: something went wrong. What you said before is here.";
    for (microphone, says, then) in [
        (
            Pretend::Stuck,
            "Couldn't record: no sound came from the microphone",
            Now::Nothing,
        ),
        (
            Pretend::Hanging,
            "Couldn't record: the microphone didn't start",
            Now::Nothing,
        ),
        (
            Pretend::Panicking,
            "Couldn't record: something went wrong",
            Now::Nothing,
        ),
        (Pretend::PanickingLater, kept, Now::Ready),
    ] {
        recorded_to_an_end(&mut o, microphone, |_| {});
        assert!(o.client.mic_open(), "{microphone:?}");
        assert_eq!(o.problem(), says);
        assert_eq!(o.now(), then, "{microphone:?}");
        o.clear();
    }
}

/// Stop is enough, and so is deleting it, whatever the microphone does.
#[gpui::test]
fn stop_alone_ends_a_recording(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    join(&mut o);
    for microphone in [Pretend::Stuck, Pretend::Hanging] {
        recorded_to_an_end(&mut o, microphone, |o| {
            o.update(|s, _, cx| s.stop_voice_message(cx))
        });
        assert_eq!(o.now(), Now::Nothing, "{microphone:?}");
        recorded_to_an_end(&mut o, microphone, |o| {
            o.update(|s, window, cx| s.delete_voice_message(window, cx))
        });
        assert_eq!(o.now(), Now::Nothing, "{microphone:?}");
    }
    recorded_to_an_end(&mut o, Pretend::Unclosing, |o| {
        o.wait_until("some sound", |o| !o.length().is_zero());
        o.update(|s, _, cx| s.stop_voice_message(cx));
    });
    assert_eq!(o.now(), Now::Ready, "what was said is kept");
    assert!(o.client.mic_open());
    // All of it is there: it didn't end early.
    assert_eq!(o.problem(), DIDNT_CLOSE);
    o.clear();
    recorded_to_an_end(&mut o, Pretend::Unclosing, |o| {
        o.wait_until("some sound", |o| !o.length().is_zero());
        o.update(|s, window, cx| s.delete_voice_message(window, cx));
    });
    assert_eq!(o.now(), Now::Nothing);
    assert_eq!(o.problem(), DIDNT_CLOSE, "deleted, it's as open");
}

#[gpui::test]
fn after_a_recording_that_failed_you_are_still_muted_if_you_were(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    join(&mut o);
    recorded_to_an_end(&mut o, Pretend::Hanging, |o| {
        o.update(|s, _, cx| s.toggle_microphone(cx));
        o.wait_until("the mute", |o| o.client.voice_choice().self_mute);
    });
    assert!(!o.client.mic_open());
}
