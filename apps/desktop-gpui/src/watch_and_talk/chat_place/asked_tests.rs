//! Something in the chat is asked for while the call has its room: the chat is there again.

use gpui::{
    Context, ExternalPaths, FileDropEvent, Focusable as _, TestAppContext, Window, point, px,
};
use yapp_client_core::ClientEvent;
use yapp_client_core::cache::MessageView;
use yapp_client_core::call::ChatPlace;
use yapp_domain::{ChannelId, MessageId};
use yapp_protocol::http::MessageDto;

use super::shell_tests::{is, large_and_tiles, put, resize};
use super::{Chat, named};
use crate::a11y_tree::tree;
use crate::composer::ComposeTarget;
use crate::notifications::rules::Click;
use crate::search::Target;
use crate::shell::Shell;
use crate::shell_fixture::{Opened, message, person, seq};
use crate::watch_and_talk::tests::{press, shows, watching};

fn rooms(o: &mut Opened<'_>) -> [ChannelId; 2] {
    o.shell(|s, _, _| [0, 1].map(|at| s.workspaces[0].channels[at].id))
}

/// Ann's message in the call's channel.
fn anns(s: &mut Shell) -> MessageView {
    (s.list.as_mut())
        .and_then(|l| (0..l.len()).find_map(|i| l.row(i)))
        .expect("a message")
}

fn has_keys(o: &mut Opened<'_>, target: ComposeTarget) -> bool {
    o.shell(|s, window, cx| {
        (s.composer(target)).is_some_and(|c| c.input.focus_handle(cx).is_focused(window))
    })
}

/// You've read all there is.
fn read_all(o: &mut Opened<'_>) {
    let [lounge, _] = rooms(o);
    o.bring_to_front();
    assert!(o.until(|s| {
        s.refresh_unread(lounge);
        s.unread_of(lounge) == 0
    }));
}

/// Something new from Ann in the call's channel, which this device hasn't shown.
fn arrives(o: &mut Opened<'_>, n: i64) {
    let [lounge, _] = rooms(o);
    let said = message(lounge, n, &person("Ann"), "Are you there?");
    let kept = o.cache.apply_messages(vec![said]);
    o.rt.block_on(kept).expect("kept");
    o.shell(|s, _, cx| {
        s.refresh_unread(lounge);
        let came = ClientEvent::MessagesChanged { channel_id: lounge };
        s.on_event(Some(came), cx);
    });
    o.run_jobs();
}

#[gpui::test]
fn whatever_leads_to_a_message_brings_the_chat_back(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let [lounge, general] = rooms(&mut o);
    let ann = o.shell(|s, _, _| anns(s).id.expect("sent"));
    type Goes = fn(&mut Shell, ChannelId, MessageId, &mut Window, &mut Context<Shell>);
    let ways: [(&str, Goes); 6] = [
        ("a notification", |s, channel, _, _, cx| {
            s.notification_clicked(Click::Open(channel), cx)
        }),
        ("a reminder", |s, channel, message, _, cx| {
            s.notification_clicked(Click::Reminder { channel, message }, cx)
        }),
        ("an event", |s, channel, message, _, cx| {
            s.notification_clicked(Click::Event { channel, message }, cx)
        }),
        ("a message held here", |s, _, _, _, cx| {
            let id = anns(s).local_id;
            s.reveal_row(id, cx)
        }),
        ("one the server told of", |s, channel, message, _, cx| {
            s.reveal_remote(channel, message, seq(1), cx)
        }),
        ("a jump", |s, channel, message, window, cx| {
            let to = Target::Remote {
                message,
                seq: seq(1),
            };
            s.show_target(channel, to, window, cx)
        }),
    ];
    large_and_tiles(&mut o, |o| {
        for (way, go) in ways {
            put(o, ChatPlace::Away);
            assert_eq!(is(o), Some(Chat::Away));
            o.shell(|s, window, cx| go(s, lounge, ann, window, cx));
            o.cx.run_until_parked();
            assert!(o.shell(|s, _, _| s.chat_in_sight()), "{way}");
        }
        // What the notification of another channel does is that channel's.
        put(o, ChatPlace::Away);
        o.shell(|s, _, cx| s.notification_clicked(Click::Open(general), cx));
        o.shell(|s, _, cx| s.select_channel(lounge, cx));
        o.cx.run_until_parked();
        assert_eq!(is(o), Some(Chat::Away));
    });
}

