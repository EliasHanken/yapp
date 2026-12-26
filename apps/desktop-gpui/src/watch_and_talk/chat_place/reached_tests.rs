//! What you go to is really reached: not behind an open thread, not read before you saw it,
//! and no key does anything in a message box nobody sees.

use gpui::{Context, TestAppContext, Window};
use yapp_client_core::cache::DirectView;
use yapp_client_core::call::ChatPlace;
use yapp_domain::{ChannelId, MessageId, Seq, UserId};
use yapp_protocol::http::MessageDto;

use super::asked_tests::{anns, arrives, has_keys, read_all, rooms};
use super::shell_tests::{is, large_and_tiles, put, resize};
use super::{Chat, Shell};
use crate::a11y_tree::tree;
use crate::composer::ComposeTarget;
use crate::notifications::rules::Click;
use crate::search::{Reply, SearchEvent, Target};
use crate::shell::ModalKind;
use crate::shell_fixture::{Opened, message, person, seq};
use crate::watch_and_talk::tests::{seat, watching};

type Goes = fn(&mut Shell, ChannelId, MessageId, &mut Window, &mut Context<Shell>);

/// More than fit on the screen.
const MANY: i64 = 60;

/// Messages reach the call's channel, which you've never read.
fn never_read(o: &mut Opened<'_>) {
    let [lounge, _] = rooms(o);
    let ann = person("Ann");
    let said = (2..=MANY).map(|n| message(lounge, n, &ann, "One\nof\nmany\nmessages"));
    let kept = o.cache.apply_messages(said.collect());
    o.rt.block_on(kept).expect("kept");
    o.shell(|s, _, cx| {
        s.refresh_unread(lounge);
        s.refresh_list();
        cx.notify();
    });
}

fn unread(o: &mut Opened<'_>) -> i64 {
    let [lounge, _] = rooms(o);
    o.shell(|s, _, _| i64::from(s.client.unread(lounge).expect("counted")))
}

/// While an old message is fetched, the newest are drawn: that doesn't read all before them.
#[gpui::test]
fn whats_fetched_reads_nothing_you_havent_seen(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let [lounge, _] = rooms(&mut o);
    put(&mut o, ChatPlace::Away);
    never_read(&mut o);
    o.bring_to_front();
    let ways: [(&str, Goes); 2] = [
        ("Activity or a pin", |s, channel, message, window, cx| {
            let to = Target::Remote {
                message,
                seq: seq(3),
            };
            s.show_target(channel, to, window, cx)
        }),
        ("search or an event", |s, channel, message, _, cx| {
            s.go_and_read(channel, cx);
            s.reveal_remote(channel, message, seq(3), cx)
        }),
    ];
    for (way, go) in ways {
        put(&mut o, ChatPlace::Away);
        assert_eq!(unread(&mut o), MANY, "{way}: none read while it's away");
        o.shell(|s, window, cx| go(s, lounge, MessageId::new(), window, cx));
        for _ in 0..3 {
            o.run_jobs();
            o.shell(|s, _, cx| {
                s.refresh_unread(lounge);
                cx.notify();
            });
        }
        assert!(o.shell(|s, _, _| s.chat_in_sight()), "{way}");
        assert_eq!(unread(&mut o), MANY, "{way}");
    }
}

/// Ann's message's thread is open with "Yes" in its box; it has the chat's place.
fn in_a_thread(o: &mut Opened<'_>) {
    o.shell(|s, window, cx| {
        let root = anns(s);
        s.open_thread(&root, window, cx);
        let thread = s.composer(ComposeTarget::Thread).expect("open");
        thread
            .input
            .clone()
            .update(cx, |input, cx| input.set_text("Yes", cx));
    });
    o.cx.run_until_parked();
    assert!(o.shell(|s, _, _| s.thread_in_sight() && !s.chat_in_sight()));
}

