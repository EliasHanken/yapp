//! A card on its way to its page and back: where it is, frame by frame.

use std::cell::Cell;
use std::time::{Duration, Instant};

use gpui::{Bounds, FocusHandle, Pixels, TestAppContext, bounds, point, px, size};
use yapp_domain::ChannelId;

use super::*;
use crate::composer::ComposeTarget;

thread_local! {
    /// Where what's on its way was drawn last.
    pub(crate) static SEEN: Cell<Option<Bounds<Pixels>>> = const { Cell::new(None) };
}

const CARD: Card = Card::Thread(7);
const ROOM: f32 = 400.0;

fn lies_at(y: f32) -> Bounds<Pixels> {
    bounds(point(px(40.0), px(y)), size(px(120.0), px(28.0)))
}

fn face() -> Face {
    Face {
        fill: gpui::black(),
        round: px(8.0),
        picture: None,
        draws: None,
    }
}

fn place() -> Bounds<Pixels> {
    bounds(point(px(800.0), px(0.0)), size(px(ROOM), px(700.0)))
}

struct Fx {
    beside: BesideChat,
    channel: Option<ChannelId>,
    now: Instant,
}

impl Fx {
    fn new(cx: &mut TestAppContext) -> Self {
        let keys: FocusHandle = cx.update(|cx| cx.focus_handle());
        let now = cx.executor().now();
        let mut beside = BesideChat::at(keys, Landing::default(), now);
        beside
            .cards
            .put(CARD, ComposeTarget::Channel, lies_at(300.0), face());
        let channel = Some(ChannelId::new());
        beside.follow(channel, None, 0.0, false, now);
        Fx {
            beside,
            channel,
            now,
        }
    }

    fn draws(&mut self, ms: u64, open: bool) {
        self.now += Duration::from_millis(ms);
        let (card, room) = if open {
            (Some(CARD), ROOM)
        } else {
            (None, 0.0)
        };
        self.beside
            .follow(self.channel, card, room, false, self.now);
    }

    fn is_at(&self) -> Bounds<Pixels> {
        let way = self.beside.open.as_ref().or(self.beside.leaves.as_ref());
        let way = way.expect("on its way");
        let card = way.card_is(&self.beside.cards).map(|card| card.at);
        way::on_the_way(card, place(), way.at(self.now))
    }
}

fn is_near(a: Bounds<Pixels>, b: Bounds<Pixels>) -> bool {
    let off = [
        a.origin.x - b.origin.x,
        a.origin.y - b.origin.y,
        a.size.width - b.size.width,
        a.size.height - b.size.height,
    ];
    off.into_iter().all(|off| f32::from(off).abs() < 4.0)
}

#[gpui::test]
fn it_grows_from_where_the_card_lies_and_goes_back_to_where_it_is_then(cx: &mut TestAppContext) {
    let mut f = Fx::new(cx);
    f.draws(0, true);
    assert!(is_near(f.is_at(), lies_at(300.0)), "{:?}", f.is_at());
    f.draws(1500, true);
    assert!(is_near(f.is_at(), place()), "{:?}", f.is_at());
    assert!(!f.beside.moves());
    assert_eq!(f.beside.room(), ROOM);

    f.draws(0, false);
    assert!(is_near(f.is_at(), place()));
    // The chat was scrolled meanwhile.
    f.beside
        .cards
        .put(CARD, ComposeTarget::Channel, lies_at(120.0), face());
    let mut last = f.is_at();
    while f.beside.leaves.is_some() {
        last = f.is_at();
        f.draws(8, false);
    }
    assert!(is_near(last, lies_at(120.0)), "{last:?}");
    assert!(!f.beside.moves());
}

#[gpui::test]
fn turned_round_midway_it_goes_on_from_there_and_as_fast(cx: &mut TestAppContext) {
    let mut f = Fx::new(cx);
    f.draws(0, true);
    f.draws(96, true);
    let before = f.is_at();
    f.draws(4, true);
    let turned_at = f.is_at();
    let speed = turned_at.size.width - before.size.width;
    assert!(speed > px(0.0));
    f.draws(0, false);
    assert!(is_near(f.is_at(), turned_at));
    f.draws(4, false);
    let after = f.is_at().size.width - turned_at.size.width;
    assert!(
        after > speed * 0.4,
        "it doesn't stop dead: {speed:?}, {after:?}"
    );

    // And once more, before it's back: it's the same one.
    f.draws(60, false);
    let back = f.is_at();
    f.draws(0, true);
    assert!(is_near(f.is_at(), back));
    assert!(f.beside.leaves.is_none());
}

#[gpui::test]
fn without_its_card_it_goes_to_the_side(cx: &mut TestAppContext) {
    let mut f = Fx::new(cx);
    f.draws(0, true);
    f.draws(1500, true);
    f.beside.cards = Cards::default();
    f.draws(0, false);
    f.draws(300, false);
    let at = f.is_at();
    assert_eq!(at.size, place().size);
    assert!(at.origin.x > place().origin.x);
}

#[gpui::test]
fn another_channel_or_less_motion_has_it_there_at_once(cx: &mut TestAppContext) {
    let mut f = Fx::new(cx);
    f.channel = Some(ChannelId::new());
    f.draws(0, true);
    assert!(!f.beside.moves());
    assert_eq!(f.beside.room(), ROOM);

    let mut f = Fx::new(cx);
    f.beside.follow(f.channel, Some(CARD), ROOM, true, f.now);
    assert!(!f.beside.moves());
    f.beside.follow(f.channel, None, 0.0, true, f.now);
    assert!(!f.beside.moves() && f.beside.leaves.is_none());
}

#[gpui::test]
fn an_open_card_leaves_its_outline_until_its_page_is_back(cx: &mut TestAppContext) {
    let mut f = Fx::new(cx);
    assert_eq!(f.beside.left_of(&CARD), Left::All);
    f.draws(0, true);
    assert_eq!(f.beside.left_of(&CARD), Left::Outline(0.0));
    f.draws(1500, true);
    assert_eq!(f.beside.left_of(&CARD), Left::Outline(1.0));
    assert_eq!(f.beside.left_of(&Card::Thread(8)), Left::All);
    f.draws(0, false);
    assert_eq!(f.beside.left_of(&CARD), Left::Outline(0.0));
    f.draws(1500, false);
    assert_eq!(f.beside.left_of(&CARD), Left::All);
}
