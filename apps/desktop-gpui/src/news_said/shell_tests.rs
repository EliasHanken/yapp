//! What a screen reader says of what comes to the open channel, in the shell.

use std::collections::BTreeMap;
use std::time::Duration;

use gpui::{ListOffset, TestAppContext};
use time::OffsetDateTime;
use yapp_client_core::call::YourCamera;
use yapp_client_core::{ClientError, ClientEvent, ConnectionState, NotificationPrefs, SayMessages};
use yapp_domain::{ChannelId, ClientMessageId, MessageBody, Presence, Role};
use yapp_protocol::http::{MessageDto, UserDto};

use super::PAUSE;
use crate::a11y_tree;
use crate::shell_fixture::{COVERS, Opened, message, open, person, seq, workspace};

mod elsewhere;

/// A window in front on #general, where Mira wrote `count` messages, with Mira, and a
/// screen reader on.
struct General<'a> {
    o: Opened<'a>,
    general: ChannelId,
    other: ChannelId,
    mira: UserDto,
}

fn general(cx: &mut TestAppContext, count: i64) -> General<'_> {
    let g = unheard(cx, count);
    a11y_tree::tree(g.o.cx);
    g
}

/// The same without a screen reader, until something looks at the tree.
fn unheard(cx: &mut TestAppContext, count: i64) -> General<'_> {
    let home = workspace("Home", Role::Member, &["general", "other"]);
    let (general, other) = (home.channels[0].id, home.channels[1].id);
    let mira = person("Mira");
    let there = (1..=count).map(|n| message(general, n, &mira, &format!("message {n}")));
    let mut o = open(cx, vec![home], there.collect());
    o.shell(|s, _, cx| {
        s.window_active = true;
        s.client.pretend_online();
        s.connection_is(ConnectionState::Online, cx);
    });
    General {
        o,
        general,
        other,
        mira,
    }
}

impl General<'_> {
    /// Mira's `n`th message.
    fn mira(&self, n: i64) -> MessageDto {
        message(self.general, n, &self.mira, &format!("message {n}"))
    }

    /// Mira's `n`th message, which mentions you.
    fn mention(&mut self, n: i64) -> MessageDto {
        let you = self.o.shell(|s, _, _| s.client.username().to_owned());
        message(self.general, n, &self.mira, &format!("@{you} message {n}"))
    }

    fn mute(&mut self) {
        let general = self.general;
        self.o.shell(|s, _, _| {
            let mut channels = s.workspaces.iter_mut().flat_map(|w| &mut w.channels);
            let channel = channels.find(|c| c.id == general);
            channel.expect("it's there").muted = true;
        });
    }

    fn choose(&mut self, say_messages: SayMessages) {
        let client = self.o.shell(|s, _, _| s.client.clone());
        let prefs = NotificationPrefs {
            say_messages,
            ..client.notification_prefs()
        };
        let kept = client.set_notification_prefs(prefs);
        self.o.rt.block_on(kept).unwrap();
    }

    /// You write "hi", which waits to be sent.
    fn write(&mut self) -> i64 {
        let you = person("You");
        let me = self.o.shell(|s, _, _| s.client.user_id());
        let (cache, general) = (self.o.cache.clone(), self.general);
        let queued = self.o.rt.block_on(async {
            let (mine, me) = (ClientMessageId::new(), UserDto { id: me, ..you });
            let words = MessageBody::parse("hi").unwrap();
            cache.enqueue_send(general, mine, words, me, 1).await
        });
        queued.unwrap()
    }

    fn status(&mut self, presence: Presence) {
        (self.o).shell(|s, _, _| s.client.pretend_my_status(presence, None));
    }

    /// `messages` come, all at once.
    fn come(&mut self, messages: Vec<MessageDto>) {
        let cache = self.o.cache.clone();
        (self.o.rt.block_on(cache.apply_messages(messages))).unwrap();
        self.changed();
    }

    fn changed(&mut self) {
        let channel_id = self.general;
        (self.o)
            .shell(|s, _, cx| s.on_event(Some(ClientEvent::MessagesChanged { channel_id }), cx));
    }

    /// The line there is to say now, and how soon.
    fn said(&mut self) -> Option<(String, String)> {
        let tree = a11y_tree::tree(self.o.cx);
        let mut line = (tree.with_role("Label").into_iter())
            .filter_map(|n| Some((n.live.clone()?, n.label.clone().or(n.value.clone())?)));
        let said = line.next();
        assert_eq!(line.next(), None, "one line at a time");
        said
    }

    /// What's said politely now, or nothing.
    fn news(&mut self) -> Option<String> {
        let (live, words) = self.said()?;
        assert_eq!(live, "Polite", "{words}");
        Some(words)
    }

    fn wait(&mut self) {
        self.o.cx.executor().advance_clock(PAUSE);
        self.o.cx.run_until_parked();
    }

    /// The name of the row that shows `body`.
    fn row(&mut self, body: &str) -> String {
        let tree = a11y_tree::tree(self.o.cx);
        let mut rows = tree.with_role("ListItem").into_iter();
        let name = rows.find_map(|n| n.label.clone().filter(|l| l.ends_with(body)));
        name.unwrap_or_else(|| panic!("no row says {body}"))
    }
}

