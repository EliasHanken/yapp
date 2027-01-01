//! Into a thread, which may open only as the answer goes there.

use gpui::{TestAppContext, px, size};
use yapp_client_core::ClientEvent;
use yapp_domain::{MessageId, Role};
use yapp_protocol::http::{MessageDto, UserDto};

use super::{rests, says_its_sending, words};
use crate::composer::ComposeTarget;
use crate::motion::frames::frame;
use crate::reply_place::Goes;
use crate::shell_fixture::{Opened, message, open, person, seq, workspace};

fn me(o: &mut Opened<'_>) -> UserDto {
    let id = o.shell(|s, _, _| s.client.user_id());
    UserDto {
        id,
        ..person("Ida")
    }
}

/// Which row of `pane` is among what left the field and came there, by its place in the list.
fn landed(o: &mut Opened<'_>, pane: ComposeTarget) -> Vec<usize> {
    o.shell(|s, _, _| {
        let list = s.list_of(pane).expect("open");
        let ids: Vec<_> = (0..list.len())
            .map(|ix| list.row(ix).expect("there").local_id)
            .collect();
        (ids.iter().enumerate())
            .filter(|(_, id)| s.has_landed(pane, **id))
            .map(|(ix, _)| ix)
            .collect()
    })
}

/// A channel with one message of Ann's, and `replies` under it: the first is yours and says "ok".
fn with_thread(cx: &mut TestAppContext, replies: i64) -> Opened<'_> {
    let home = workspace("Home", Role::Member, &["general"]);
    let channel = home.channels[0].id;
    let ann = person("Ann");
    let asked = message(channel, 1, &ann, "Lunch at one?");
    let root: MessageId = asked.id;
    let mut o = open(cx, vec![home], vec![asked]);
    o.cx.simulate_resize(size(px(1400.0), px(800.0)));
    o.bring_to_front();
    let ida = me(&mut o);
    let said = (1..=replies).map(|n| {
        let (who, body) = match n {
            1 => (&ida, "ok"),
            _ => (&ann, "One of many replies"),
        };
        MessageDto {
            thread_root: Some(root),
            thread_seq: Some(seq(n)),
            seq: None,
            ..message(channel, n + 1, who, body)
        }
    });
    let kept = o.cache.apply_messages(said.collect());
    o.rt.block_on(kept).expect("kept");
    o.shell(|s, window, cx| {
        s.client.pretend_server_has_threads(true);
        let came = ClientEvent::MessagesChanged {
            channel_id: channel,
        };
        s.on_event(Some(came), cx);
        s.focus_composer(window, cx);
    });
    rests(&mut o);
    o
}

/// The thread opens as the answer goes there. What you said in it before stays where it is.
#[gpui::test]
fn an_answer_in_a_thread_that_opens_lands_and_not_an_older_one(cx: &mut TestAppContext) {
    let mut o = with_thread(cx, 3);
    o.shell(|s, window, cx| {
        let row = s.list.as_mut().expect("open").row(0).expect("a message");
        s.start_reply(ComposeTarget::Channel, &row, window, cx);
        s.composer.go_in_thread(true);
    });
    o.cx.simulate_input("ok");
    frame(o.cx);
    o.press("enter");
    assert!(o.until(|s| s.thread.as_ref().is_some_and(|t| t.list.len() == 4)));
    o.cx.run_until_parked();
    assert_eq!(landed(&mut o, ComposeTarget::Thread), [3]);
}

/// With files the thread opens once they have gone up, and nothing flies there. Nor does what you
/// said in it before.
#[gpui::test]
fn into_a_thread_that_isnt_open_nothing_flies(cx: &mut TestAppContext) {
    let mut o = with_thread(cx, 3);
    o.cx.simulate_input("ok");
    frame(o.cx);
    o.shell(|s, window, cx| {
        let row = s.list.as_mut().expect("open").row(0).expect("a message");
        let goes = Goes {
            reply_to: None,
            thread_root: row.id,
        };
        s.words_leave(ComposeTarget::Channel, goes, "ok", true, cx);
        s.open_thread(&row, window, cx);
    });
    assert_eq!(
        o.shell(|s, _, _| s.thread.as_ref().map(|t| t.list.len())),
        Some(3)
    );
    assert!(landed(&mut o, ComposeTarget::Thread).is_empty());
}

/// In a thread of few and of many, with the chat beside it: to its place, and hardly past it.
#[gpui::test]
fn in_a_thread_it_lands_as_well(cx: &mut TestAppContext) {
    for many in [40, 3] {
        let mut o = with_thread(cx, many);
        o.shell(|s, window, cx| {
            let row = s.list.as_mut().expect("open").row(0).expect("a message");
            s.open_thread(&row, window, cx);
        });
        rests(&mut o);
        o.shell(|s, window, cx| s.focus_composer_of(ComposeTarget::Thread, window, cx));
        rests(&mut o);
        o.cx.simulate_input("On my way");
        frame(o.cx);
        o.press("enter");
        let there = many as usize + 1;
        assert!(o.until(move |s| s.thread.as_ref().is_some_and(|t| t.list.len() == there)));
        says_its_sending(&mut o, ComposeTarget::Thread, many as usize);
        assert_eq!(landed(&mut o, ComposeTarget::Thread), [many as usize]);
        let tops: Vec<f32> = (0..80)
            .map(|_| {
                frame(o.cx);
                words(&mut o, many as usize).top().into()
            })
            .collect();
        let lies = words(&mut o, many as usize);
        let composer = o.cx.debug_bounds("thread-composer-box").expect("drawn");
        assert!(lies.bottom() <= composer.top(), "{many}: {lies:?}");
        let highest = tops.iter().copied().fold(f32::MAX, f32::min);
        let past = f32::from(lies.top()) - highest;
        assert!(
            past < 4.0,
            "{many}: {past} past its place, from {} to {lies:?}",
            tops[0]
        );
    }
}
