use std::time::{Duration, Instant};

use gpui::{Render, TestAppContext, Window};
use yapp_domain::{ReactionEmoji, Role};
use yapp_protocol::http::{MessageDto, ReactionDto};

use super::*;
use crate::motion::NUMBER;
use crate::shell_fixture::{Opened, message, open, person, workspace};

#[test]
fn none_is_cut_off_before_its_at_rest() {
    for by in [SMALL, NUMBER, LEAVING] {
        assert!(by.over() < JUST_NOW, "{by:?}");
    }
}

#[test]
fn what_just_happened_soon_hasnt() {
    let now = Instant::now();
    let mut just = JustNow::default();
    just.note(1, now);
    assert!(just.has(&1, now) && !just.has(&2, now));
    let later = now + JUST_NOW;
    assert!(!just.has(&1, later));
    just.note(2, later);
    assert_eq!(just.0.len(), 1, "nothing piles up");
}

/// Which rows settle when a list goes from `before` rows to `after`.
fn settled(before: usize, prepended: usize, after: usize, end_in_view: bool) -> Vec<i64> {
    let mut moves = RowMoves::default();
    moves.grew([before, prepended, after], end_in_view, |ix| {
        Some(ix as i64)
    });
    (0..after as i64).filter(|id| moves.settles(*id)).collect()
}

#[test]
fn only_what_was_just_said_settles_and_only_in_view() {
    assert_eq!(settled(5, 0, 6, true), [5]);
    assert_eq!(settled(5, 20, 26, true), [25], "older ones loaded above");
    assert!(
        settled(5, 0, 6, false).is_empty(),
        "you're reading further up"
    );
    assert!(settled(0, 0, 3, true).is_empty(), "the channel opened");
    assert!(settled(5, 0, 30, true).is_empty(), "catching up");
    assert!(settled(5, 0, 4, true).is_empty(), "one was deleted");
}

#[test]
fn who_was_there_before_you_didnt_step_in() {
    let (call, other) = (Some(ChannelId::new()), Some(ChannelId::new()));
    let [ada, ben, cleo] = [UserId::new(), UserId::new(), UserId::new()];
    let mut stepped = SteppedIn::default();
    stepped.follow(call, HashSet::from([ada]), true);
    assert!(!stepped.has(ada));
    stepped.follow(call, HashSet::from([ada, ben]), true);
    assert!(stepped.has(ben) && !stepped.has(ada));
    stepped.follow(other, HashSet::from([cleo]), true);
    assert!(!stepped.has(cleo), "you moved, they didn't");
}

/// The server restarts under the call: at first nobody is known, then they're back one by
/// one.
#[test]
fn coming_back_after_a_restart_isnt_stepping_in() {
    let call = Some(ChannelId::new());
    let [ada, ben, cleo] = [UserId::new(), UserId::new(), UserId::new()];
    let mut stepped = SteppedIn::default();
    stepped.follow(call, HashSet::from([ada, ben]), true);
    stepped.follow(call, HashSet::new(), false);
    stepped.follow(call, HashSet::from([ada]), false);
    stepped.follow(call, HashSet::from([ada, ben]), false);
    stepped.follow(call, HashSet::from([ada, ben]), true);
    assert!(!stepped.has(ada) && !stepped.has(ben));
    stepped.follow(call, HashSet::from([ada, ben, cleo]), true);
    assert!(stepped.has(cleo));
}

#[test]
fn who_left_is_known_for_a_moment_unless_you_did() {
    let (call, other) = (Some(ChannelId::new()), Some(ChannelId::new()));
    let [ada, ben] = [UserId::new(), UserId::new()];
    let mut stepped = SteppedIn::default();
    stepped.follow(call, HashSet::from([ada, ben]), true);
    stepped.follow(call, HashSet::from([ada]), true);
    assert_eq!(stepped.just_left(), [ben]);
    stepped.follow(call, HashSet::from([ada, ben]), true);
    assert!(stepped.just_left().is_empty(), "and is back");
    stepped.follow(call, HashSet::from([ben]), true);
    stepped.follow(other, HashSet::new(), true);
    assert!(stepped.just_left().is_empty(), "you moved");
}

#[test]
fn a_panel_slides_only_when_it_opens_where_you_are() {
    let (here, there) = (Some(ChannelId::new()), Some(ChannelId::new()));
    let mut side = SidePanel::default();
    side.follow(here, true);
    assert!(!side.just_opened(), "the app started with it");
    side.follow(there, false);
    side.follow(here, true);
    assert!(!side.just_opened(), "another channel's");
    side.follow(here, false);
    assert!(!side.just_opened());
    side.follow(here, true);
    assert!(side.just_opened());
}

