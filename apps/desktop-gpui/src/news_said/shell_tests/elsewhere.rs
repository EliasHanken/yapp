//! Replies in the open thread and posts of the open forum, said as messages are.

use yapp_domain::{ChannelMedium, MessageId};
use yapp_protocol::forum::ForumPostDto;
use yapp_protocol::http::ThreadDto;

use super::*;

/// #general with the thread under Mira's last message open, which has `count` replies.
fn with_thread(cx: &mut TestAppContext, count: i64) -> (General<'_>, MessageId) {
    let mut g = general(cx, 1);
    let asked = g.mira(2);
    let root = asked.id;
    g.o.shell(|s, _, _| s.client.pretend_server_has_threads(true));
    let replies = (1..=count).map(|n| g.reply(root, n));
    g.come(std::iter::once(asked).chain(replies).collect());
    // Said, and nothing waits for it any more.
    g.wait();
    g.wait();
    g.o.shell(|s, window, cx| {
        let row = s.list.as_mut().and_then(|list| list.row(1));
        s.open_thread(&row.expect("a message"), window, cx);
    });
    g.fetched();
    assert_eq!(g.said(), None, "what was there when it opened is no news");
    (g, root)
}

/// #general as a forum, with one post.
fn forum(cx: &mut TestAppContext) -> General<'_> {
    let mut g = general(cx, 0);
    let general = g.general;
    g.o.shell(|s, _, cx| {
        let mut channels = s.workspaces.iter_mut().flat_map(|w| &mut w.channels);
        let channel = channels.find(|c| c.id == general).expect("it's there");
        channel.medium = ChannelMedium::Forum;
        s.open_forum(general, cx);
    });
    g.fetched();
    g.come(vec![g.post(1)]);
    g.wait();
    g.wait();
    assert_eq!(g.said(), None);
    g
}

impl General<'_> {
    /// Mira's `n`th reply under `root`.
    fn reply(&self, root: MessageId, n: i64) -> MessageDto {
        MessageDto {
            thread_root: Some(root),
            thread_seq: Some(seq(n)),
            seq: None,
            body: format!("reply {n}"),
            ..self.mira(1)
        }
    }

    /// Mira's `n`th post.
    fn post(&self, n: i64) -> MessageDto {
        let post = self.mira(n);
        MessageDto {
            forum_post: Some(ForumPostDto {
                title: Some(format!("Post {n}")),
                last_activity_at: post.created_at,
            }),
            ..post
        }
    }

    /// `replies` come under `root`, as the client tells of them.
    fn answered(&mut self, root: MessageId, replies: Vec<MessageDto>) {
        let too = replies.iter().any(|reply| reply.seq.is_some());
        let cache = self.o.cache.clone();
        (self.o.rt.block_on(cache.apply_messages(replies))).unwrap();
        if too {
            self.changed();
        }
        self.thread_changed(root);
    }

    fn thread_changed(&mut self, root: MessageId) {
        let channel_id = self.general;
        self.o.shell(|s, _, cx| {
            s.on_event(Some(ClientEvent::ThreadChanged { channel_id, root }), cx);
        });
    }

    /// What a thread or a forum asked the server for as it opened was answered.
    fn fetched(&mut self) {
        for _ in 0..200 {
            self.o.run_jobs();
            let waits = self.o.shell(|s, _, _| {
                let thread = (s.thread.as_ref()).is_some_and(|t| t.list.moves.catches_up());
                thread || s.forum.as_ref().is_some_and(|f| f.is_loading())
            });
            if !waits {
                return;
            }
        }
        panic!("it's never answered");
    }
}

#[gpui::test]
fn a_reply_in_the_open_thread_is_said_once(cx: &mut TestAppContext) {
    let (mut g, root) = with_thread(cx, 2);
    g.answered(root, vec![g.reply(root, 3)]);
    let row = g.row("reply 3");
    assert!(row.starts_with("Mira, "), "{row}");
    assert_eq!(g.news(), Some(format!("New reply: {row}")));
    for _ in 0..2 {
        g.wait();
        g.thread_changed(root);
        g.changed();
        assert_eq!(g.said(), None);
    }
    // What comes right after one waits for it, and is counted.
    for n in 4..=7 {
        g.answered(root, vec![g.reply(root, n)]);
    }
    assert!(g.news().is_some_and(|said| said.ends_with("reply 4")));
    g.wait();
    let newest = g.row("reply 7");
    let rest = format!("3 new replies. The newest: {newest}");
    assert_eq!(g.news(), Some(rest));
}

