//! Quitting and signing out with a voice message that isn't sent.

use super::*;
use crate::settings::SettingsEvent;
use crate::updates::{AFTER_A_CALL, RestartPress, testing};

#[gpui::test]
fn quitting_asks_first(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let quit = Rc::new(std::cell::Cell::new(0));
    let try_to = |o: &mut Opened<'_>| {
        let quit = quit.clone();
        o.update(|s, window, cx| {
            s.before_quitting(window, cx, move |_, _| quit.set(quit.get() + 1))
        });
    };
    try_to(&mut o);
    assert_eq!(quit.get(), 1, "nothing to lose");
    o.record();
    try_to(&mut o);
    assert!(o.question());
    assert_eq!(quit.get(), 1);
    o.wait_until("the recording", |o| o.now() == Now::Ready);
    o.cx.simulate_keystrokes("escape");
    assert!(!o.question());
    try_to(&mut o);
    o.cx.simulate_keystrokes("enter");
    assert_eq!(quit.get(), 2);
}

/// Each way to quit that YAPP hears of.
#[gpui::test]
fn every_way_to_quit_asks(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.cx.update(|_, cx| crate::quitting::listen(cx));
    o.recorded();
    let answer_no = |o: &mut Opened<'_>, how: &str| {
        assert!(o.question(), "{how}");
        o.cx.simulate_keystrokes("escape");
        assert!(!o.question());
        assert_eq!(o.now(), Now::Ready);
    };
    o.cx.simulate_keystrokes("cmd-q");
    answer_no(&mut o, "⌘Q");
    // Where closing the window quits.
    o.cx.update(|window, cx| crate::lifecycle::quit_on_close(window, cx));
    assert!(!o.cx.simulate_close(), "the window stays");
    o.cx.run_until_parked();
    answer_no(&mut o, "closing the window");
    o.update(|s, window, cx| s.toggle_settings(window, cx));
    from_settings(&mut o, SettingsEvent::Restart(RestartPress::Now));
    answer_no(&mut o, "restarting to update");
}

fn from_settings(o: &mut Opened<'_>, event: SettingsEvent) {
    o.update(|s, _, cx| {
        let settings = s.settings_panel().expect("Settings");
        settings.update(cx, |_, cx| cx.emit(event));
    });
}

#[gpui::test]
fn signing_out_says_that_it_goes_too(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let says_so = |o: &mut Opened<'_>| {
        o.update(|s, window, cx| s.toggle_settings(window, cx));
        from_settings(o, SettingsEvent::SignOut);
        let said = o.update(|s, _, _| {
            let question = s.confirming.as_ref().expect("a question");
            question
                .asks()
                .detail
                .contains("Your voice message isn't sent")
        });
        o.cx.simulate_keystrokes("escape");
        o.cx.simulate_keystrokes("escape");
        said
    };
    assert!(!says_so(&mut o), "there is none");
    o.recorded();
    assert!(says_so(&mut o));
}

/// Signed out, whoever ended it: the microphone closes and nothing is kept.
#[gpui::test]
fn signing_out_ends_it(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.record();
    o.update(|s, _, cx| s.end_session(None, cx));
    assert_eq!(o.now(), Now::Nothing);
}

/// An upload on its way as you sign out goes no further.
#[gpui::test]
fn signing_out_ends_the_upload(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.recorded();
    o.update(|s, window, cx| s.submit(window, cx));
    assert_eq!(o.now(), Now::Held);
    let upload = o.rt.spawn(std::future::pending::<()>());
    let handle = upload.abort_handle();
    o.update(
        |s, _, _| match s.voice_messages.now.as_mut().map(|v| &mut v.stage) {
            Some(Stage::Going(going)) => going.pretend_uploading(handle),
            _ => panic!("on its way"),
        },
    );
    assert_eq!(o.now(), Now::Uploading);
    o.update(|s, _, cx| s.end_session(None, cx));
    let ended = (o.rt)
        .block_on(async { tokio::time::timeout(Duration::from_secs(5), upload).await })
        .expect("it ended");
    assert!(ended.is_err_and(|e| e.is_cancelled()));
}

/// Nobody is there to ask when the call ends, so a restart that waited for it doesn't come.
#[gpui::test]
fn a_restart_that_comes_by_itself_loses_none(cx: &mut TestAppContext) {
    cx.update(testing::start);
    let mut o = open(cx, true);
    let press =
        |o: &mut Opened<'_>, press| o.update(|s, window, cx| s.restart_pressed(press, window, cx));
    o.cx.update(|_, cx| testing::say(testing::ready("1.4.0"), cx));
    // A call that's only on its way, as the microphone is needed here.
    let call_starts = |o: &mut Opened<'_>, more: bool| {
        o.update(|s, _, cx| {
            s.voice_jobs = usize::from(more);
            s.restart_may_wait(cx);
        })
    };
    call_starts(&mut o, true);
    press(&mut o, RestartPress::WhenCallEnds);
    o.recorded();
    call_starts(&mut o, false);
    o.cx.executor().advance_clock(AFTER_A_CALL);
    o.cx.run_until_parked();
    let why = "YAPP didn't restart: your voice message isn't sent yet.";
    assert!(a11y_tree::tree(o.cx).has("Alert", why));
    assert_eq!(o.now(), Now::Ready);
    // Pressed, it asks.
    press(&mut o, RestartPress::Now);
    assert!(o.question());
}

/// The answer was about what was there then.
#[gpui::test]
fn one_begun_while_the_drafts_are_saved_holds_the_restart(cx: &mut TestAppContext) {
    cx.update(testing::start);
    let mut o = open(cx, true);
    o.cx.update(|_, cx| testing::say(testing::ready("1.4.0"), cx));
    // Both in one go: the drafts are saved only after it.
    o.update(|s, window, cx| {
        s.restart_pressed(RestartPress::Now, window, cx);
        s.toggle_voice_message(window, cx);
    });
    o.wait_until("the restart held back", |o| {
        let why = "YAPP didn't restart: your voice message isn't sent yet.";
        a11y_tree::tree(o.cx).has("Alert", why)
    });
    assert_eq!(o.now(), Now::Recording);
}