#[gpui::test]
fn a_thread_makes_room_for_what_you_go_to(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let [lounge, _] = rooms(&mut o);
    let ann = o.shell(|s, _, _| anns(s).id.expect("sent"));
    let ways: [(&str, Goes); 5] = [
        ("a notification", |s, channel, _, _, cx| {
            s.notification_clicked(Click::Open(channel), cx)
        }),
        ("a pin", |s, channel, _, window, cx| {
            let to = Target::Local(anns(s).local_id);
            s.show_target(channel, to, window, cx)
        }),
        ("one the server told of", |s, channel, message, _, cx| {
            s.reveal_remote(channel, message, seq(1), cx)
        }),
        ("one to be fetched", |s, channel, _, _, cx| {
            s.reveal_remote(channel, MessageId::new(), seq(9), cx)
        }),
        ("the chat", |s, _, _, window, cx| s.go_to_chat(window, cx)),
    ];
    let places = [
        (ChatPlace::Beside, 1200.0),
        (ChatPlace::Away, 1200.0),
        // Under the call there's room for one of the two.
        (ChatPlace::Below, 720.0),
    ];
    for (place, width) in places {
        resize(&mut o, width, 800.0);
        for (way, go) in ways {
            put(&mut o, place);
            in_a_thread(&mut o);
            o.shell(|s, window, cx| go(s, lounge, ann, window, cx));
            o.cx.run_until_parked();
            let at = format!("{way}, {place:?} at {width}");
            assert!(o.shell(|s, _, _| s.chat_in_sight()), "{at}");
            // What you wrote there is kept.
            o.shell(|s, window, cx| {
                let root = anns(s);
                s.open_thread(&root, window, cx);
                let thread = s.composer(ComposeTarget::Thread).expect("open");
                assert_eq!(thread.input.read(cx).text(), "Yes", "{at}");
                s.close_thread(window, cx);
            });
        }
    }
}

#[gpui::test]
fn going_from_a_thread_to_the_chat_you_write_there(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    in_a_thread(&mut o);
    o.shell(|s, window, cx| s.go_to_chat(window, cx));
    o.cx.run_until_parked();
    assert!(has_keys(&mut o, ComposeTarget::Channel));
    o.cx.simulate_input("Here");
    let typed = o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
    assert_eq!(typed, "Here");
}

#[gpui::test]
fn what_you_catch_up_on_isnt_behind_a_thread(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    read_all(&mut o);
    in_a_thread(&mut o);
    arrives(&mut o, 2);
    o.shell(|s, window, cx| s.catch_up(window, cx));
    assert!(o.shell(|s, _, _| s.chat_in_sight()));
    assert_eq!(
        o.shell(|s, _, _| s.new_after),
        Some(seq(1)),
        "with the line"
    );
}

/// Beside a chat that has room for both, and for a reply in it, the thread stays.
#[gpui::test]
fn a_thread_stays_where_it_hides_nothing(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let [lounge, _] = rooms(&mut o);
    let ann = o.shell(|s, _, _| anns(s).id.expect("sent"));
    let reply = MessageDto {
        thread_root: Some(ann),
        thread_seq: Some(seq(1)),
        seq: None,
        ..message(lounge, 2, &person("Ann"), "And then?")
    };
    let id = reply.id;
    let kept = o.cache.apply_messages(vec![reply]);
    o.rt.block_on(kept).expect("kept");
    in_a_thread(&mut o);
    let open = |o: &mut Opened<'_>| o.shell(|s, _, _| s.thread_in_sight());
    for alone in [false, true] {
        let ways: [(&str, Goes); 2] = [
            ("a jump", |s, channel, reply, window, cx| {
                let root = s.thread.as_ref().expect("open").root;
                let reply = Reply::Server(reply);
                s.show_target(channel, Target::InThread { root, reply }, window, cx)
            }),
            ("its reminder", |s, channel, _, _, cx| {
                let root = s.thread.as_ref().map(|t| t.root);
                s.go_and_read_in(channel, root, cx)
            }),
        ];
        for (way, go) in ways {
            if alone {
                o.shell(|s, _, cx| s.toggle_only_picture(cx));
                assert!(!open(&mut o));
            }
            o.shell(|s, window, cx| go(s, lounge, id, window, cx));
            o.cx.run_until_parked();
            assert!(open(&mut o), "{way}, alone: {alone}");
        }
    }
    // Without a call there's room beside the chat.
    o.shell(|s, _, cx| {
        s.client.pretend_in_voice(lounge, vec![]);
        s.enlarged_share = None;
        cx.notify();
    });
    put(&mut o, ChatPlace::Below);
    resize(&mut o, 1400.0, 800.0);
    assert!(o.shell(|s, _, _| s.chat_in_sight()));
    o.shell(|s, _, cx| s.notification_clicked(Click::Open(lounge), cx));
    assert!(open(&mut o));
}

