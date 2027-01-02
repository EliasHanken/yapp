//! Where the chat of your call goes, in the shell.

use gpui::{Modifiers, MouseButton, TestAppContext, px, size};
use yapp_client_core::ClientEvent;
use yapp_client_core::call::ChatPlace;

use super::Chat;
use crate::a11y_tree::tree;
use crate::motion::frames::{a_second, frame};
use crate::shell_fixture::{Opened, message, person};
use crate::ui::sheet::AROUND;
use crate::watch_and_talk::tests::{shows, watching};

const EDGE: &str = "stage-edge";

pub(super) fn is(o: &mut Opened<'_>) -> Option<Chat> {
    o.shell(|s, _, _| s.chat_is())
}

pub(super) fn put(o: &mut Opened<'_>, place: ChatPlace) {
    o.shell(|s, window, cx| s.place_chat(place, window, cx));
    o.cx.run_until_parked();
}

pub(super) fn resize(o: &mut Opened<'_>, width: f32, height: f32) {
    o.cx.simulate_resize(size(px(width), px(height)));
    o.cx.run_until_parked();
}

/// The large picture, and then the tiles, in turn.
pub(super) fn large_and_tiles(o: &mut Opened<'_>, mut each: impl FnMut(&mut Opened<'_>)) {
    for large in [true, false] {
        if !large {
            o.shell(|s, _, cx| s.back_beside_the_others(cx));
            o.cx.run_until_parked();
        }
        assert_eq!(o.shell(|s, _, _| s.watching_large()), large);
        each(o);
    }
}

#[gpui::test]
fn beside_falls_back_to_below_and_returns(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    put(&mut o, ChatPlace::Beside);
    large_and_tiles(&mut o, |o| {
        assert!(matches!(is(o), Some(Chat::Beside(_))));
        assert!(shows(o, "chat-beside"));
        resize(o, 860.0, 800.0);
        assert_eq!(is(o), Some(Chat::Below));
        assert!(!shows(o, "chat-beside") && o.shell(|s, _, _| s.chat_in_sight()));
        resize(o, 1200.0, 800.0);
        assert!(shows(o, "chat-beside"), "as you chose");
    });
    assert!(o.until(|s| s.client.chat_place() == Some(ChatPlace::Beside)));
}

#[gpui::test]
fn below_leaves_what_is_large_over_the_chat(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    put(&mut o, ChatPlace::Below);
    let picture = o.cx.debug_bounds("large-stage").expect("large");
    assert!(picture.bottom() < px(800.0 - 150.0), "{picture:?}");
    assert!(!shows(&mut o, "last-message"));
    o.shell(|s, window, cx| s.focus_composer(window, cx));
    o.cx.simulate_input("Below");
    let typed = o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
    assert_eq!(typed, "Below");
}

#[gpui::test]
fn only_the_call_reads_nothing_and_says_so_to_notifications(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    put(&mut o, ChatPlace::Away);
    large_and_tiles(&mut o, |o| {
        assert_eq!(is(o), Some(Chat::Away));
        assert!(!shows(o, "chat-beside") && !shows(o, "last-message"));
        let (covered, told) = o.shell(|s, _, _| (s.channel_covered(), s.notice_situation().open));
        assert!(covered, "nothing there is read");
        assert_eq!(told, None, "so a message may be told");
        let stage = ["large-stage", "stage"].into_iter();
        let stage = stage.filter_map(|name| o.cx.debug_bounds(name)).next();
        assert_eq!(
            stage.expect("the call").bottom(),
            px(800.0 - AROUND),
            "all the room"
        );
    });
    // Folded away, the call leaves the chat.
    o.shell(|s, _, cx| s.fold_or_show_call(cx));
    o.cx.run_until_parked();
    assert_eq!(is(&mut o), None);
    assert!(!o.shell(|s, _, _| s.channel_covered()));
}

/// What comes while the chat is away stays unread, and the button says so.
#[gpui::test]
fn what_comes_while_its_away_waits_unread(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.bring_to_front();
    let lounge = o.shell(|s, _, _| s.channel.expect("open"));
    let unread = |o: &mut Opened<'_>| o.shell(|s, _, _| s.unread_of(lounge));
    let button = |o: &mut Opened<'_>, says: &str| tree(o.cx).has("Button", says);
    let arrives = |o: &mut Opened<'_>, n: i64| {
        let said = message(lounge, n, &person("Ann"), "Are you there?");
        let kept = o.cache.apply_messages(vec![said]);
        o.rt.block_on(kept).expect("kept");
        o.shell(|s, _, cx| {
            let came = ClientEvent::MessagesChanged { channel_id: lounge };
            s.on_event(Some(came), cx);
        });
        o.run_jobs();
    };
    let is_read = |o: &mut Opened<'_>| {
        o.until(|s| {
            s.refresh_unread(lounge);
            s.unread_of(lounge) == 0
        })
    };
    assert!(is_read(&mut o), "what was there");
    put(&mut o, ChatPlace::Away);
    assert!(button(&mut o, "The chat is away"));
    arrives(&mut o, 2);
    assert_eq!(unread(&mut o), 1);
    assert!(button(&mut o, "The chat is away, 1 unread"));
    assert!(shows(&mut o, "chat-unread"));

    put(&mut o, ChatPlace::Beside);
    o.run_jobs();
    assert!(is_read(&mut o), "once they're on screen");
    o.shell(|_, _, cx| cx.notify());
    assert!(button(&mut o, "Where the chat is") && !shows(&mut o, "chat-unread"));
}

