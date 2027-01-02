//! Throwing a reaction from a tile's menu, and those that come: where they are, and that they
//! go again.

use gpui::{Bounds, Modifiers, MouseButton, Pixels, Point, TestAppContext, point, px, size};
use yapp_client_core::ClientEvent;
use yapp_client_core::call::{ShareId, ShareStarted, ShareTarget, YourCamera};
use yapp_domain::{ChannelId, ReactionEmoji, UserId};
use yapp_protocol::share::{ShareDto, ShareKind, ShareSlot};
use yapp_protocol::thrown::{FAR, ReactionThrownDto, Spot, ThrownAt};

use super::{EMOJI, RISES, THERE};
use crate::a11y_tree::tree;
use crate::shell_fixture::Opened;
use crate::stage::shell_tests::{bounds, in_a_call_of};
use crate::stage::{TileAction, TileId, named};

const ROW: &str = "Throw a reaction";

/// You in a call with two others, on a server that passes reactions on.
fn in_call(cx: &mut TestAppContext) -> (Opened<'_>, Vec<UserId>, ChannelId) {
    let (mut o, people, lounge) = in_a_call_of(cx, 3);
    o.shell(|s, _, cx| {
        s.client.pretend_server_has_thrown_reactions(true);
        cx.notify();
    });
    (o, people, lounge)
}

fn tile(o: &mut Opened<'_>, user: UserId) -> Bounds<Pixels> {
    bounds(o, &format!("tile-{user}"))
}

/// The rows of the menus that are open.
fn rows(o: &mut Opened<'_>) -> Vec<String> {
    let tree = tree(o.cx);
    let rows = tree.nodes.iter();
    let rows = rows.filter(|n| n.role.starts_with("MenuItem"));
    rows.filter_map(|n| n.label.clone()).collect()
}

/// In the open menu, go to the row that opens the reactions, and into it.
fn open_reactions(o: &mut Opened<'_>) {
    // The keys pass what can't be chosen.
    let tree = tree(o.cx);
    let rows = tree.nodes.iter();
    let rows = rows.filter(|n| n.role.starts_with("MenuItem") && !n.disabled);
    let rows: Vec<_> = rows.filter_map(|n| n.label.clone()).collect();
    let nth = rows.iter().position(|row| row == ROW);
    let nth = nth.unwrap_or_else(|| panic!("not in {rows:?}"));
    o.cx.simulate_keystrokes("home");
    for _ in 0..nth {
        o.cx.simulate_keystrokes("down");
    }
    o.cx.simulate_keystrokes("right");
}

fn right_click(o: &mut Opened<'_>, at: Point<Pixels>) {
    (o.cx).simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    (o.cx).simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    o.cx.run_until_parked();
}

/// One of `by`'s, at `on`'s tile.
fn comes(o: &mut Opened<'_>, room: ChannelId, by: UserId, on: UserId, spot: Spot) {
    comes_at(o, room, by, (on, ThrownAt::Person), spot);
}

fn comes_at(
    o: &mut Opened<'_>,
    room: ChannelId,
    by: UserId,
    (on, at): (UserId, ThrownAt),
    spot: Spot,
) {
    let thrown = ReactionThrownDto {
        channel_id: room,
        by,
        user_id: on,
        at,
        spot,
        emoji: ReactionEmoji::parse("🎉").expect("an emoji"),
    };
    o.shell(|s, _, cx| s.on_event(Some(ClientEvent::ReactionThrown(thrown)), cx));
}

/// The middle of the emoji that is there.
fn emoji(o: &mut Opened<'_>) -> Option<Point<Pixels>> {
    let one = o.cx.debug_bounds("thrown")?;
    Some(point(one.center().x, one.top() + px(EMOJI / 2.0)))
}

fn assert_near(is: Point<Pixels>, wanted: Point<Pixels>, what: &str) {
    let away = is - wanted;
    let near = |d: Pixels| f32::from(d).abs() <= 1.5;
    assert!(near(away.x) && near(away.y), "{what}: {is:?}, {wanted:?}");
}