#[gpui::test]
fn catching_up_and_the_next_unread_bring_it_back(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.bring_to_front();
    let [lounge, general] = rooms(&mut o);
    put(&mut o, ChatPlace::Away);
    arrives(&mut o, 2);
    for (way, go) in [
        (
            "next unread",
            (|s, _, cx| s.step_unread(true, cx))
                as fn(&mut Shell, &mut Window, &mut Context<Shell>),
        ),
        ("catch up", |s, window, cx| s.catch_up(window, cx)),
    ] {
        o.shell(|s, _, cx| {
            s.select_channel(lounge, cx);
            s.select_channel(general, cx);
        });
        o.shell(|s, window, cx| go(s, window, cx));
        assert_eq!(o.shell(|s, _, _| s.channel), Some(lounge), "{way}");
        assert!(o.shell(|s, _, _| s.chat_in_sight()), "{way}");
        assert!(
            o.shell(|s, _, _| s.new_after.is_some()),
            "{way}: with the line"
        );
    }
}

#[gpui::test]
fn a_picture_alone_makes_room_for_what_you_go_to(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let [lounge, _] = rooms(&mut o);
    o.shell(|s, _, cx| s.toggle_only_picture(cx));
    o.cx.run_until_parked();
    assert_eq!(is(&mut o), Some(Chat::Away));
    o.shell(|s, _, cx| s.notification_clicked(Click::Open(lounge), cx));
    o.cx.run_until_parked();
    assert!(o.shell(|s, _, _| s.watching_large() && s.chat_in_sight()));
}

#[gpui::test]
fn a_dropped_file_brings_it_back(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    large_and_tiles(&mut o, |o| {
        put(o, ChatPlace::Away);
        let position = point(px(700.0), px(300.0));
        let paths = ExternalPaths(vec!["/nowhere/plan.txt".into()].into());
        o.cx.simulate_event(FileDropEvent::Entered { position, paths });
        o.cx.simulate_event(FileDropEvent::Submit { position });
        o.cx.run_until_parked();
        assert!(o.shell(|s, _, _| s.chat_in_sight()));
    });
}

/// One that isn't held here has to be fetched: the chat is back before it's there.
#[gpui::test]
fn a_message_still_to_be_fetched_brings_it_back_at_once(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let [lounge, _] = rooms(&mut o);
    put(&mut o, ChatPlace::Away);
    let there = o.shell(|s, _, cx| {
        s.reveal_remote(lounge, MessageId::new(), seq(9), cx);
        s.chat_in_sight()
    });
    assert!(there);
}

/// The chat is back until you open another channel, however soon you return.
#[gpui::test]
fn it_goes_again_with_the_channel(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let [lounge, general] = rooms(&mut o);
    put(&mut o, ChatPlace::Away);
    o.shell(|s, window, cx| s.go_to_chat(window, cx));
    assert!(o.shell(|s, _, _| s.chat_in_sight()));
    o.shell(|s, _, cx| {
        s.select_channel(general, cx);
        s.select_channel(lounge, cx);
    });
    assert_eq!(is(&mut o), Some(Chat::Away));
}

/// What came while it was away has the "New messages" line over it.
#[gpui::test]
fn the_line_is_over_what_came_meanwhile(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    read_all(&mut o);
    for (n, back) in [
        (
            2,
            (|s, window, cx| s.place_chat(ChatPlace::Beside, window, cx))
                as fn(&mut Shell, &mut Window, &mut Context<Shell>),
        ),
        (3, |s, window, cx| s.go_to_chat(window, cx)),
    ] {
        put(&mut o, ChatPlace::Away);
        o.shell(|s, _, _| s.new_after = None);
        arrives(&mut o, n);
        assert_eq!(o.shell(|s, _, _| s.new_after), None);
        o.shell(|s, window, cx| back(s, window, cx));
        assert_eq!(o.shell(|s, _, _| s.new_after), Some(seq(n - 1)));
        read_all(&mut o);
    }
}

/// Where the call leaves the chat no room but for a line, a thread takes what it needs.
#[gpui::test]
fn a_thread_always_opens_where_its_seen(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let places = [
        (Some(ChatPlace::Below), 1200.0, 500.0),
        (Some(ChatPlace::Away), 720.0, 800.0),
        (Some(ChatPlace::Beside), 720.0, 500.0),
        (None, 720.0, 800.0),
        (Some(ChatPlace::Away), 1200.0, 500.0),
    ];
    for (place, width, height) in places {
        resize(&mut o, width, height);
        o.shell(|s, _, cx| {
            s.stage_look.chat = place;
            cx.notify();
        });
        o.shell(|s, window, cx| {
            let root = anns(s);
            s.open_thread(&root, window, cx);
        });
        o.cx.run_until_parked();
        let at = format!("{place:?} at {width} x {height}");
        assert!(o.shell(|s, _, _| s.thread_in_sight()), "{at}");
        assert!(has_keys(&mut o, ComposeTarget::Thread), "{at}");
        o.cx.simulate_input("Yes");
        let typed = o.shell(|s, _, cx| {
            let thread = s.composer(ComposeTarget::Thread).expect("open");
            thread.input.read(cx).text().to_owned()
        });
        assert!(typed.ends_with("Yes"), "{at}: {typed}");
        let box_ = tree(o.cx)
            .nodes
            .iter()
            .any(|n| (n.label.as_deref()).is_some_and(|l| l.starts_with("Reply")));
        assert!(box_, "{at}: it's drawn");
        assert!(o.shell(|s, _, _| s.watching_large()), "{at}");
        o.shell(|s, window, cx| s.close_thread(window, cx));
        o.cx.run_until_parked();
    }
}