#[gpui::test]
fn what_is_in_the_chat_brings_it_back(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    put(&mut o, ChatPlace::Away);
    let [lounge, general] = o.shell(|s, _, _| {
        let channels = &s.workspaces[0].channels;
        [channels[0].id, channels[1].id]
    });
    // Another channel has its chat, and the call is as you left it.
    o.shell(|s, _, cx| s.select_channel(general, cx));
    assert!(!o.shell(|s, _, _| s.chat_put_away()));
    o.shell(|s, _, cx| s.select_channel(lounge, cx));
    o.cx.run_until_parked();
    assert_eq!(is(&mut o), Some(Chat::Away));

    o.shell(|s, window, cx| s.go_to_chat(window, cx));
    o.cx.run_until_parked();
    assert!(matches!(is(&mut o), Some(Chat::Beside(_))));
    o.cx.simulate_input("Here");
    let typed = o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
    assert_eq!(typed, "Here");
    let kept = o.until(|s| s.client.chat_place() == Some(ChatPlace::Away));
    assert!(kept, "for now only");
}

#[gpui::test]
fn a_thread_is_seen_though_you_want_only_the_call(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    put(&mut o, ChatPlace::Away);
    large_and_tiles(&mut o, |o| {
        o.shell(|s, window, cx| {
            let root = (s.list.as_mut())
                .and_then(|l| (0..l.len()).find_map(|i| l.row(i)))
                .expect("a message");
            s.open_thread(&root, window, cx);
        });
        o.cx.run_until_parked();
        assert_ne!(is(o), Some(Chat::Away));
        o.shell(|s, window, cx| s.close_thread(window, cx));
        o.cx.run_until_parked();
        assert_eq!(is(o), Some(Chat::Away));
    });
}

#[gpui::test]
fn its_chosen_by_keyboard_and_by_a_right_click(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    large_and_tiles(&mut o, |o| {
        put(o, ChatPlace::Below);
        o.tab_to("Where the chat is");
        o.press("enter");
        o.press("down");
        o.press("down");
        o.press("enter");
        o.cx.run_until_parked();
        assert_ne!(is(o), Some(Chat::Below), "another was chosen");
    });
    put(&mut o, ChatPlace::Below);
    let empty = o.cx.debug_bounds("stage").expect("the stage").origin;
    let at = empty + gpui::point(px(4.0), px(4.0));
    o.cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    o.cx.run_until_parked();
    assert!(
        tree(o.cx)
            .nodes
            .iter()
            .any(|n| n.label.as_deref() == Some("Only the call"))
    );
}

#[gpui::test]
fn the_stage_has_its_edge_only_over_the_chat(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.shell(|s, _, cx| s.back_beside_the_others(cx));
    for (place, edge) in [
        (ChatPlace::Below, true),
        (ChatPlace::Beside, false),
        (ChatPlace::Away, false),
    ] {
        put(&mut o, place);
        assert_eq!(shows(&mut o, EDGE), edge, "{place:?}");
    }
}

#[gpui::test]
fn an_open_thread_stands_still_as_the_call_comes_into_view_and_goes(cx: &mut TestAppContext) {
    const BOX: &str = "thread-composer-box";
    let mut o = watching(cx, 1200.0);
    o.shell(|s, _, cx| s.back_beside_the_others(cx));
    o.shell(|s, _, cx| s.fold_or_show_call(cx));
    o.cx.run_until_parked();
    assert_eq!(is(&mut o), None);
    o.shell(|s, _, cx| {
        s.left_at.details_open = false;
        cx.notify();
    });
    o.shell(|s, window, cx| {
        let root = s.list.as_mut().and_then(|l| l.row(0)).expect("a row");
        s.open_thread(&root, window, cx);
    });
    a_second(o.cx);
    let stood = o.cx.debug_bounds(BOX).expect("the thread");
    for call in [true, false] {
        o.shell(|s, _, cx| s.fold_or_show_call(cx));
        o.cx.run_until_parked();
        assert_eq!(is(&mut o).is_some(), call);
        for n in 0..30 {
            let now = o.cx.debug_bounds(BOX);
            assert_eq!(now, Some(stood), "call {call}, frame {n}");
            assert!(!o.shell(|s, _, _| s.beside.moves()));
            frame(o.cx);
        }
    }
}