#[gpui::test]
fn a_reaction_goes_where_you_right_clicked_and_the_menu_stays_for_more(cx: &mut TestAppContext) {
    let (mut o, people, _) = in_call(cx);
    let ada = people[0];
    let on = tile(&mut o, ada);
    let quarter = on.origin + point(on.size.width * 0.25, on.size.height * 0.5);
    right_click(&mut o, quarter);
    open_reactions(&mut o);
    assert!(rows(&mut o).contains(&"Party".to_owned()));
    o.cx.simulate_keystrokes("down enter");
    o.cx.simulate_keystrokes("down enter");
    let threw = o.shell(|s, _, _| s.threw.clone());
    let emoji: Vec<_> = threw.iter().map(|one| one.emoji.as_str()).collect();
    assert_eq!(emoji, ["❤️", "😂"]);
    for one in threw {
        assert_eq!((one.user_id, one.at), (ada, ThrownAt::Person));
        assert!(one.spot.x.abs_diff(FAR / 4) < 100, "{:?}", one.spot);
        assert!(one.spot.y.abs_diff(FAR / 2) < 100, "{:?}", one.spot);
    }
    o.cx.simulate_keystrokes("escape escape");
    assert!(rows(&mut o).is_empty());
}

#[gpui::test]
fn by_the_keys_it_goes_to_the_middle_of_the_tile(cx: &mut TestAppContext) {
    let (mut o, people, _) = in_call(cx);
    o.keys_to_tile(TileId::Person(people[1]));
    o.cx.simulate_keystrokes("shift-f10");
    open_reactions(&mut o);
    o.cx.simulate_keystrokes("enter");
    let threw = o.shell(|s, _, _| s.threw.clone());
    assert_eq!(threw.len(), 1);
    assert_eq!((threw[0].user_id, threw[0].spot), (people[1], Spot::MIDDLE));
    assert_eq!(threw[0].emoji.as_str(), "👍");
}

/// Someone shares two windows: each is one to throw at, and shows only its own.
#[gpui::test]
fn it_lands_on_the_share_it_was_thrown_at_of_someones_two(cx: &mut TestAppContext) {
    let (mut o, people, lounge) = in_call(cx);
    let (ada, bo) = (people[0], people[1]);
    o.cx.update(|_, cx| cx.set_reduce_motion(true));
    o.shell(|s, _, cx| {
        let mut seats = s.client.voice_in(lounge);
        let share = ShareDto {
            kind: Some(ShareKind::Window),
            since: time::OffsetDateTime::UNIX_EPOCH,
            sound: false,
        };
        for seat in seats.iter_mut().filter(|seat| seat.user_id == ada) {
            (seat.sharing, seat.second_share) = (Some(share), Some(share));
        }
        s.client.pretend_in_call(lounge, seats, YourCamera::Off);
        for share in ShareId::both(ada) {
            s.open_share(share, cx);
        }
        cx.notify();
    });
    o.cx.run_until_parked();
    let shares = [
        ("share-tile", ThrownAt::Screen),
        ("second-share-tile", ThrownAt::SecondScreen),
    ];
    for (tile, at) in shares {
        let on = bounds(&mut o, tile);
        let spot = Spot { x: 2_500, y: 5_000 };
        let place = on.origin + point(on.size.width * 0.25, on.size.height * 0.5);
        comes_at(&mut o, lounge, bo, (ada, at), spot);
        assert_near(emoji(&mut o).expect("it's there"), place, tile);
        o.cx.executor().advance_clock(THERE);
        o.cx.run_until_parked();

        right_click(&mut o, place);
        open_reactions(&mut o);
        o.cx.simulate_keystrokes("enter");
        let threw = o.shell(|s, _, _| std::mem::take(&mut s.threw));
        assert_eq!(threw.len(), 1, "{tile}");
        assert_eq!((threw[0].user_id, threw[0].at), (ada, at));
        assert!(threw[0].spot.x.abs_diff(spot.x) < 100, "{:?}", threw[0]);
        o.cx.simulate_keystrokes("escape escape");
    }
}

