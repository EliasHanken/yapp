//! What's red, and how much: on Home, on a community and on what's in your place.

use yapp_domain::{Seq, UserId};
use yapp_protocol::http::ThreadStateDto;
use yapp_protocol::inbox::InboxItemDto;

use super::*;

/// These came, in the channels they're in.
fn come(o: &mut Opened<'_>, said: Vec<MessageDto>) {
    let there: Vec<ChannelId> = said.iter().map(|m| m.channel_id).collect();
    o.rt.block_on(o.cache.apply_messages(said)).expect("kept");
    o.shell(|s, _, cx| {
        for channel_id in there {
            s.on_event(Some(ClientEvent::MessagesChanged { channel_id }), cx);
        }
        cx.notify();
    });
}

/// The server lists these in For you.
fn listed_for_you(o: &mut Opened<'_>, items: Vec<InboxItemDto>) {
    let client = o.shell(|s, _, _| s.client.clone());
    o.rt.block_on(client.pretend_inbox(Some(items)))
        .expect("kept");
    o.shell(|s, _, cx| s.on_event(Some(ClientEvent::InboxChanged), cx));
}

/// You block them, or no more.
fn blocks(o: &mut Opened<'_>, user: UserId, on: bool) {
    o.shell(|s, _, cx| {
        match on {
            true => s.client.pretend_blocked(user),
            false => s.client.pretend_unblocked(user),
        }
        s.on_event(Some(ClientEvent::BlocksChanged), cx);
        cx.notify();
    });
}

/// How many are for you on Home, and on the first community.
fn red(o: &mut Opened<'_>) -> (u32, u32) {
    o.shell(|s, _, _| {
        let there = s.workspaces[0].channels.iter().map(|c| c.mentions);
        (s.waiting_for_you(), there.sum())
    })
}

/// Whether the conversation's row is red.
fn is_red(o: &mut Opened<'_>, conversation: ChannelId) -> bool {
    o.shell(|s, _, _| {
        let mut all = s.directs.iter();
        let direct = all.find(|d| d.id == conversation).expect("there");
        s.waits_in(direct)
    })
}

fn nth(n: i64) -> Seq {
    Seq::try_from(n).expect("a place")
}

fn general(o: &mut Opened<'_>) -> ChannelId {
    o.shell(|s, _, _| s.workspaces[0].channels[0].id)
}

#[gpui::test]
fn ten_messages_are_ten_on_the_row_and_on_home(cx: &mut TestAppContext) {
    let bob = person("Bob");
    let (mut o, directs) = home(cx, std::slice::from_ref(&bob));
    let mut said: Vec<_> = (2..12)
        .map(|n| message(directs[0], n, &bob, "and"))
        .collect();
    // One that was to be quiet isn't among them.
    said.push(MessageDto {
        silent: true,
        ..message(directs[0], 12, &bob, "no hurry")
    });
    come(&mut o, said);
    assert_eq!(red(&mut o), (10, 0));
    o.press(THERE);
    o.shell(|s, window, cx| s.open_friends(window, cx));
    assert_eq!(listed(&mut o), ["Bob, 10 unread"]);
}

#[gpui::test]
fn a_mention_in_a_conversation_isnt_counted_twice(cx: &mut TestAppContext) {
    let (bob, cy) = (person("Bob"), person("Cy"));
    let both = [bob.clone(), cy];
    let (mut o, directs) = home_with(cx, &[&both, &both[..1]]);
    let there = general(&mut o);
    let said = vec![
        message(directs[0], 2, &bob, "@offline here"),
        message(directs[0], 3, &bob, "or not"),
        message(directs[1], 2, &bob, "@offline and here"),
        message(directs[1], 3, &bob, "both of you"),
        message(there, 1, &bob, "@offline and there"),
    ];
    come(&mut o, said.clone());
    let named = [0, 2, 4].map(|n| item(said[n].clone(), InboxKind::Mention));
    listed_for_you(&mut o, named.into());
    assert_eq!(red(&mut o), (5, 1), "four in conversations, one there");
}