#[gpui::test]
fn a_thread_nobody_sees_isnt_read(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let opened = |o: &mut Opened<'_>| {
        o.shell(|s, window, cx| {
            let root = anns(s);
            s.open_thread(&root, window, cx);
        });
        o.cx.run_until_parked();
        o.shell(|s, _, _| s.thread_in_sight())
    };
    assert!(opened(&mut o));
    o.shell(|s, _, cx| s.toggle_only_picture(cx));
    assert!(
        !o.shell(|s, _, _| s.thread_in_sight()),
        "under a picture alone"
    );
    assert!(opened(&mut o), "asked for again");
    o.shell(|s, window, cx| s.new_channel(window, cx));
    assert!(!o.shell(|s, _, _| s.thread_in_sight()), "under a dialog");
    o.shell(|s, window, cx| s.close_modal(window, cx));
    assert!(o.shell(|s, _, _| s.thread_in_sight()));
    o.shell(|s, window, cx| {
        s.show_friends(true, crate::friends::no_lists(), cx);
        s.open_friends(window, cx);
    });
    assert!(!o.shell(|s, _, _| s.thread_in_sight()), "under a page");
}

/// A reply that comes while the thread is out of sight is read once it's back.
#[gpui::test]
fn a_reply_waits_until_the_thread_is_seen(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let [lounge, _] = rooms(&mut o);
    let root = o.shell(|s, window, cx| {
        // Behind other windows, so that opening it reads nothing: that could run late and
        // read the reply too.
        assert!(!s.window_active);
        let root = anns(s);
        s.open_thread(&root, window, cx);
        s.toggle_only_picture(cx);
        root.id.expect("sent")
    });
    o.bring_to_front();
    let drawn = |o: &mut Opened<'_>| {
        let nodes = tree(o.cx).nodes;
        let says = |label: &str| label.starts_with("Reply");
        (nodes.iter()).any(|n| n.label.as_deref().is_some_and(says))
    };
    assert!(!drawn(&mut o), "the picture is alone");
    let reply = MessageDto {
        thread_root: Some(root),
        thread_seq: Some(seq(1)),
        ..message(lounge, 2, &person("Ann"), "And then?")
    };
    let kept = o.cache.apply_messages(vec![reply]);
    o.rt.block_on(kept).expect("kept");
    o.shell(|s, _, cx| s.mark_seen_if_watching(cx));
    o.run_jobs();
    assert!(o.cache.thread_follow(root).expect("read").is_none());
    o.shell(|s, _, cx| s.toggle_only_picture(cx));
    let cache = o.cache.clone();
    assert!(o.until(|_| cache.thread_follow(root).expect("read").is_some()));
    assert!(drawn(&mut o));
}

#[gpui::test]
fn going_to_the_chat_leads_to_its_message_box(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    for (place, width, height) in [
        (Some(ChatPlace::Below), 1200.0, 500.0),
        (Some(ChatPlace::Beside), 720.0, 500.0),
        (Some(ChatPlace::Away), 720.0, 500.0),
        (None, 720.0, 800.0),
    ] {
        resize(&mut o, width, height);
        o.shell(|s, _, cx| {
            s.stage_look.chat = place;
            s.composer
                .input
                .update(cx, |input, cx| input.set_text("", cx));
            cx.notify();
        });
        o.shell(|s, window, cx| s.go_to_chat(window, cx));
        o.cx.run_until_parked();
        o.cx.simulate_input("Here");
        let typed = o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
        assert_eq!(typed, "Here", "{place:?} at {width} x {height}");
        assert!(o.shell(|s, _, _| s.watching_large() && s.chat_in_sight()));
    }
}

/// The chat is back for now: the menu still says what's kept, and choosing that again
/// puts the chat away again.
#[gpui::test]
fn the_menu_ticks_what_is_kept(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    large_and_tiles(&mut o, |o| {
        put(o, ChatPlace::Away);
        o.shell(|s, window, cx| s.go_to_chat(window, cx));
        o.cx.run_until_parked();
        assert!(o.shell(|s, _, _| s.chat_in_sight()));
        assert_eq!(o.shell(|s, _, _| s.stage_look.chat), Some(ChatPlace::Away));
        o.shell(|s, window, cx| {
            let at = point(px(500.0), px(300.0));
            s.chat_place_menu.open_at((), at, window, cx);
            cx.notify();
        });
        o.cx.run_until_parked();
        let ticked: Vec<_> = (tree(o.cx).nodes.iter())
            .filter(|n| n.toggled.as_deref() == Some("True"))
            .filter_map(|n| n.label.clone())
            .collect();
        assert!(
            ticked.iter().any(|l| l == named(ChatPlace::Away)),
            "{ticked:?}"
        );
        o.shell(|s, window, cx| s.chat_place_menu.close(window, cx));
        put(o, ChatPlace::Away);
        assert_eq!(is(o), Some(Chat::Away));
    });
}