/// "Message" and everything else that opens a conversation shows it, also from its call.
#[gpui::test]
fn a_conversation_you_open_is_there(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let [lounge, _] = rooms(&mut o);
    let ways: [(&str, Goes); 5] = [
        ("Message", |s, channel, _, _, cx| {
            s.show_conversation(channel, cx)
        }),
        ("a friend", |s, channel, _, _, cx| {
            let friend = person("Ann");
            let user: UserId = friend.id;
            let before = std::mem::replace(
                &mut s.directs,
                vec![DirectView {
                    id: channel,
                    others: vec![friend],
                    latest_seq: Seq::ZERO,
                    unread: 0,
                    muted: false,
                    muted_until: None,
                }],
            );
            s.message_friend(user, cx);
            s.directs = before;
        }),
        ("search", |s, channel, _, window, cx| {
            s.toggle_search(window, cx);
            let search = s.search_overlay().expect("open");
            search.update(cx, |_, cx| {
                cx.emit(SearchEvent::Open {
                    channel,
                    message: None,
                })
            });
        }),
        ("New conversation", |s, channel, _, window, cx| {
            s.new_direct(window, cx);
            let dialog = s.modal_view::<crate::new_direct::NewDirectDialog>(ModalKind::NewDirect);
            dialog.expect("open").update(cx, |_, cx| {
                cx.emit(crate::new_direct::NewDirectEvent::Opened(channel))
            });
        }),
        ("a member's menu", |s, channel, _, window, cx| {
            let chose = crate::running::RunEvent::OpenDirect(channel);
            s.run_leads_to(&chose, window, cx)
        }),
    ];
    large_and_tiles(&mut o, |o| {
        for (way, go) in ways {
            put(o, ChatPlace::Away);
            o.shell(|s, window, cx| go(s, lounge, MessageId::new(), window, cx));
            o.cx.run_until_parked();
            assert_eq!(o.shell(|s, _, _| s.channel), Some(lounge));
            assert!(o.shell(|s, _, _| s.chat_in_sight()), "{way}");
        }
    });
}

/// Puts the message box out of sight in every way there is, and says which.
fn hidden(o: &mut Opened<'_>, mut each: impl FnMut(&mut Opened<'_>, &str)) {
    put(o, ChatPlace::Away);
    each(o, "away");
    put(o, ChatPlace::Beside);
    o.shell(|s, window, cx| s.focus_composer(window, cx));
    o.shell(|s, _, cx| s.toggle_only_picture(cx));
    o.cx.run_until_parked();
    assert_eq!(is(o), Some(Chat::Away));
    each(o, "a picture alone");
}

#[gpui::test]
fn attaching_shows_where_the_file_goes(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.bring_to_front();
    hidden(&mut o, |o, how| {
        o.cx.dispatch_action(crate::shell::AttachFiles);
        o.cx.run_until_parked();
        assert!(o.shell(|s, _, _| s.chat_in_sight()), "{how}");
        assert!(has_keys(o, ComposeTarget::Channel), "{how}");
    });
    in_a_thread(&mut o);
    o.shell(|s, _, cx| s.toggle_only_picture(cx));
    o.cx.run_until_parked();
    o.cx.dispatch_action(crate::shell::AttachFiles);
    o.cx.run_until_parked();
    assert!(o.shell(|s, _, _| s.thread_in_sight()), "a thread's");
    assert!(has_keys(&mut o, ComposeTarget::Thread));
}