#[gpui::test]
fn the_first_reply_of_all_is_said_and_one_elsewhere_isnt(cx: &mut TestAppContext) {
    let (mut g, root) = with_thread(cx, 0);
    let elsewhere = MessageId::new();
    g.answered(elsewhere, vec![g.reply(elsewhere, 1)]);
    assert_eq!(g.said(), None, "in a thread that isn't open");
    g.answered(root, vec![g.reply(root, 1)]);
    let row = g.row("reply 1");
    assert_eq!(g.news(), Some(format!("New reply: {row}")));
}

/// It's in both lists, and both say they changed.
#[gpui::test]
fn a_reply_sent_to_the_channel_too_is_said_once(cx: &mut TestAppContext) {
    let (mut g, root) = with_thread(cx, 1);
    let too = MessageDto {
        seq: Some(seq(3)),
        ..g.reply(root, 2)
    };
    g.answered(root, vec![too]);
    let row = g.row("reply 2");
    assert_eq!(g.news(), Some(format!("New reply: {row}")));
    for _ in 0..3 {
        g.wait();
        g.changed();
        assert_eq!(g.said(), None);
    }
    // With the thread closed the channel says it.
    g.o.shell(|s, window, cx| s.close_thread(window, cx));
    g.changed();
    assert_eq!(g.said(), None);
    let too = MessageDto {
        seq: Some(seq(4)),
        ..g.reply(root, 3)
    };
    g.answered(root, vec![too]);
    let row = g.row("reply 3");
    assert_eq!(g.news(), Some(row));
}

#[gpui::test]
fn a_message_and_a_reply_take_turns(cx: &mut TestAppContext) {
    let (mut g, root) = with_thread(cx, 1);
    g.come(vec![g.mira(3)]);
    let row = g.row("message 3");
    assert_eq!(g.news(), Some(row), "a message is said as it always was");
    g.answered(root, vec![g.reply(root, 2)]);
    g.come(vec![g.mira(4)]);
    g.wait();
    let (message, reply) = (g.row("message 4"), g.row("reply 2"));
    let both = format!("{message}\nNew reply: {reply}");
    assert_eq!(g.news(), Some(both), "in one go");
    g.wait();
    assert_eq!(g.said(), None);
}

#[gpui::test]
fn what_keeps_a_channel_quiet_keeps_its_threads_quiet(cx: &mut TestAppContext) {
    let (mut g, root) = with_thread(cx, 0);
    let eve = person("Eve");
    g.o.shell(|s, _, _| s.client.pretend_blocked(eve.id));
    let me = g.o.shell(|s, _, _| s.client.user_id());
    let by = |reply, author| MessageDto { author, ..reply };
    let you = UserDto {
        id: me,
        ..person("You")
    };
    let silent = MessageDto {
        silent: true,
        ..g.reply(root, 3)
    };
    let told = vec![by(g.reply(root, 1), eve), by(g.reply(root, 2), you), silent];
    g.answered(root, told);
    assert_eq!(g.said(), None, "blocked, yours and silent");
    g.status(Presence::DoNotDisturb);
    g.answered(root, vec![g.reply(root, 4)]);
    assert_eq!(g.said(), None, "do not disturb");
    g.status(Presence::Online);
    g.mute();
    g.answered(root, vec![g.reply(root, 5)]);
    assert_eq!(g.said(), None, "muted, and nothing from before either");
    let you = g.o.shell(|s, _, _| s.client.username().to_owned());
    let to_you = MessageDto {
        body: format!("@{you} reply 6"),
        ..g.reply(root, 6)
    };
    g.answered(root, vec![to_you]);
    let row = g.row("reply 6");
    assert_eq!(g.news(), Some(format!("New reply: {row}")), "to you");
}

#[gpui::test]
fn what_a_thread_lacked_isnt_said(cx: &mut TestAppContext) {
    let (mut g, root) = with_thread(cx, 1);
    let summary = ThreadDto {
        root_id: root,
        channel_id: g.general,
        last_seq: seq(3),
        reply_count: 3,
        last_reply_at: g.mira(1).created_at,
        repliers: Vec::new(),
        rev: 1000,
    };
    let kept = g.o.cache.apply_thread(summary);
    assert!(g.o.rt.block_on(kept).unwrap());
    g.changed();
    g.answered(root, vec![g.reply(root, 2), g.reply(root, 3)]);
    g.thread_changed(root);
    assert_eq!(g.said(), None, "you were away");
    g.answered(root, vec![g.reply(root, 4)]);
    let row = g.row("reply 4");
    assert_eq!(g.news(), Some(format!("New reply: {row}")));
}

