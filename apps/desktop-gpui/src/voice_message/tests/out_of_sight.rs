//! The microphone is open only while you can see that it is: the recording line, in a
//! window that shows.

use gpui::{Context, TestAppContext, WindowVisibility};
use yapp_client_core::call::YourCamera;
use yapp_protocol::http::VoiceStateDto;

use super::*;
use crate::lifecycle::PutAway;
use crate::notifications::rules::Click;
use crate::shell_fixture::COVERS;

/// It stops, and what was said is there, with why.
fn stops(o: &mut Opened<'_>, what: &str) {
    o.wait_until(what, |o| o.now() == Now::Ready);
    assert!(
        o.problem().contains("out of sight"),
        "{what}: {}",
        o.problem()
    );
    o.clear();
}

#[gpui::test]
fn anything_over_it_stops_it_and_nothing_starts_behind(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    for (what, cover) in COVERS {
        o.record();
        o.update(cover);
        stops(&mut o, what);
        o.update(|s, window, cx| s.toggle_voice_message(window, cx));
        assert_eq!(o.now(), Now::Nothing, "behind {what}");
        o.cx.simulate_keystrokes("escape");
    }
    o.record();
}

/// Closed (hidden, on macOS), locked, asleep, or another user's turn: at once, not at the
/// next look.
#[gpui::test]
fn putting_the_app_away_stops_it_at_once(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    for away in [
        PutAway::WindowClosed,
        PutAway::ScreenLocked,
        PutAway::Asleep,
        PutAway::SwitchedUser,
    ] {
        o.record();
        o.cx.update(|_, cx| cx.set_global(away));
        assert!(o.is_ending(), "{away:?}");
        stops(&mut o, "putting it away");
    }
}

/// Hidden or minimized, or wholly behind another app's window.
#[gpui::test]
fn a_window_that_doesnt_show_records_nothing(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.record();
    o.cx.simulate_visibility_change(WindowVisibility::Hidden);
    assert!(o.is_ending(), "at once");
    o.wait_until("the recording", |o| o.now() == Now::Ready);
    o.clear();
    o.update(|s, window, cx| s.toggle_voice_message(window, cx));
    assert_eq!(o.now(), Now::Nothing);
    o.cx.simulate_visibility_change(WindowVisibility::Visible);
    o.record();
}

/// Listening stops too: nobody plays it where it can't be stopped.
#[gpui::test]
fn putting_the_app_away_stops_listening(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.recorded();
    o.update(|s, window, cx| s.play_voice_message(window, cx));
    o.cx.update(|_, cx| cx.set_global(PutAway::ScreenLocked));
    assert!(!o.update(|s, _, _| s.voice_messages.is_busy()));
}

#[gpui::test]
fn a_time_out_stops_it(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.record();
    o.client.pretend_timed_out(o.workspace, o.channel);
    stops(&mut o, "a time-out");
    o.update(|s, window, cx| s.toggle_voice_message(window, cx));
    assert_eq!(o.now(), Now::Nothing);
}

#[gpui::test]
fn a_page_over_the_channel_stops_it(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.record();
    o.update(|s, window, cx| {
        s.friends_shown = true;
        s.open_friends(window, cx);
        assert!(s.page_open());
    });
    stops(&mut o, "a page");
}

/// In a small window it takes the composer's place, and the recording line with it. With
/// the chat beside it, both are there and it goes on.
#[gpui::test]
fn an_enlarged_camera_stops_it_unless_the_chat_is_beside(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let you = o.client.user_id();
    let seat = VoiceStateDto {
        user_id: you,
        channel_id: o.channel,
        self_mute: false,
        self_deaf: false,
        sharing: None,
        camera: true,
        muted_by_staff: false,
        terminal: None,
        aside: None,
        second_share: None,
        asking: None,
    };
    (o.client).pretend_in_call(o.channel, vec![seat], YourCamera::On);
    o.record();
    o.update(|s, _, cx| s.enlarge_camera(Some(you), cx));
    let so_far = o.length();
    o.wait_until("more of it", |o| {
        o.length() > so_far + Duration::from_millis(200)
    });
    assert_eq!(o.now(), Now::Recording);
    o.cx.simulate_resize(gpui::size(
        gpui::px(crate::NARROWEST_WINDOW),
        gpui::px(800.0),
    ));
    stops(&mut o, "an enlarged camera");
}

/// So does a thread, where it takes the chat's place.
#[gpui::test]
fn a_thread_over_the_chat_stops_it(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let ann = crate::shell_fixture::person("Ann");
    let said = crate::shell_fixture::message(o.channel, 1, &ann, "Shall we?");
    let (root, cache) = (said.id, o.client.cache_for_tests());
    (o.rt.block_on(cache.apply_messages(vec![said]))).expect("kept");
    o.cx.simulate_resize(gpui::size(
        gpui::px(crate::NARROWEST_WINDOW),
        gpui::px(800.0),
    ));
    o.record();
    o.update(|s, window, cx| {
        let root = s.client.message(root).expect("read").expect("kept");
        s.open_thread(&root, window, cx);
    });
    stops(&mut o, "a thread");
}

/// Recorded in a thread that makes room for the chat: it waits in the thread.
#[gpui::test]
fn one_in_a_thread_that_closes_is_kept(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let ann = crate::shell_fixture::person("Ann");
    let said = crate::shell_fixture::message(o.channel, 1, &ann, "Shall we?");
    let (channel, root, cache) = (o.channel, said.id, o.client.cache_for_tests());
    (o.rt.block_on(cache.apply_messages(vec![said]))).expect("kept");
    o.cx.simulate_resize(gpui::size(
        gpui::px(crate::NARROWEST_WINDOW),
        gpui::px(800.0),
    ));
    let open_it = move |s: &mut Shell, window: &mut gpui::Window, cx: &mut Context<Shell>| {
        let root = s.client.message(root).expect("read").expect("kept");
        s.open_thread(&root, window, cx);
    };
    // It's recorded where you write, which only a window in front tells.
    o.cx.update(|window, _| window.activate_window());
    o.update(open_it);
    o.record();
    o.update(|s, _, cx| s.notification_clicked(Click::Open(channel), cx));
    assert!(o.update(|s, _, _| s.thread.is_none()));
    o.wait_until("its thread closed", |o| o.now() == Now::Ready);
    assert!(o.problem().contains("waits in #general"), "{}", o.problem());
    o.update(open_it);
    assert_eq!(o.now(), Now::Ready);
    let there = Timeline::Thread { channel, root };
    let shown = o.update(|s, _, _| {
        let voice = s.voice_messages.now.as_ref().expect("kept");
        (voice.timeline, s.composer_showing(voice.timeline))
    });
    assert_eq!(shown, (there, Some(ComposeTarget::Thread)));
}

#[gpui::test]
fn rules_to_agree_to_stop_it(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.record();
    o.client.pretend_rules_pending(o.workspace);
    stops(&mut o, "the rules");
    o.update(|s, window, cx| s.toggle_voice_message(window, cx));
    assert_eq!(o.now(), Now::Nothing);
}