/// Escape throws nothing away that you can't see.
#[gpui::test]
fn escape_leaves_what_you_were_writing(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    large_and_tiles(&mut o, |o| {
        put(o, ChatPlace::Below);
        o.shell(|s, window, cx| {
            let ann = anns(s);
            s.start_edit(ComposeTarget::Channel, &ann, window, cx);
            s.start_reply(ComposeTarget::Channel, &ann, window, cx);
        });
        assert!(o.shell(|s, _, _| s.editing.is_some()));
        put(o, ChatPlace::Away);
        o.press("escape");
        o.press("escape");
        o.cx.run_until_parked();
        let (edits, replies) =
            o.shell(|s, _, _| (s.editing.is_some(), s.composer.replying_to().is_some()));
        assert!(edits && replies, "{edits} {replies}");
        // In sight again, it does what it always did.
        put(o, ChatPlace::Below);
        o.press("escape");
        assert!(!o.shell(|s, _, _| s.editing.is_some()));
        o.press("escape");
        assert!(!o.shell(|s, _, _| s.composer.replying_to().is_some()));
    });
}

#[gpui::test]
fn the_keys_come_back_with_the_chat(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    large_and_tiles(&mut o, |o| {
        put(o, ChatPlace::Below);
        o.shell(|s, window, cx| s.focus_composer(window, cx));
        o.cx.run_until_parked();
        put(o, ChatPlace::Away);
        assert!(!has_keys(o, ComposeTarget::Channel));
        put(o, ChatPlace::Below);
        assert!(has_keys(o, ComposeTarget::Channel));
    });
}

#[gpui::test]
fn the_details_button_is_there_where_details_can_be(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let button = |o: &mut Opened<'_>| shows(o, "toggle-details");
    put(&mut o, ChatPlace::Below);
    assert!(!button(&mut o), "with something large");
    let kept = o.shell(|s, _, _| s.left_at.details_open);
    o.shell(|s, _, cx| s.toggle_details(cx));
    assert_eq!(
        o.shell(|s, _, _| s.left_at.details_open),
        kept,
        "nor by its keys"
    );
    o.shell(|s, _, cx| s.back_beside_the_others(cx));
    for (place, there) in [
        (ChatPlace::Below, true),
        (ChatPlace::Beside, false),
        (ChatPlace::Away, true),
    ] {
        put(&mut o, place);
        assert_eq!(button(&mut o), there, "{place:?}");
    }
    resize(&mut o, 860.0, 800.0);
    assert!(!button(&mut o), "too narrow for them");
}

/// Where the button of the chat has no room, More says what waits, and so does its row.
#[gpui::test]
fn the_narrowest_bar_says_what_waits(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    read_all(&mut o);
    o.shell(|s, _, cx| s.back_beside_the_others(cx));
    resize(&mut o, crate::NARROWEST_WINDOW, 800.0);
    assert!(!shows(&mut o, "chat-place"), "it's in More");
    assert!(tree(o.cx).has("Button", "More"));
    put(&mut o, ChatPlace::Away);
    arrives(&mut o, 2);
    assert!(tree(o.cx).has("Button", "More, the chat is away, 1 unread"));
    assert!(shows(&mut o, "chat-unread"));
    let more = o.cx.debug_bounds("stage-more").expect("More").center();
    press(&mut o, more, 1);
    let rows = tree(o.cx);
    let chat =
        (rows.nodes.iter()).find(|n| n.label.as_deref().is_some_and(|l| l.starts_with("Chat")));
    let says = format!("{:?}", chat.expect("its row"));
    assert!(says.contains("1 unread"), "{says}");
}

/// A few points of height more never cost the picture much.
#[gpui::test]
fn what_is_large_grows_with_the_window(cx: &mut TestAppContext) {
    let mut o = watching(cx, 860.0);
    for place in [ChatPlace::Below, ChatPlace::Beside] {
        put(&mut o, place);
        let mut before: Option<f32> = None;
        for height in (400..900).step_by(20) {
            resize(&mut o, 860.0, height as f32);
            let large = o.cx.debug_bounds("large-stage").expect("large");
            let high = f32::from(large.size.height);
            let less = before.map_or(0.0, |before| before - high);
            assert!(less <= 41.0, "{place:?}: {less} less at {height}");
            before = Some(high);
        }
    }
}
