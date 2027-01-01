use gpui::{Context, InteractiveElement as _, Render, TestAppContext, VisualTestContext};

use super::super::time;
use super::*;
use crate::motion::frames::{frame, until_still};

const ROW: i64 = 1;

fn emoji(of: &str) -> ReactionEmoji {
    ReactionEmoji::parse(of).expect("an emoji")
}

fn reaction((of, count): (&str, u32)) -> ReactionDto {
    ReactionDto {
        emoji: emoji(of),
        count,
        me: false,
    }
}

fn all(of: &[(&str, u32)]) -> Vec<ReactionDto> {
    of.iter().copied().map(reaction).collect()
}

/// Reads `rows`, each a message's reactions.
fn read(into: &mut Reactions, rows: &[&[(&str, u32)]], now: Instant) {
    let rows: Vec<_> = rows.iter().map(|row| all(row)).collect();
    into.read((1..).zip(rows.iter().map(|row| &row[..])), now);
}

#[test]
fn only_what_changes_while_its_known_moves() {
    let t = Instant::now();
    let mut reactions = Reactions::default();
    read(&mut reactions, &[&[("👍", 2), ("🎉", 1)]], t);
    assert!(!reactions.came(ROW, &emoji("👍"), t), "it opened with it");
    read(&mut reactions, &[&[("👍", 3), ("👀", 1)]], t);
    assert!(reactions.came(ROW, &emoji("👀"), t));
    assert_eq!(reactions.roll(ROW, &emoji("👍"), t), Some(Roll::new(2, 3)));
    let gone: Vec<_> = reactions.gone(ROW, t).cloned().collect();
    assert_eq!(gone, all(&[("🎉", 1)]));
    assert_eq!(reactions.gone(2, t).count(), 0, "another message's");
    let later = t + JUST_NOW;
    assert!(!reactions.came(ROW, &emoji("👀"), later));
    assert_eq!(reactions.roll(ROW, &emoji("👍"), later), None);
    assert_eq!(reactions.gone(ROW, later).count(), 0);
}

#[test]
fn one_thats_back_isnt_gone() {
    let t = Instant::now();
    let mut reactions = Reactions::default();
    for of in [&[("👍", 1)][..], &[], &[("👍", 1)]] {
        read(&mut reactions, &[of], t);
    }
    assert!(reactions.came(ROW, &emoji("👍"), t));
    assert_eq!(reactions.gone(ROW, t).count(), 0);
}

#[test]
fn a_number_taken_back_turns_round_and_another_begins_anew() {
    let t = Instant::now();
    let mut reactions = Reactions::default();
    let mut to = |count| {
        read(&mut reactions, &[&[("👍", count)]], t);
        reactions.roll(ROW, &emoji("👍"), t)
    };
    assert_eq!(to(2), None);
    assert_eq!(to(3), Some(Roll::new(2, 3)));
    let back = to(2).expect("rolls");
    assert_eq!((back.ends, back.back), ([2, 3], true), "the same one, back");
    assert_eq!((back.from(), back.to()), (3, 2));
    assert_eq!(to(3), Some(Roll::new(2, 3)));
    assert_eq!(to(4), Some(Roll::new(3, 4)));
}

#[test]
fn catching_up_moves_nothing() {
    let t = Instant::now();
    let mut reactions = Reactions::default();
    read(&mut reactions, &[&[][..]; 4], t);
    read(&mut reactions, &[&[("👍", 1)][..]; 4], t);
    assert!((1..=4).all(|row| !reactions.came(row, &emoji("👍"), t)));
}

/// A message with reactions, and what's under it.
struct Message {
    now: Vec<ReactionDto>,
    moves: Reactions,
    wide: f32,
    /// Something forty points high is open under them.
    open: bool,
}

impl Render for Message {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let chip = |r: &ReactionDto, roll: Option<Roll>, name: String| {
            let count = match roll {
                Some(roll) => roll.render(px(20.0)),
                None => r.count.to_string().into_any_element(),
            };
            let box_ = div().w(px(40.0)).h(px(20.0)).debug_selector(move || name);
            box_.child(count).into_any_element()
        };
        let mut strip = Strip::new("strip", px(4.0));
        for r in &self.now {
            let roll = self.moves.roll(ROW, &r.emoji, time());
            let is_new = self.moves.came(ROW, &r.emoji, time());
            let chip = chip(r, roll, r.emoji.to_string());
            strip.chip(r.emoji.clone(), chip, is_new);
        }
        for r in self.moves.gone(ROW, time()) {
            strip.gone(r.emoji.clone(), chip(r, None, format!("{} goes", r.emoji)));
        }
        let open = || div().h(px(40.0)).into_any_element();
        strip.under = self.open.then(open);
        let under = div().h(px(20.0)).debug_selector(|| "under".into());
        div().w(px(self.wide)).child(strip).child(under)
    }
}

struct Seen<'a> {
    message: gpui::Entity<Message>,
    cx: &'a mut VisualTestContext,
}

fn with<'a>(of: &[(&str, u32)], cx: &'a mut TestAppContext) -> Seen<'a> {
    let now = all(of);
    let (message, cx) = cx.add_window_view(|_, _| {
        let mut moves = Reactions::default();
        moves.read([(ROW, &now[..])].into_iter(), time());
        Message {
            now,
            moves,
            wide: 120.0,
            open: false,
        }
    });
    Seen { message, cx }
}