#[gpui::test]
fn a_message_that_comes_is_said_once_as_its_row_names_it(cx: &mut TestAppContext) {
    let mut g = general(cx, 3);
    assert_eq!(g.said(), None, "what was there when it opened is no news");
    g.come(vec![g.mira(4)]);
    let row = g.row("message 4");
    assert!(row.starts_with("Mira, "), "{row}");
    assert_eq!(g.news(), Some(row));
    g.wait();
    assert_eq!(g.said(), None, "it isn't left in the window");
    g.changed();
    assert_eq!(g.said(), None);
}

#[gpui::test]
fn your_own_message_isnt_said(cx: &mut TestAppContext) {
    let mut g = general(cx, 1);
    let me = g.o.shell(|s, _, _| s.client.user_id());
    let you = UserDto {
        id: me,
        ..person("You")
    };
    g.come(vec![message(g.general, 2, &you, "mine")]);
    assert_eq!(g.said(), None);
}

#[gpui::test]
fn an_edit_and_a_deletion_say_nothing_more(cx: &mut TestAppContext) {
    let mut g = general(cx, 1);
    let new = g.mira(2);
    g.come(vec![new.clone()]);
    g.wait();
    let edited = MessageDto {
        body: "something else".into(),
        edited_at: Some(OffsetDateTime::now_utc()),
        rev: 1,
        ..new.clone()
    };
    g.come(vec![edited]);
    assert!(g.row("something else").contains("edited"), "it's shown");
    assert_eq!(g.said(), None, "edited");
    // One that's deleted while it waits its turn is never said.
    let (third, fourth) = (g.mira(3), g.mira(4));
    g.come(vec![third]);
    g.come(vec![fourth.clone()]);
    g.come(vec![MessageDto {
        body: String::new(),
        deleted: true,
        rev: 1,
        ..fourth
    }]);
    g.wait();
    assert_eq!(g.said(), None, "deleted");
}

#[gpui::test]
fn what_comes_right_after_waits_and_is_said_in_one_go(cx: &mut TestAppContext) {
    let mut g = general(cx, 1);
    for n in 2..=4 {
        g.come(vec![g.mira(n)]);
    }
    let first = g.row("message 2");
    assert_eq!(g.news(), Some(first));
    g.wait();
    let newest = g.row("message 4");
    let rest = format!("2 new messages. The newest: {newest}");
    assert_eq!(g.news(), Some(rest));
    g.wait();
    assert_eq!(g.said(), None);
}