/// Your own share takes one too, and has its buttons as before: a press on them throws none,
/// also where one is just landing, and choosing one presses none of them.
#[gpui::test]
fn your_share_takes_one_and_its_buttons_throw_none(cx: &mut TestAppContext) {
    let (mut o, people, lounge) = in_call(cx);
    let mut asked = o.shell(|s, _, cx| {
        s.client
            .pretend_sharing(ShareTarget::Screen(1), ShareStarted::default());
        s.on_event(Some(ClientEvent::ShareChanged), cx);
        s.client.pretend_share_sound()
    });
    o.cx.run_until_parked();
    let me = o.shell(|s, _, _| s.client.user_id());
    let id = TileId::Share(me.into());
    let on = bounds(&mut o, "share-tile");
    let button = |o: &mut Opened<'_>, action| bounds(o, &id.part(named(action).1));
    let stop = button(&mut o, TileAction::StopSharing);
    assert!(on.contains(&stop.origin) && on.contains(&stop.bottom_right()));

    right_click(&mut o, on.center());
    let offered = rows(&mut o);
    for row in [ROW, "Stop sharing"] {
        assert!(offered.contains(&row.to_owned()), "{row}: {offered:?}");
    }
    open_reactions(&mut o);
    o.cx.simulate_keystrokes("enter");
    let threw = o.shell(|s, _, _| std::mem::take(&mut s.threw));
    assert_eq!(threw.len(), 1);
    assert_eq!((threw[0].user_id, threw[0].at), (me, ThrownAt::Screen));
    assert!(!asked.was_stopped(), "it's shared as before");
    o.cx.simulate_keystrokes("escape escape");

    let corner = Spot { x: FAR, y: 0 };
    for _ in 0..3 {
        comes_at(&mut o, lounge, people[0], (me, ThrownAt::Screen), corner);
    }
    o.cx.simulate_click(stop.center(), Modifiers::none());
    o.cx.run_until_parked();
    assert!(asked.was_stopped(), "Stop is over what lands there");
    assert!(o.shell(|s, _, _| s.threw.is_empty()));

    // Hidden from yourself there's no picture to throw at.
    o.shell(|s, _, cx| s.hide_your_share(ShareSlot::First, true, cx));
    o.cx.run_until_parked();
    let on = bounds(&mut o, "share-tile");
    right_click(&mut o, on.origin + point(px(8.0), px(8.0)));
    let offered = rows(&mut o);
    assert!(!offered.contains(&ROW.to_owned()), "{offered:?}");
    assert!(offered.contains(&"Stop sharing".to_owned()), "{offered:?}");
}

/// Folded, the call has only small faces: no picture for a spot to be in.
#[gpui::test]
fn on_a_folded_call_none_is_offered_until_the_tiles_are_back(cx: &mut TestAppContext) {
    let (mut o, people, lounge) = in_call(cx);
    let ada = people[0];
    for folded in [false, true, false] {
        o.shell(|s, _, cx| {
            s.stage_folded = folded.then_some(lounge);
            cx.notify();
        });
        let on = match folded {
            true => bounds(&mut o, &format!("strip-{ada}")),
            false => tile(&mut o, ada),
        };
        right_click(&mut o, on.center());
        let rows = rows(&mut o);
        assert!(!rows.is_empty(), "folded: {folded}");
        assert_eq!(rows.contains(&ROW.to_owned()), !folded, "{rows:?}");
        o.cx.simulate_keystrokes("escape");
    }
}

/// Their camera is large, and their small face stands beside the call's buttons. Each opens
/// one menu, and the picture isn't where the small face was pressed.
#[gpui::test]
fn from_a_small_face_it_goes_to_the_middle_of_their_large_picture(cx: &mut TestAppContext) {
    let (mut o, people, lounge) = in_call(cx);
    let ada = people[0];
    o.shell(|s, _, cx| {
        let mut seats = s.client.voice_in(lounge);
        for seat in seats.iter_mut().filter(|seat| seat.user_id == ada) {
            seat.camera = true;
        }
        s.client.pretend_in_call(lounge, seats, YourCamera::Off);
        s.stage_folded = Some(lounge);
        s.enlarge_camera(Some(ada), cx);
    });
    o.cx.run_until_parked();
    let face = bounds(&mut o, &format!("strip-{ada}")).center();
    let large = bounds(&mut o, "large-picture");
    assert!(!large.contains(&face));
    let near_its_corner = large.origin + point(px(60.0), px(60.0));
    for (at, middle) in [(face, true), (near_its_corner, false)] {
        right_click(&mut o, at);
        assert_eq!(tree(o.cx).with_role("Menu").len(), 1);
        open_reactions(&mut o);
        o.cx.simulate_keystrokes("enter");
        let threw = o.shell(|s, _, _| std::mem::take(&mut s.threw));
        assert_eq!(threw.len(), 1);
        assert_eq!(threw[0].spot == Spot::MIDDLE, middle, "{:?}", threw[0]);
        o.cx.simulate_keystrokes("escape escape");
    }
}