#[gpui::test]
fn a_group_with_only_silent_messages_isnt_red(cx: &mut TestAppContext) {
    let both = [person("Bob"), person("Cy")];
    let (mut o, directs) = home_with(cx, &[&both]);
    let quiet = MessageDto {
        silent: true,
        ..message(directs[0], 2, &both[0], "no hurry")
    };
    come(&mut o, vec![quiet]);
    assert_eq!(red(&mut o), (0, 0));
    assert!(!is_red(&mut o, directs[0]));
    assert_eq!(o.shell(|s, _, _| s.directs[0].unread), 1, "new still");
    come(&mut o, vec![message(directs[0], 3, &both[1], "hurry")]);
    assert_eq!(red(&mut o), (1, 0));
    assert!(is_red(&mut o, directs[0]));
}

#[gpui::test]
fn who_you_blocked_gives_no_red_and_does_again_once_you_dont(cx: &mut TestAppContext) {
    let both = [person("Bob"), person("Cy")];
    let (mut o, directs) = home_with(cx, &[&both, &both[..1]]);
    let there = general(&mut o);
    let bob = &both[0];
    let said = vec![
        message(there, 1, bob, "@offline there"),
        message(directs[0], 2, bob, "in the group"),
        message(directs[1], 2, bob, "to you"),
    ];
    come(&mut o, said.clone());
    listed_for_you(&mut o, vec![item(said[0].clone(), InboxKind::Mention)]);
    assert_eq!(red(&mut o), (3, 1));
    blocks(&mut o, bob.id, true);
    // For you is told by itself.
    listed_for_you(&mut o, vec![item(said[0].clone(), InboxKind::Mention)]);
    assert_eq!(red(&mut o), (0, 0));
    assert!(!is_red(&mut o, directs[0]) && !is_red(&mut o, directs[1]));
    // What they write from then on neither, but what somebody else does.
    come(
        &mut o,
        vec![
            message(there, 2, bob, "@offline again"),
            message(directs[0], 3, bob, "again"),
        ],
    );
    assert_eq!(red(&mut o), (0, 0));
    come(&mut o, vec![message(directs[0], 4, &both[1], "hm")]);
    assert_eq!(red(&mut o), (1, 0));
    blocks(&mut o, bob.id, false);
    listed_for_you(&mut o, vec![item(said[0].clone(), InboxKind::Mention)]);
    assert_eq!(red(&mut o).1, 2, "both mentions");
    assert!(is_red(&mut o, directs[1]));
}

/// Without a list from the server either: the counts are this device's own.
#[gpui::test]
fn a_block_counts_by_itself(cx: &mut TestAppContext) {
    let bob = person("Bob");
    let (mut o, directs) = home(cx, std::slice::from_ref(&bob));
    let there = general(&mut o);
    let said = vec![
        message(there, 1, &bob, "@offline there"),
        message(directs[0], 2, &bob, "to you"),
    ];
    come(&mut o, said);
    let reds = |o: &mut Opened<'_>| (red(o).1, is_red(o, directs[0]));
    assert_eq!(reds(&mut o), (1, true));
    blocks(&mut o, bob.id, true);
    assert_eq!(reds(&mut o), (0, false));
    blocks(&mut o, bob.id, false);
    assert_eq!(reds(&mut o), (1, true));
}