#[gpui::test]
fn the_actions_are_over_a_message_box_you_see(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let drawn = |o: &mut Opened<'_>| {
        let nodes = tree(o.cx).nodes;
        let says = |l: &String| l.starts_with("Search actions");
        nodes.iter().any(|n| n.label.as_ref().is_some_and(says))
    };
    hidden(&mut o, |o, how| {
        o.cx.dispatch_action(crate::shell::ToggleActions);
        o.cx.run_until_parked();
        assert!(o.shell(|s, _, _| s.actions.is_some()), "{how}");
        assert!(drawn(o), "{how}");
        o.press("escape");
        o.cx.run_until_parked();
        assert!(has_keys(o, ComposeTarget::Channel), "{how}");
    });
    // They go with it, or they'd have the keys though nobody sees them.
    o.cx.dispatch_action(crate::shell::ToggleActions);
    o.cx.run_until_parked();
    o.shell(|s, _, cx| s.toggle_only_picture(cx));
    o.cx.run_until_parked();
    assert!(o.shell(|s, _, _| s.picture_alone() && s.actions.is_none()));
    o.cx.simulate_keystrokes("cmd-shift-f");
    o.cx.run_until_parked();
    assert!(!o.shell(|s, _, _| s.picture_alone()), "the keys work");
}

/// ⇧⌘T while you answer someone says where the answer goes: you see it change.
#[gpui::test]
fn where_an_answer_goes_changes_in_sight(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.shell(|s, window, cx| {
        s.client.pretend_server_has_threads(true);
        let ann = anns(s);
        s.start_reply(ComposeTarget::Channel, &ann, window, cx);
    });
    let in_thread = |o: &mut Opened<'_>| {
        o.shell(|s, _, _| {
            let answer = s.composer.replying_to().expect("answering");
            answer.thread_root().is_some()
        })
    };
    hidden(&mut o, |o, how| {
        let before = in_thread(o);
        o.cx.dispatch_action(crate::shell::ThreadOnLast);
        o.cx.run_until_parked();
        assert_ne!(in_thread(o), before, "{how}");
        assert!(o.shell(|s, _, _| s.chat_in_sight()), "{how}");
    });
}

/// With a reply unread in the open thread under a picture alone, `back` has it in sight: it's
/// read, as when you open it.
fn read_once_its_back(cx: &mut TestAppContext, back: Goes) {
    let mut o = watching(cx, 1200.0);
    let [lounge, _] = rooms(&mut o);
    let root = o.shell(|s, window, cx| {
        assert!(!s.window_active, "opening it reads nothing");
        let root = anns(s);
        s.open_thread(&root, window, cx);
        s.toggle_only_picture(cx);
        root.id.expect("sent")
    });
    o.bring_to_front();
    let reply = MessageDto {
        thread_root: Some(root),
        thread_seq: Some(seq(1)),
        seq: None,
        ..message(lounge, 2, &person("Ann"), "And then?")
    };
    let kept = o.cache.apply_messages(vec![reply]);
    o.rt.block_on(kept).expect("kept");
    o.run_jobs();
    let cache = o.cache.clone();
    let read = move || cache.thread_follow(root).expect("read").is_some();
    assert!(!read(), "not while it's hidden");
    o.shell(|s, window, cx| back(s, lounge, root, window, cx));
    o.cx.run_until_parked();
    assert!(o.shell(|s, _, _| s.thread_in_sight()));
    assert!(o.until(|_| read()));
}

#[gpui::test]
fn a_thread_is_read_once_the_share_over_it_ends(cx: &mut TestAppContext) {
    read_once_its_back(cx, |s, channel, _, _, cx| {
        let yours = seat(channel, s.client.user_id(), false);
        s.client.pretend_in_voice(channel, vec![yours]);
        cx.notify();
    });
}

#[gpui::test]
fn a_thread_you_open_again_is_read(cx: &mut TestAppContext) {
    read_once_its_back(cx, |s, _, _, window, cx| {
        let root = anns(s);
        s.open_thread(&root, window, cx)
    });
}