/// Before, all 30 were read out by name.
#[gpui::test]
fn a_steady_flow_is_counted_and_said_less_and_less_often(cx: &mut TestAppContext) {
    let mut g = general(cx, 1);
    let second = Duration::from_secs(1);
    let mut said: Vec<(u64, String)> = Vec::new();
    for at in 0..100 {
        if at < 30 {
            g.come(vec![g.mira(at as i64 + 2)]);
        }
        let now = g.news();
        if let Some(words) = now.filter(|now| said.last().is_none_or(|(_, last)| last != now)) {
            said.push((at, words));
        }
        g.o.cx.executor().advance_clock(second);
        g.o.cx.run_until_parked();
    }
    let when: Vec<u64> = said.iter().map(|(at, _)| *at).collect();
    assert!(said.len() <= 5, "{said:#?}");
    let gaps: Vec<u64> = when.windows(2).map(|two| two[1] - two[0]).collect();
    assert!(gaps.is_sorted(), "longer each time: {when:?}");
    let counted: u32 = (said[1..].iter())
        .map(|(_, words)| {
            let many = words.split_once(" new messages. The newest: Mira, ");
            many.expect(words).0.parse::<u32>().expect("a number")
        })
        .sum();
    assert_eq!(counted + 1, 30, "each is in one of them: {said:#?}");
    assert!(said.last().is_some_and(|(_, w)| w.ends_with("message 31")));
    // It's over: the next is said as it comes, and what's after it soon again.
    g.come(vec![g.mira(32)]);
    let row = g.row("message 32");
    assert_eq!(g.news(), Some(row));
    g.come(vec![g.mira(33)]);
    g.wait();
    let row = g.row("message 33");
    assert_eq!(g.news(), Some(row));
}

#[gpui::test]
fn a_muted_channel_is_quiet_but_for_whats_to_you(cx: &mut TestAppContext) {
    let mut g = general(cx, 1);
    g.mute();
    g.come(vec![g.mira(2)]);
    assert_eq!(g.said(), None);
    let to_you = g.mention(3);
    g.come(vec![g.mira(4), to_you]);
    let row = g.row("message 3");
    assert_eq!(g.news(), Some(row), "as a notification would");
}

#[gpui::test]
fn do_not_disturb_is_quiet_and_nothing_is_said_later(cx: &mut TestAppContext) {
    let mut g = general(cx, 1);
    g.status(Presence::DoNotDisturb);
    let to_you = g.mention(3);
    g.come(vec![g.mira(2), to_you]);
    assert_eq!(g.said(), None);
    g.status(Presence::Online);
    g.changed();
    g.wait();
    assert_eq!(g.said(), None);
    g.come(vec![g.mira(4)]);
    let row = g.row("message 4");
    assert_eq!(g.news(), Some(row));
    // What waits its turn as it begins isn't said either.
    g.come(vec![g.mira(5)]);
    g.status(Presence::DoNotDisturb);
    g.wait();
    assert_eq!(g.said(), None);
}

#[gpui::test]
fn what_was_sent_silently_isnt_said(cx: &mut TestAppContext) {
    let mut g = general(cx, 1);
    g.come(vec![MessageDto {
        silent: true,
        ..g.mira(2)
    }]);
    assert_eq!(g.said(), None);
}

#[gpui::test]
fn without_a_screen_reader_nothing_is_asked_or_drawn_for_one(cx: &mut TestAppContext) {
    let mut g = unheard(cx, 1);
    let before = g.o.shell(|s, _, _| s.news.told.up_to);
    g.come(vec![g.mira(2)]);
    let limited = ClientError::RateLimited {
        retry_after_s: 90,
        limit: None,
    };
    g.o.shell(|s, _, cx| s.show_failure(None, &limited, cx));
    let after = g.o.shell(|s, _, _| (s.news.times, s.news.told.up_to));
    assert_eq!(after, (0, before), "nothing said, nothing looked at");
    // One comes on: what's there is no news, and what comes is.
    assert_eq!(g.said(), None);
    g.changed();
    assert_eq!(g.said(), None);
    g.come(vec![g.mira(3)]);
    let row = g.row("message 3");
    assert_eq!(g.news(), Some(row));
}

#[gpui::test]
fn in_a_call_nothing_is_said_over_the_people(cx: &mut TestAppContext) {
    let mut g = general(cx, 1);
    let other = g.other;
    (g.o).shell(|s, _, _| s.client.pretend_in_call(other, Vec::new(), YourCamera::Off));
    g.come(vec![g.mira(2)]);
    assert_eq!(g.said(), None);
    g.o.shell(|s, _, _| s.client.pretend_left_call());
    g.come(vec![g.mira(3)]);
    let row = g.row("message 3");
    assert_eq!(g.news(), Some(row));
}