#[gpui::test]
fn only_a_thread_on_the_screen_says_its_replies(cx: &mut TestAppContext) {
    let (mut g, root) = with_thread(cx, 0);
    for (n, (what, cover)) in (1..).zip(COVERS) {
        g.o.shell(cover);
        g.answered(root, vec![g.reply(root, n)]);
        assert_eq!(g.said(), None, "under {what}");
        g.o.shell(|s, window, cx| s.leave_modal(window, cx));
        g.o.shell(|s, _, _| s.image_viewer = None);
        g.thread_changed(root);
        assert_eq!(g.said(), None, "nor later, after {what}");
    }
}

#[gpui::test]
fn further_up_in_a_thread_you_hear_how_many(cx: &mut TestAppContext) {
    let (mut g, root) = with_thread(cx, 100);
    g.o.shell(|s, _, cx| {
        let thread = s.thread.as_ref().expect("open");
        thread.list.state.scroll_to(ListOffset::default());
        cx.notify();
    });
    g.answered(root, vec![g.reply(root, 101)]);
    assert_eq!(g.news().as_deref(), Some("1 new reply below"));
    g.answered(root, vec![g.reply(root, 102), g.reply(root, 103)]);
    g.wait();
    assert_eq!(g.news().as_deref(), Some("2 new replies below"));
}

/// Sent to the channel too, it isn't sent in either list, and that's said once.
#[gpui::test]
fn a_reply_of_yours_that_isnt_sent_is_said_at_once(cx: &mut TestAppContext) {
    for too in [false, true] {
        let (mut g, root) = with_thread(cx, 1);
        let (me, general) = (g.o.shell(|s, _, _| s.client.user_id()), g.general);
        let cache = g.o.cache.clone();
        let failed = async {
            let (mine, words) = (ClientMessageId::new(), MessageBody::parse("hi").unwrap());
            let you = UserDto {
                id: me,
                ..person("You")
            };
            let queued = match too {
                false => (cache.enqueue_send_in_thread(general, root, mine, words, you, 1)).await,
                true => {
                    (cache.enqueue_reply_also_in_channel(general, root, mine, words, you, 1)).await
                }
            };
            let failed = cache.mark_failed(queued.unwrap(), "Too long.".into());
            failed.await.unwrap();
        };
        g.o.rt.block_on(failed);
        g.thread_changed(root);
        let said = Some(("Assertive".to_owned(), "Not sent: Too long.".to_owned()));
        assert_eq!(g.said(), said, "{too}");
        g.wait();
        g.changed();
        assert_eq!(g.said(), None, "{too}");
        g.o.shell(|s, window, cx| s.close_thread(window, cx));
        g.changed();
        assert_eq!(g.said(), None, "{too}: closed");
    }
}

#[gpui::test]
fn a_post_that_comes_to_the_open_forum_is_said_by_title_and_author(cx: &mut TestAppContext) {
    let mut g = forum(cx);
    g.come(vec![g.post(2)]);
    assert_eq!(g.news().as_deref(), Some("New post: Post 2, by Mira"));
    g.come(vec![g.post(3)]);
    g.come(vec![g.post(4)]);
    g.wait();
    let rest = "2 new posts. The newest: Post 4, by Mira";
    assert_eq!(g.news().as_deref(), Some(rest));
    g.wait();
    g.changed();
    assert_eq!(g.said(), None);
    g.mute();
    g.come(vec![g.post(5)]);
    assert_eq!(g.said(), None, "muted");
}

/// A reply moves its post up, which is no news of the forum's.
#[gpui::test]
fn replies_in_a_forum_are_said_where_their_post_is_open(cx: &mut TestAppContext) {
    let mut g = forum(cx);
    let root =
        g.o.shell(|s, _, _| s.forum.as_ref().and_then(|f| f.posts[0].root.id));
    let root = root.expect("sent");
    g.answered(root, vec![g.reply(root, 1)]);
    assert_eq!(g.said(), None);
    g.o.shell(|s, window, cx| {
        let post = s.forum.as_ref().expect("open").posts[0].root.clone();
        s.open_thread(&post, window, cx);
    });
    g.fetched();
    g.answered(root, vec![g.reply(root, 2)]);
    let row = g.row("reply 2");
    assert_eq!(g.news(), Some(format!("New reply: {row}")));
}