impl Seen<'_> {
    fn becomes(&mut self, of: &[(&str, u32)]) {
        let now = all(of);
        self.message.update(self.cx, |message, cx| {
            (message.moves).read([(ROW, &now[..])].into_iter(), time());
            message.now = now;
            cx.notify();
        });
        self.cx.run_until_parked();
    }

    fn under(&mut self) -> f32 {
        f32::from(self.cx.debug_bounds("under").expect("drawn").top())
    }

    fn left(&mut self, of: &'static str) -> f32 {
        f32::from(self.cx.debug_bounds(of).expect("drawn").left())
    }

    /// Where what's under it is, a frame at a time until nothing moves.
    fn way(&mut self) -> Vec<f32> {
        let mut way = vec![self.under()];
        while frame(self.cx) {
            way.push(self.under());
            assert!(way.len() < 100, "it never comes to rest");
        }
        way
    }
}

/// No step of the way is a jump.
fn is_smooth(way: &[f32]) -> bool {
    way.windows(2).all(|two| (two[1] - two[0]).abs() < 8.0)
}

#[gpui::test]
fn the_first_makes_room_and_the_last_gives_it_back(cx: &mut TestAppContext) {
    let mut seen = with(&[], cx);
    assert_eq!((seen.under(), until_still(seen.cx)), (0.0, 0));
    seen.becomes(&[("👍", 1)]);
    let way = seen.way();
    assert_eq!((way.first(), way.last()), (Some(&0.0), Some(&24.0)));
    assert!(way.len() > 8 && is_smooth(&way), "{way:?}");
    assert_eq!(until_still(seen.cx), 0, "nothing is drawn at rest");

    seen.becomes(&[]);
    assert!(seen.cx.debug_bounds("👍 goes").is_some(), "it's seen going");
    let back = seen.way();
    assert_eq!((back.first(), back.last()), (Some(&24.0), Some(&0.0)));
    assert!(back.len() > 4 && is_smooth(&back), "{back:?}");
    assert!(back.len() < way.len(), "quicker than it came");
    assert_eq!(until_still(seen.cx), 0);
}

#[gpui::test]
fn taken_back_half_way_it_goes_on_from_there(cx: &mut TestAppContext) {
    let mut seen = with(&[], cx);
    seen.becomes(&[("👍", 1)]);
    (0..5).for_each(|_| _ = frame(seen.cx));
    let there = seen.under();
    assert!(there > 2.0 && there < 24.0, "{there}");
    seen.becomes(&[]);
    assert!((seen.under() - there).abs() < 1.0, "{there}");
    let way = seen.way();
    assert!(is_smooth(&way) && way.last() == Some(&0.0), "{way:?}");
}

#[gpui::test]
fn picked_from_the_quick_emoji_it_takes_their_place(cx: &mut TestAppContext) {
    let mut seen = with(&[], cx);
    seen.message.update(seen.cx, |message, cx| {
        message.open = true;
        cx.notify();
    });
    seen.cx.run_until_parked();
    let opened = (seen.under(), until_still(seen.cx));
    assert_eq!(opened, (40.0, 0), "there to pick from at once");
    seen.message
        .update(seen.cx, |message, _| message.open = false);
    seen.becomes(&[("👍", 1)]);
    let way = seen.way();
    assert_eq!((way.first(), way.last()), (Some(&40.0), Some(&24.0)));
    assert!(is_smooth(&way), "{way:?}");
}

#[gpui::test]
fn the_others_slide_to_their_new_place(cx: &mut TestAppContext) {
    let mut seen = with(&[("👍", 1), ("🎉", 2)], cx);
    assert_eq!(seen.left("🎉"), 44.0);
    seen.becomes(&[("🎉", 2)]);
    assert_eq!(seen.left("🎉"), 44.0, "from where it was");
    assert!(until_still(seen.cx) > 5);
    assert_eq!(seen.left("🎉"), 0.0);
    assert_eq!(seen.under(), 24.0, "there's one line still");
    // A third doesn't fit beside two.
    seen.becomes(&[("🎉", 2), ("👀", 1), ("👍", 1)]);
    let way = seen.way();
    assert!(is_smooth(&way) && way.last() == Some(&48.0), "{way:?}");
}

#[gpui::test]
fn what_it_opened_with_and_a_narrower_window_stand_still(cx: &mut TestAppContext) {
    let mut seen = with(&[("👍", 12), ("🎉", 2)], cx);
    assert_eq!((seen.under(), until_still(seen.cx)), (24.0, 0));
    seen.becomes(&[("👍", 12), ("🎉", 2)]);
    assert_eq!(until_still(seen.cx), 0, "read again, the same");
    seen.message.update(seen.cx, |message, cx| {
        message.wide = 60.0;
        cx.notify();
    });
    seen.cx.run_until_parked();
    assert_eq!((seen.under(), until_still(seen.cx)), (48.0, 0), "two lines");
}

#[gpui::test]
fn a_number_rolls_and_comes_to_rest(cx: &mut TestAppContext) {
    let mut seen = with(&[("👍", 9)], cx);
    seen.becomes(&[("👍", 10)]);
    assert!(until_still(seen.cx) > 5);
    assert_eq!(until_still(seen.cx), 0);
}

#[gpui::test]
fn with_less_motion_its_all_there_at_once(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let mut seen = with(&[("👍", 1)], cx);
    let ways: [&[(&str, u32)]; 4] = [&[("👍", 2)], &[("🎉", 1)], &[], &[("👀", 1)]];
    for of in ways {
        seen.becomes(of);
        let there = if of.is_empty() { 0.0 } else { 24.0 };
        assert_eq!((seen.under(), until_still(seen.cx)), (there, 0), "{of:?}");
    }
}
