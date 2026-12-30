//! Reading on from where you stopped, in the shell: what opening, scrolling and the bar
//! mark read.

use gpui::{FollowMode, ListOffset, TestAppContext, px, size};
use yapp_client_core::ClientEvent;
use yapp_domain::{ChannelId, Role};
use yapp_protocol::http::{MessageDto, UserDto};

use super::News;
use crate::a11y_tree;
use crate::shell::Shell;
use crate::shell_fixture::{COVERS, Opened, message, open, person, seq, workspace};

/// Enough that they don't fit in the test window.
const MANY: i64 = 90;

fn messages(
    channel: ChannelId,
    author: &UserDto,
    seqs: std::ops::RangeInclusive<i64>,
) -> Vec<MessageDto> {
    seqs.map(|n| message(channel, n, author, &format!("message {n}\nin\nfour\nlines")))
        .collect()
}

/// A window in front on a channel with [`MANY`] messages, read up to `read`.
fn open_read_to(cx: &mut TestAppContext, read: i64) -> (Opened<'_>, ChannelId, UserDto) {
    let mira = person("Mira");
    let mut home = workspace("Home", Role::Member, &["general"]);
    home.channels[0].last_read_seq = seq(read);
    let channel = home.channels[0].id;
    let mut o = open(cx, vec![home], messages(channel, &mira, 1..=MANY));
    o.shell(|s, _, cx| {
        s.window_active = true;
        s.mark_seen_if_watching(cx);
    });
    (o, channel, mira)
}

/// What the bar says to a screen reader, while it shows.
fn bar(o: &mut Opened<'_>) -> Option<String> {
    let tree = a11y_tree::tree(o.cx);
    let says = tree
        .with_role("Status")
        .into_iter()
        .filter_map(|n| n.label.clone());
    says.into_iter().find(|l| l.contains(" new"))
}

fn unread(o: &mut Opened<'_>, channel: ChannelId) -> u32 {
    o.shell(|s, _, _| s.client.unread(channel).unwrap())
}

/// Wait until as many are unread as `is` says: a mark is written first, however long that
/// takes. Then [`settle`], so one read too many would show. `why`: for when it fails.
fn until_unread(
    o: &mut Opened<'_>,
    channel: ChannelId,
    is: impl Fn(u32) -> bool,
    why: &str,
) -> u32 {
    let came = o.until(|s| is(s.client.unread(channel).unwrap()));
    assert!(came, "{why}: {} unread", unread(o, channel));
    settle(o, channel);
    let left = unread(o, channel);
    assert!(is(left), "{why}: then {left} unread");
    left
}

/// Let the shell's jobs run, and take in the marks they made (no event reaches the shell
/// here: nothing listens for the client's).
fn settle(o: &mut Opened<'_>, channel: ChannelId) {
    for _ in 0..3 {
        o.run_jobs();
        o.shell(|s, _, cx| {
            s.refresh_unread(channel);
            cx.notify();
        });
    }
}

/// Messages from `author` reach the open channel.
fn arrive(
    o: &mut Opened<'_>,
    channel: ChannelId,
    author: &UserDto,
    seqs: std::ops::RangeInclusive<i64>,
) {
    keep(o, messages(channel, author, seqs));
    o.shell(|s, _, cx| {
        s.refresh_unread(channel);
        s.refresh_list();
        s.mark_seen_if_watching(cx);
    });
}

/// Put `page` in the cache, without the shell hearing of it.
fn keep(o: &mut Opened<'_>, page: Vec<MessageDto>) {
    let cache = o.cache.clone();
    o.rt.block_on(async move { cache.apply_messages(page).await })
        .unwrap();
}

/// Read marks made on another device: `seq`, and whether by Mark unread.
fn read_elsewhere(o: &mut Opened<'_>, channel: ChannelId, to: i64, marked_unread: bool) {
    let cache = o.cache.clone();
    o.rt.block_on(async move { cache.set_read_exact(channel, seq(to)).await })
        .unwrap();
    let event = ClientEvent::ReadChanged {
        channel_id: channel,
        marked_unread,
    };
    o.shell(|s, _, cx| s.on_event(Some(event), cx));
}

#[gpui::test]
fn a_few_new_messages_are_read_as_the_channel_opens(cx: &mut TestAppContext) {
    let (mut o, channel, _) = open_read_to(cx, MANY - 3);
    assert!(o.until(|s| s.client.unread(channel).unwrap() == 0));
    settle(&mut o, channel);
    o.shell(|s, _, _| {
        assert_eq!(s.catching_up.news(), None);
        assert!(s.new_after.is_some(), "with the line above them, as before");
    });
}