struct Said<'a> {
    o: Opened<'a>,
    channel: ChannelId,
    /// Ann's message, with a 👍 of two on it.
    anns: MessageDto,
}

/// #general, on screen, with one message.
fn general(cx: &mut TestAppContext) -> Said<'_> {
    let home = workspace("Home", Role::Member, &["general"]);
    let channel = home.channels[0].id;
    let anns = liked(message(channel, 1, &person("Ann"), "Lunch?"), 2);
    let o = open(cx, vec![home], vec![anns.clone()]);
    Said { o, channel, anns }
}

/// `said`, with this many 👍.
fn liked(mut said: MessageDto, count: u32) -> MessageDto {
    said.rev = u64::from(count);
    said.reactions = Some(vec![ReactionDto {
        emoji: thumbs(),
        count,
        me: false,
    }]);
    said
}

fn thumbs() -> ReactionEmoji {
    ReactionEmoji::parse("👍").expect("an emoji")
}

impl Said<'_> {
    /// `messages` come from the server; what then moves in the list, by row.
    fn comes(&mut self, messages: Vec<MessageDto>) -> Vec<(bool, Option<u32>)> {
        let cache = self.o.cache.clone();
        let kept = self.o.rt.block_on(cache.apply_messages(messages));
        kept.expect("messages kept");
        self.o.shell(|s, _, cx| {
            s.refresh_list();
            cx.notify();
            let list = s.list.as_mut().expect("a channel is open");
            let rows: Vec<_> = (0..list.len()).filter_map(|ix| list.row(ix)).collect();
            let moves = s.moves_in(ComposeTarget::Channel).expect("open");
            let id = |row: &MessageView| row.local_id;
            (rows.iter())
                .map(|row| {
                    let rolls = moves.reactions.roll(id(row), &thumbs(), time());
                    let rolled = rolls.map(|roll| roll.from());
                    (moves.settles(id(row)), rolled)
                })
                .collect()
        })
    }
}

#[gpui::test]
fn a_new_message_settles_and_the_ones_above_stand_still(cx: &mut TestAppContext) {
    let mut said = general(cx);
    let next = message(said.channel, 2, &person("Ben"), "Yes");
    assert_eq!(said.comes(vec![next]), [(false, None), (true, None)]);
}

/// Only what comes while you're there moves: the messages a channel opens with stand where
/// they stay from the first draw on, whatever is read after it.
#[gpui::test]
fn the_messages_a_channel_opens_with_stand_still_from_the_first_draw(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Member, &["general", "plans"]);
    let channel = home.channels[1].id;
    let ann = person("Ann");
    let mut said: Vec<_> = (1..=4)
        .map(|n| message(channel, n, &ann, "Lunch? https://example.com"))
        .collect();
    said[1] = liked(said[1].clone(), 2);
    let mut o = open(cx, vec![home], said);
    let places = |cx: &mut gpui::VisualTestContext| {
        ["text-0", "text-1", "text-2", "text-3"].map(|row| cx.debug_bounds(row))
    };
    o.shell(|s, _, cx| s.select_channel(channel, cx));
    let first = places(o.cx);
    assert!(first.iter().all(Option::is_some), "{first:?}");
    o.run_jobs();
    // Drawn anew, by when anything that moves has come to rest.
    o.cx.executor().advance_clock(Duration::from_secs(1));
    o.shell(|_, _, cx| cx.notify());
    assert_eq!(places(o.cx), first);
}

#[gpui::test]
fn a_reactions_number_rolls_when_it_changes(cx: &mut TestAppContext) {
    let mut said = general(cx);
    let more = liked(said.anns.clone(), 3);
    assert_eq!(said.comes(vec![more]), [(false, Some(2))]);
}

/// A box twenty points high, drawn by one of the movements.
struct Moving(fn(AnyElement) -> AnyElement);

impl Render for Moving {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let what = div().size(px(20.0)).debug_selector(|| "what".to_owned());
        div().size_full().child((self.0)(what.into_any_element()))
    }
}

/// With less motion asked for, everything is where it ends from the first moment.
#[gpui::test]
fn less_motion_means_none(cx: &mut TestAppContext) {
    let all: [fn(AnyElement) -> AnyElement; 3] = [
        |what| settling(what, 1),
        |what| stepping_in(what, UserId::from_uuid(uuid::Uuid::nil())),
        |what| sliding(what, true),
    ];
    for (still, moves) in [(true, false), (false, true)] {
        cx.update(|cx| cx.set_reduce_motion(still));
        for movement in all {
            let (_, cx) = cx.add_window_view(|_, _| Moving(movement));
            let at = cx.debug_bounds("what").expect("drawn").origin;
            assert_eq!(at != gpui::point(px(0.0), px(0.0)), moves);
        }
    }
}
