//! A thread on its way out of its line in the chat and back.

use gpui::{TestAppContext, px, size};
use time::OffsetDateTime;
use yapp_domain::Role;
use yapp_protocol::http::{MessageDto, ThreadDto};

use super::tests::SEEN;
use crate::motion::frames::{a_second, frame};
use crate::shell_fixture::{message, open, person, seq, workspace};

#[gpui::test]
fn a_thread_takes_its_replies_along_on_the_way_back(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Member, &["general"]);
    let channel = home.channels[0].id;
    let (ann, tom) = (person("Ann"), person("Tom"));
    let mut root = message(channel, 1, &ann, "Try the other branch");
    root.thread = Some(ThreadDto {
        root_id: root.id,
        channel_id: channel,
        last_seq: seq(2),
        reply_count: 2,
        last_reply_at: OffsetDateTime::UNIX_EPOCH,
        repliers: vec![tom.clone()],
        rev: 1,
    });
    let reply = |n| MessageDto {
        seq: None,
        thread_root: Some(root.id),
        thread_seq: Some(seq(n)),
        ..message(channel, 1 + n, &tom, "It works there")
    };
    let replies = [reply(1), reply(2)];
    let root_id = root.id;
    let all = std::iter::once(root).chain(replies).collect();
    let mut o = open(cx, vec![home], all);
    o.cx.simulate_resize(size(px(1280.0), px(832.0)));
    a_second(o.cx);
    // The chat has one row, so this is the thread's.
    assert!(o.cx.debug_bounds("text-1").is_none());

    o.shell(|s, window, cx| {
        let root = s.client.message(root_id).unwrap().unwrap();
        s.open_thread(&root, window, cx);
    });
    a_second(o.cx);
    assert!(o.cx.debug_bounds("text-1").is_some());

    SEEN.set(None);
    o.shell(|s, window, cx| s.close_thread(window, cx));
    frame(o.cx);
    assert!(SEEN.get().is_some(), "it's on its way");
    assert!(o.cx.debug_bounds("text-1").is_some(), "with its replies");
    a_second(o.cx);
    assert!(o.cx.debug_bounds("text-1").is_none());
    assert!(o.shell(|s, _, _| s.thread_leaves.is_none()));
}