#[gpui::test]
fn more_than_a_screenful_stays_unread_until_you_go_to_it(cx: &mut TestAppContext) {
    let (mut o, channel, _) = open_read_to(cx, 20);
    settle(&mut o, channel);
    assert_eq!(unread(&mut o, channel), 70, "opening reads nothing");
    assert_eq!(o.shell(|s, _, _| s.catching_up.news()), Some(News::Above));
    assert!(bar(&mut o).unwrap().starts_with("70 new since "));

    o.shell(|s, window, cx| s.go_to_first_new(false, window, cx));
    let some = |n| (1..70).contains(&n);
    let left = until_unread(&mut o, channel, some, "as far as the screen shows");
    assert_eq!(o.shell(|s, _, _| s.catching_up.news()), Some(News::Below));
    a11y_tree::tree(o.cx).labelled(&format!("{left} new below. Go to the newest"));
}

#[gpui::test]
fn shift_escape_marks_the_open_channel_read(cx: &mut TestAppContext) {
    let (mut o, channel, _) = open_read_to(cx, 20);
    settle(&mut o, channel);
    o.shell(|s, window, cx| s.focus_composer(window, cx));
    o.cx.simulate_keystrokes("shift-escape");
    assert!(o.until(|s| s.client.unread(channel).unwrap() == 0));
    settle(&mut o, channel);
    assert_eq!(
        o.shell(|s, _, _| s.catching_up.news()),
        None,
        "the bar goes"
    );
}

#[gpui::test]
fn the_keyboard_lands_on_the_first_new_message(cx: &mut TestAppContext) {
    let (mut o, channel, _) = open_read_to(cx, 20);
    settle(&mut o, channel);
    let on = o.shell(|s, window, cx| {
        s.go_to_first_new(true, window, cx);
        assert!(s.list_focus.is_focused(window));
        s.row_cursor.map(|c| c.ix)
    });
    assert_eq!(on, Some(20), "message 21");
}

#[gpui::test]
fn what_came_while_you_were_away_waits_above(cx: &mut TestAppContext) {
    let (mut o, channel, mira) = open_read_to(cx, MANY);
    let arrive = |o: &mut Opened<'_>, seqs| arrive(o, channel, &mira, seqs);
    o.shell(|s, _, _| s.window_active = false);
    arrive(&mut o, MANY + 1..=MANY + 60);
    settle(&mut o, channel);
    assert_eq!(unread(&mut o, channel), 60, "you weren't looking");
    assert_eq!(o.shell(|s, _, _| s.catching_up.news()), None);

    o.shell(|s, _, cx| {
        s.window_active = true;
        s.mark_seen_if_watching(cx);
    });
    settle(&mut o, channel);
    assert_eq!(unread(&mut o, channel), 60);
    o.shell(|s, _, cx| {
        assert_eq!(s.catching_up.news(), Some(News::Above));
        assert_eq!(s.new_after, Some(seq(MANY)), "and the line is above them");
        s.mark_open_channel_read(cx);
    });
    assert!(o.until(|s| s.client.unread(channel).unwrap() == 0));
    settle(&mut o, channel);

    arrive(&mut o, MANY + 61..=MANY + 61);
    assert!(o.until(|s| s.client.unread(channel).unwrap() == 0));
    settle(&mut o, channel);
    assert_eq!(
        o.shell(|s, _, _| s.catching_up.news()),
        None,
        "watching: read as it comes"
    );
}

#[gpui::test]
fn marked_unread_it_stays_so_without_a_bar(cx: &mut TestAppContext) {
    let (mut o, channel, _) = open_read_to(cx, 20);
    o.shell(|s, _, cx| {
        s.kept_unread = Some(channel);
        cx.notify();
    });
    settle(&mut o, channel);
    assert_eq!(unread(&mut o, channel), 70);
    assert_eq!(bar(&mut o), None);
}