#[gpui::test]
fn requests_from_who_you_blocked_dont_wait(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx, &[]);
    let (ola, me) = (person("Ola"), o.shell(|s, _, _| s.client.user()));
    let mut friends = crate::friends::no_lists();
    (friends.incoming).push(crate::friends::tests::incoming(&ola));
    let request = serde_json::json!([{
        "id": ChannelId::new(), "members": [me, ola],
        "latest_seq": 1,
        "latest": { "author_id": ola.id, "text": "hi", "sent_at": "2026-01-01T00:00:00Z" },
    }]);
    let request = serde_json::from_value(request).expect("a request");
    o.shell(|s, _, cx| {
        s.client.pretend_friends(friends);
        s.client.pretend_dm_requests(request);
        s.friends_changed(cx);
        s.requests_changed(cx);
    });
    let waiting =
        |o: &mut Opened<'_>| o.shell(|s, _, _| (s.friend_requests_waiting(), s.requests_waiting()));
    assert_eq!(waiting(&mut o), (1, 1));
    blocks(&mut o, ola.id, true);
    assert_eq!(waiting(&mut o), (0, 0));
    blocks(&mut o, ola.id, false);
    assert_eq!(waiting(&mut o), (1, 1));
}

/// It's in the channel too, where it's unread still.
#[gpui::test]
fn a_reply_read_in_its_thread_is_red_no_more(cx: &mut TestAppContext) {
    let bob = person("Bob");
    let (mut o, _) = home(cx, &[]);
    let there = general(&mut o);
    let root = message(there, 1, &bob, "lunch?");
    let reply = MessageDto {
        thread_root: Some(root.id),
        thread_seq: Some(nth(1)),
        ..message(there, 2, &bob, "@offline you too?")
    };
    come(&mut o, vec![root.clone(), reply]);
    assert_eq!(red(&mut o).1, 1);
    let cache = o.cache.clone();
    o.rt.block_on(cache.mark_thread_read_to_newest(root.id))
        .expect("read");
    o.shell(|s, _, cx| s.on_event(Some(ClientEvent::ThreadFollowsChanged), cx));
    assert_eq!(red(&mut o).1, 0);
    assert_eq!(
        o.shell(|s, _, _| s.workspaces[0].channels[0].unread),
        2,
        "unread there still"
    );
}

#[gpui::test]
fn an_answer_in_your_thread_thats_in_the_group_too_counts_once(cx: &mut TestAppContext) {
    let both = [person("Bob"), person("Cy")];
    let (mut o, directs) = home_with(cx, &[&both]);
    let me = o.shell(|s, _, _| s.client.user());
    let root = message(directs[0], 2, &me, "lunch?");
    let answer = |n: i64, in_group: bool| MessageDto {
        seq: in_group.then(|| nth(n + 2)),
        thread_root: Some(root.id),
        thread_seq: Some(nth(n)),
        ..message(directs[0], n + 2, &both[0], "yes")
    };
    come(&mut o, vec![root.clone(), answer(1, true)]);
    let follows = ThreadStateDto {
        channel_id: directs[0],
        root_id: root.id,
        following: true,
        read_seq: nth(0),
    };
    let cache = o.cache.clone();
    o.rt.block_on(cache.apply_thread_state(follows))
        .expect("followed");
    listed_for_you(&mut o, Vec::new());
    let listed = |o: &mut Opened<'_>| o.shell(|s, _, _| s.client.inbox().number());
    assert_eq!((listed(&mut o), red(&mut o).0), (1, 1));
    // One that's only in the thread is told nowhere else.
    come(&mut o, vec![answer(2, false)]);
    listed_for_you(&mut o, Vec::new());
    assert_eq!((listed(&mut o), red(&mut o).0), (1, 2));
}

#[gpui::test]
fn a_changed_thread_counts_its_own_channel_again_and_no_other(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx, &[]);
    let there = general(&mut o);
    let counts = o.shell(|s, _, cx| {
        // Numbers the cache doesn't have: one that's counted again goes.
        for c in &mut s.workspaces[0].channels {
            c.mentions = 7;
        }
        let root = yapp_domain::MessageId::new();
        let channel_id = there;
        s.on_event(Some(ClientEvent::ThreadChanged { channel_id, root }), cx);
        [0, 1].map(|n| s.workspaces[0].channels[n].mentions)
    });
    assert_eq!(counts, [0, 7]);
}