#[gpui::test]
fn always_and_never_are_as_chosen_and_whats_not_sent_is_said_anyway(cx: &mut TestAppContext) {
    let mut g = general(cx, 1);
    let other = g.other;
    (g.o).shell(|s, _, _| s.client.pretend_in_call(other, Vec::new(), YourCamera::Off));
    g.choose(SayMessages::Always);
    g.come(vec![g.mira(2)]);
    assert!(g.news().is_some(), "in a call too");
    g.wait();
    g.o.shell(|s, _, _| s.client.pretend_left_call());
    g.choose(SayMessages::Never);
    g.status(Presence::DoNotDisturb);
    g.mute();
    g.come(vec![g.mira(3)]);
    assert_eq!(g.said(), None);
    let queued = g.write();
    let failed = g.o.cache.mark_failed(queued, "Too long.".into());
    g.o.rt.block_on(failed).unwrap();
    g.changed();
    let said = Some(("Assertive".to_owned(), "Not sent: Too long.".to_owned()));
    assert_eq!(g.said(), said);
}

#[gpui::test]
fn many_at_once_are_counted_and_the_newest_said(cx: &mut TestAppContext) {
    let mut g = general(cx, 1);
    for (come, many) in [(2..=11, "10"), (12..=161, "99+")] {
        let newest = format!("message {}", come.end());
        g.come(come.map(|n| g.mira(n)).collect());
        let row = g.row(&newest);
        let said = format!("{many} new messages. The newest: {row}");
        assert_eq!(g.news(), Some(said));
        g.wait();
    }
}

#[gpui::test]
fn what_a_connection_catches_up_on_isnt_said(cx: &mut TestAppContext) {
    let mut g = general(cx, 1);
    let offline = ConnectionState::Offline { retry_in_ms: 0 };
    g.o.shell(|s, _, cx| s.connection_is(offline, cx));
    g.come((2..=60).map(|n| g.mira(n)).collect());
    assert_eq!(g.said(), None, "before it says it's online");
    // The server had 100 as it came online; the last of them are only on their way.
    let had = BTreeMap::from([(g.general, seq(100))]);
    (g.o).shell(|s, _, _| s.news.connection(&ConnectionState::Online, || had));
    g.come((61..=100).map(|n| g.mira(n)).collect());
    assert_eq!(g.said(), None, "caught up on");
    g.come(vec![g.mira(101)]);
    let row = g.row("message 101");
    assert_eq!(g.news(), Some(row), "this one is new");
}

#[gpui::test]
fn opening_a_channel_says_nothing_of_whats_in_it(cx: &mut TestAppContext) {
    let mut g = general(cx, 2);
    let (general, other) = (g.general, g.other);
    g.come(vec![g.mira(3)]);
    assert!(g.said().is_some());
    g.o.shell(|s, _, cx| s.select_channel(other, cx));
    assert_eq!(g.said(), None, "what was said stays with its channel");
    g.come(vec![g.mira(4)]);
    assert_eq!(g.said(), None, "it isn't open");
    g.o.shell(|s, _, cx| s.select_channel(general, cx));
    g.changed();
    g.wait();
    assert_eq!(g.said(), None);
}

/// It opens empty, and its first page comes a moment later.
#[gpui::test]
fn the_history_of_a_channel_thats_new_here_isnt_said(cx: &mut TestAppContext) {
    let mut g = general(cx, 0);
    g.come((1..=20).map(|n| g.mira(n)).collect());
    assert_eq!(g.said(), None);
    g.come(vec![g.mira(21)]);
    assert!(g.said().is_some());
}

#[gpui::test]
fn the_first_message_ever_in_a_channel_is_said(cx: &mut TestAppContext) {
    let mut g = general(cx, 0);
    let general = g.general;
    // The server was asked for its history, and there was none.
    g.o.shell(|s, _, _| s.history_complete.insert(general));
    g.come(vec![g.mira(1)]);
    assert!(g.said().is_some());
}