#[gpui::test]
fn a_jump_leaves_what_it_skipped_unread(cx: &mut TestAppContext) {
    let (mut o, channel, _) = open_read_to(cx, 20);
    settle(&mut o, channel);
    o.shell(|s, window, cx| s.go_to_first_new(false, window, cx));
    let some = |n| (1..70).contains(&n);
    let left = until_unread(&mut o, channel, some, "as far as the screen shows");

    // The pill, or anything else that goes to the newest.
    let jump = |o: &mut Opened<'_>, to: &dyn Fn(&Shell)| {
        o.shell(|s, _, cx| {
            to(s);
            cx.notify();
        });
        settle(o, channel);
    };
    jump(&mut o, &|s| {
        let list = s.list.as_ref().unwrap();
        list.state.set_follow_mode(FollowMode::Tail);
    });
    assert_eq!(unread(&mut o, channel), left, "none of them were on screen");
    assert_eq!(o.shell(|s, _, _| s.catching_up.news()), Some(News::Above));
    let says = bar(&mut o).expect("the bar is back");
    assert!(says.starts_with(&format!("{left} new since ")), "{says}");

    // A search hit or a link, in the middle of what's new.
    jump(&mut o, &|s| {
        s.list.as_ref().unwrap().state.scroll_to(ListOffset {
            item_ix: 60,
            offset_in_item: px(0.0),
        })
    });
    assert_eq!(unread(&mut o, channel), left);
    assert_eq!(o.shell(|s, _, _| s.catching_up.news()), Some(News::Above));
}

#[gpui::test]
fn marked_unread_on_another_device_it_stays_so_here(cx: &mut TestAppContext) {
    let (mut o, channel, mira) = open_read_to(cx, MANY);
    read_elsewhere(&mut o, channel, MANY - 2, true);
    settle(&mut o, channel);
    assert_eq!(unread(&mut o, channel), 2, "though they're on the screen");
    assert_eq!(bar(&mut o), None);
    assert_eq!(
        o.shell(|s, _, _| s.new_after),
        Some(seq(MANY - 2)),
        "the line is above them"
    );
    arrive(&mut o, channel, &mira, MANY + 1..=MANY + 1);
    settle(&mut o, channel);
    assert_eq!(unread(&mut o, channel), 3);

    // Read there after all: this device goes on as before.
    read_elsewhere(&mut o, channel, MANY + 1, false);
    arrive(&mut o, channel, &mira, MANY + 2..=MANY + 2);
    until_unread(&mut o, channel, |n| n == 0, "read as it comes");
}

#[gpui::test]
fn only_what_was_drawn_is_read(cx: &mut TestAppContext) {
    let (mut o, channel, mira) = open_read_to(cx, MANY);
    o.shell(|s, _, _| s.window_active = false);
    arrive(&mut o, channel, &mira, MANY + 1..=MANY + 1);
    // This one is kept already, but not on the screen yet.
    keep(&mut o, messages(channel, &mira, MANY + 2..=MANY + 2));
    o.shell(|s, _, cx| {
        s.window_active = true;
        s.mark_seen_if_watching(cx);
    });
    until_unread(&mut o, channel, |n| n == 1, "the one that was drawn");
}

#[gpui::test]
fn behind_what_covers_the_window_nothing_is_read_until_it_closes(cx: &mut TestAppContext) {
    let (mut o, channel, mira) = open_read_to(cx, MANY);
    for (i, (name, cover)) in COVERS.into_iter().enumerate() {
        let next = MANY + 1 + i as i64;
        o.shell(cover);
        arrive(&mut o, channel, &mira, next..=next);
        settle(&mut o, channel);
        assert_eq!(unread(&mut o, channel), 1, "behind {name}");
        o.cx.simulate_keystrokes("shift-escape");
        settle(&mut o, channel);
        assert_eq!(unread(&mut o, channel), 1, "Shift+Escape behind {name}");
        o.shell(|s, window, cx| s.escape(window, cx));
        until_unread(&mut o, channel, |n| n == 0, &format!("{name} closed"));
    }
}

/// In a small window a thread stands where the messages were.
#[gpui::test]
fn behind_a_thread_in_its_place_nothing_is_read_until_it_closes(cx: &mut TestAppContext) {
    let (mut o, channel, mira) = open_read_to(cx, MANY);
    o.cx.simulate_resize(size(px(crate::NARROWEST_WINDOW), px(800.0)));
    o.shell(|s, window, cx| {
        let row = s.list.as_mut().and_then(|l| l.row(0)).expect("a message");
        s.open_thread(&row, window, cx);
    });
    arrive(&mut o, channel, &mira, MANY + 1..=MANY + 1);
    settle(&mut o, channel);
    assert_eq!(unread(&mut o, channel), 1);
    o.cx.simulate_keystrokes("shift-escape");
    settle(&mut o, channel);
    assert_eq!(unread(&mut o, channel), 1, "Shift+Escape");
    o.shell(|s, window, cx| s.close_thread(window, cx));
    until_unread(&mut o, channel, |n| n == 0, "closed");
}
