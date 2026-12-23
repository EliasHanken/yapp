//! Quitting and signing out with a voice message that isn't sent.

use super::*;
use crate::settings::SettingsEvent;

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
    from_settings(&mut o, SettingsEvent::RestartToUpdate);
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
        let said = o.update(|s, _, cx| {
            let dialog = &s.confirming.as_ref().expect("a question").dialog;
            let detail = &dialog.read(cx).asks().detail;
            detail.contains("Your voice message isn't sent")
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