/// The menu is open as the call folds: a reaction chosen then has nowhere to land.
#[gpui::test]
fn once_the_tile_is_gone_none_is_thrown_at_it(cx: &mut TestAppContext) {
    let (mut o, people, lounge) = in_call(cx);
    o.shell(|s, _, cx| {
        s.stage_folded = Some(lounge);
        cx.notify();
    });
    o.cx.run_until_parked();
    o.shell(|s, _, cx| s.throw_from_menu(TileId::Person(people[0]), 0, cx));
    assert!(o.shell(|s, _, _| s.threw.is_empty()));
}

#[gpui::test]
fn on_an_older_server_none_is_offered(cx: &mut TestAppContext) {
    let (mut o, people, _) = in_call(cx);
    o.shell(|s, _, _| s.client.pretend_server_has_thrown_reactions(false));
    let at = tile(&mut o, people[0]).center();
    right_click(&mut o, at);
    let rows = rows(&mut o);
    assert!(
        !rows.is_empty() && !rows.contains(&ROW.to_owned()),
        "{rows:?}"
    );
}

#[gpui::test]
fn it_is_at_its_spot_at_every_window_size_and_then_gone(cx: &mut TestAppContext) {
    let (mut o, people, lounge) = in_call(cx);
    o.cx.update(|_, cx| cx.set_reduce_motion(true));
    let (ada, bo) = (people[0], people[1]);
    comes(&mut o, lounge, ada, bo, Spot { x: 7_000, y: 4_000 });
    for (wide, high) in [(1200.0, 833.0), (720.0, 600.0), (1920.0, 1080.0)] {
        o.cx.simulate_resize(size(px(wide), px(high)));
        o.cx.run_until_parked();
        let on = tile(&mut o, bo);
        let wanted = on.origin + point(on.size.width * 0.7, on.size.height * 0.4);
        let is = emoji(&mut o).expect("it's there");
        assert_near(is, wanted, &format!("{wide} x {high}"));
    }
    o.cx.executor().advance_clock(THERE);
    o.cx.run_until_parked();
    assert!(emoji(&mut o).is_none(), "it's over");
}

#[gpui::test]
fn it_rises_but_with_less_motion_it_stands_still(cx: &mut TestAppContext) {
    let (mut o, people, lounge) = in_call(cx);
    for still in [false, true] {
        o.cx.update(|_, cx| cx.set_reduce_motion(still));
        comes(&mut o, lounge, people[0], people[1], Spot::MIDDLE);
        let from = emoji(&mut o).expect("it's there");
        o.cx.executor().advance_clock(THERE / 2);
        o.shell(|_, _, cx| cx.notify());
        let rose = f32::from(from.y - emoji(&mut o).expect("still").y);
        match still {
            true => assert_eq!(rose, 0.0),
            false => assert!(rose > RISES / 2.0, "{rose}"),
        }
        o.cx.executor().advance_clock(THERE);
        o.cx.run_until_parked();
        assert!(emoji(&mut o).is_none());
    }
}

#[gpui::test]
fn one_near_the_top_stays_on_the_tile_as_it_rises(cx: &mut TestAppContext) {
    let (mut o, people, lounge) = in_call(cx);
    // Ten above it, and it rises more than that.
    let high = f32::from(tile(&mut o, people[0]).size.height);
    let y = ((EMOJI / 2.0 + 10.0) / high * f32::from(FAR)) as u16;
    let spot = Spot { x: FAR / 2, y };
    comes(&mut o, lounge, people[1], people[0], spot);
    o.cx.executor().advance_clock(THERE / 2);
    o.shell(|_, _, cx| cx.notify());
    let on = tile(&mut o, people[0]);
    let one = o.cx.debug_bounds("thrown").expect("there");
    assert!(one.top() >= on.top() - px(0.5), "{one:?} on {on:?}");
}