#[gpui::test]
fn someone_you_blocked_isnt_said_and_hides_nobody_else(cx: &mut TestAppContext) {
    let mut g = general(cx, 1);
    let eve = person("Eve");
    g.o.shell(|s, _, _| s.client.pretend_blocked(eve.id));
    let general = g.general;
    let eves = |n| message(general, n, &eve, "you again");
    g.come((2..=9).map(eves).collect());
    assert_eq!(g.said(), None);
    g.come(vec![eves(10), g.mira(11)]);
    let row = g.row("message 11");
    assert_eq!(g.news(), Some(row));
}

#[gpui::test]
fn only_what_is_on_the_screen_is_said(cx: &mut TestAppContext) {
    let mut g = general(cx, 1);
    g.o.shell(|s, _, _| s.window_active = false);
    g.come(vec![g.mira(2)]);
    assert_eq!(g.said(), None, "behind another window");
    g.o.shell(|s, _, _| s.window_active = true);
    for (n, (what, cover)) in (3..).zip(COVERS) {
        g.o.shell(cover);
        g.come(vec![g.mira(n)]);
        assert_eq!(g.said(), None, "under {what}");
        g.o.shell(|s, window, cx| s.leave_modal(window, cx));
        g.o.shell(|s, _, _| s.image_viewer = None);
        g.changed();
        assert_eq!(g.said(), None, "nor later, after {what}");
    }
}

#[gpui::test]
fn further_up_you_hear_how_many_came_and_not_what(cx: &mut TestAppContext) {
    let mut g = general(cx, 200);
    let up = |g: &mut General<'_>| {
        g.o.shell(|s, _, cx| {
            let list = s.list.as_ref().expect("the channel's");
            list.state.scroll_to(ListOffset::default());
            cx.notify();
        })
    };
    up(&mut g);
    g.come(vec![g.mira(201)]);
    assert_eq!(g.news().as_deref(), Some("1 new message below"));
    g.come(vec![g.mira(202), g.mira(203)]);
    g.wait();
    assert_eq!(g.news().as_deref(), Some("2 new messages below"));
}

#[gpui::test]
fn a_message_of_yours_that_isnt_sent_is_said_at_once_and_each_time(cx: &mut TestAppContext) {
    let mut g = general(cx, 1);
    let queued = g.write();
    let cache = g.o.cache.clone();
    g.changed();
    assert_eq!(g.said(), None, "on its way");
    // Over what's being said already.
    g.come(vec![g.mira(2)]);
    for _ in 0..2 {
        let failed = cache.mark_failed(queued, "Too long.".into());
        g.o.rt.block_on(failed).unwrap();
        g.changed();
        let said = Some(("Assertive".to_owned(), "Not sent: Too long.".to_owned()));
        assert_eq!(g.said(), said);
        g.wait();
        g.changed();
        assert_eq!(g.said(), None);
        // Retry.
        g.o.rt.block_on(cache.requeue(queued, 1)).unwrap();
        g.changed();
    }
}

#[gpui::test]
fn a_problem_is_said_at_once_and_a_wait_once_not_every_second(cx: &mut TestAppContext) {
    let mut g = general(cx, 1);
    g.o.shell(|s, _, cx| {
        s.show_problem("Not pinned");
        cx.notify();
    });
    let tree = a11y_tree::tree(g.o.cx);
    assert_eq!(
        tree.labelled("Not pinned").live.as_deref(),
        Some("Assertive")
    );

    let limited = ClientError::RateLimited {
        retry_after_s: 90,
        limit: None,
    };
    g.o.shell(|s, _, cx| s.show_failure(Some("Not sent"), &limited, cx));
    let (live, words) = g.said().expect("said as it begins");
    assert_eq!(live, "Assertive");
    assert!(words.contains("Try again in 1:30"), "{words}");
    let tree = a11y_tree::tree(g.o.cx);
    let shown = tree.with_role("Status").into_iter();
    let mut counting = shown.filter(|n| n.label.as_ref().is_some_and(|l| l.contains("Try again")));
    assert_eq!(counting.next().expect("it's shown").live, None);
}
