//! Reading on from where you stopped, in the shell: what opening, scrolling and the bar
//! mark read.

use gpui::TestAppContext;
use yapp_domain::{ChannelId, Role};
use yapp_protocol::http::{MessageDto, UserDto};

use super::News;
use crate::a11y_tree;
use crate::shell_fixture::{Opened, message, open, person, seq, workspace};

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

/// Let the shell's jobs run, and take in the marks they made (no event reaches the shell
/// here: nothing listens for the client's).
fn settle(o: &mut Opened<'_>, channel: ChannelId) {
    for _ in 0..3 {
        o.until(|_| false);
        o.shell(|s, _, cx| {
            s.refresh_unread(channel);
            cx.notify();
        });
    }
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
    settle(&mut o, channel);
    let left = unread(&mut o, channel);
    assert!(
        (1..70).contains(&left),
        "as far as the screen shows: {left}"
    );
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
    let arrive = |o: &mut Opened<'_>, seqs| {
        let cache = o.cache.clone();
        let page = messages(channel, &mira, seqs);
        o.rt.block_on(async move { cache.apply_messages(page).await })
            .unwrap();
        o.shell(|s, _, cx| {
            s.refresh_unread(channel);
            s.refresh_list();
            s.mark_seen_if_watching(cx);
        });
    };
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
