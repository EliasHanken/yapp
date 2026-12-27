//! Sending it, and what comes back when that fails.

use gpui::EntityInputHandler as _;
use yapp_client_core::composer::{Answer, ChipMessage};
use yapp_client_core::{ConnectionState, SendOptions};
use yapp_domain::MessageId;

use super::*;

fn without_undo(o: &mut Opened<'_>) {
    let client = o.client.clone();
    let set = o.rt.block_on(client.set_undo_send(UndoSend::Off));
    set.expect("kept");
}

fn kim_asks(id: MessageId) -> ChipMessage {
    ChipMessage {
        id,
        author: "Kim".into(),
        snippet: "when?".into(),
    }
}

/// How the one on its way is sent.
fn going_with(o: &mut Opened<'_>) -> SendOptions {
    o.update(
        |s, _, _| match s.voice_messages.now.as_ref().map(|v| &v.stage) {
            Some(Stage::Going(going)) => going.options(),
            _ => panic!("on its way"),
        },
    )
}

/// The connection went during the hold: it isn't tried, and says why.
#[gpui::test]
fn offline_by_the_end_of_the_hold_it_comes_back(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.recorded();
    o.update(|s, window, cx| s.submit(window, cx));
    assert_eq!(o.now(), Now::Held);
    (o.client).pretend_connection(ConnectionState::Offline { retry_in_ms: 1000 });
    o.cx.executor().advance_clock(Duration::from_secs(60));
    o.cx.run_until_parked();
    assert_eq!(o.now(), Now::Ready);
    assert!(o.problem().starts_with("You're offline"), "{}", o.problem());
}

#[gpui::test]
fn sending_it_is_said(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    without_undo(&mut o);
    o.recorded();
    o.update(|s, window, cx| s.submit(window, cx));
    assert_eq!(o.now(), Now::Uploading);
    assert!(o.says("Sending your voice message"));
}

/// Tried again, it's as silent as it was to be, and answers what it did, also when it
/// came back while you were elsewhere.
#[gpui::test]
fn what_comes_back_is_still_silent_and_still_a_reply(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    without_undo(&mut o);
    o.recorded();
    let answered = MessageId::new();
    let (channel, elsewhere) = (o.channel, o.elsewhere);
    o.update(|s, window, cx| {
        s.composer.reply_to(Answer::here(kim_asks(answered)));
        let timeline = Timeline::Channel(channel);
        s.send_voice_message(
            ComposeTarget::Channel,
            timeline,
            String::new(),
            true,
            window,
            cx,
        );
        s.select_channel(elsewhere, cx);
    });
    assert_eq!(o.now(), Now::Uploading);
    o.wait_until("the answer", |o| o.now() == Now::Ready);
    let replying = |o: &mut Opened<'_>| {
        o.update(|s, _, _| s.composer.replying_to().map(|answer| answer.message.id))
    };
    assert_eq!(replying(&mut o), None, "not there");
    o.update(|s, _, cx| s.select_channel(channel, cx));
    assert_eq!(replying(&mut o), Some(answered));
    let tree = a11y_tree::tree(o.cx);
    tree.labelled("Send silently");
    o.update(|s, window, cx| s.submit(window, cx));
    let options = going_with(&mut o);
    assert!(options.silent);
    assert_eq!(options.reply_to, Some(answered));
}

/// Picked on the reply line, as for what you type; taken back, it's still picked.
#[gpui::test]
fn a_reply_for_the_thread_goes_in_the_thread(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.recorded();
    let root = MessageId::new();
    o.update(|s, window, cx| {
        (s.composer).reply_to(Answer::with_thread(kim_asks(root), root, true));
        s.submit(window, cx);
    });
    assert_eq!(o.now(), Now::Held);
    let options = going_with(&mut o);
    assert_eq!(options.thread_root, Some(root));
    assert_eq!(options.reply_to, None, "every reply there answers it");
    o.update(|s, _, cx| s.take_back_voice_message(cx));
    let picked =
        o.update(|s, _, _| (s.composer.replying_to()).and_then(|answer| answer.thread_root()));
    assert_eq!(picked, Some(root));
}

/// An input method is in the middle of a word in the message box, so the caption can't go
/// back there: it's there to copy.
#[gpui::test]
fn a_caption_that_cant_go_back_is_there_to_copy(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.recorded();
    o.cx.simulate_input("from the train");
    o.update(|s, window, cx| s.submit(window, cx));
    assert_eq!(o.now(), Now::Held);
    o.update(|s, window, cx| {
        s.composer.input.update(cx, |i, cx| {
            i.replace_and_mark_text_in_range(None, "ni", None, window, cx)
        });
        s.take_back_voice_message(cx);
    });
    assert_eq!(o.now(), Now::Ready);
    assert_eq!(o.typed(), "ni");
    assert!(o.says("You had written: “from the train”"));
}
