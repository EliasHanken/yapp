//! Moving the tiles in the shell: with the keys, by dragging and from the menu, and that
//! it's kept for the room and can be undone.

use std::time::Duration;

use gpui::{Bounds, Modifiers, MouseButton, Pixels, Point, TestAppContext, point, px, size};
use yapp_domain::{ChannelId, ChannelMedium, Role, UserId};
use yapp_protocol::http::{ListWorkspacesResponse, VoiceStateDto};
use yapp_protocol::rooms::RoomDto;

use crate::a11y_tree::tree;
use crate::connection::SHORT_DROP;
use crate::shell_fixture::{Opened, workspace};
use crate::stage::arrange::LaidOut;
use crate::stage::moving::{arrangement, to_keep};
use crate::stage::order::Arrangement;
use crate::stage::shell_tests::{bounds, in_a_call_of, resize, seat, standing};
use crate::stage::{Standing, TileId};
use crate::watch_and_talk::tests::{press, seat as sharing, watching};

/// There's no server here, which a bar says after a moment. It makes the stage lower, so it
/// comes before anything is measured.
fn with_its_bar(o: &mut Opened<'_>) {
    o.cx.executor().advance_clock(SHORT_DROP);
    o.cx.run_until_parked();
}

/// You and three others in a call, two over two.
fn four(cx: &mut TestAppContext) -> (Opened<'_>, Vec<UserId>, ChannelId) {
    let (mut o, people, lounge) = in_a_call_of(cx, 4);
    with_its_bar(&mut o);
    resize(&mut o, [1200.0, 1000.0]);
    let people = standing(&mut o, &people);
    (o, people, lounge)
}

/// The tile the keys are on.
fn on(o: &mut Opened<'_>) -> Option<TileId> {
    o.shell(|s, window, cx| {
        let keys = window.focused(cx)?;
        s.stage_look.tile_with(&keys)
    })
}

/// Tab until the keys are on a tile.
fn tab_to_the_stage(o: &mut Opened<'_>) -> TileId {
    for _ in 0..80 {
        o.press("tab");
        if let Some(tile) = on(o) {
            return tile;
        }
    }
    panic!("Tab never reached a tile");
}

/// Tab to the stage, and then with the arrows, line by line, to the tile `id`.
pub(in crate::stage) fn keys_to(o: &mut Opened<'_>, id: TileId) {
    tab_to_the_stage(o);
    o.press("home");
    let (mut along, mut back) = ("right", "left");
    for _ in 0..80 {
        let at = on(o);
        if at == Some(id) {
            return;
        }
        o.press(along);
        if on(o) == at {
            o.press("down");
            std::mem::swap(&mut along, &mut back);
        }
    }
    panic!("the arrows never reached it");
}

/// Until the tiles have glided to their places.
fn glided(o: &mut Opened<'_>) {
    o.cx.executor().advance_clock(Duration::from_millis(900));
    o.shell(|_, _, cx| cx.notify());
}

fn order(o: &mut Opened<'_>, people: &[UserId]) -> Vec<UserId> {
    glided(o);
    standing(o, people)
}

fn tile(o: &mut Opened<'_>, user: UserId) -> Bounds<Pixels> {
    bounds(o, &format!("tile-{user}"))
}

fn said(o: &mut Opened<'_>, what: &str) -> bool {
    let tree = tree(o.cx);
    let mut said = tree.with_role("Status").into_iter();
    said.any(|node| node.label.as_deref().is_some_and(|l| l.contains(what)))
}

fn mouse_down(o: &mut Opened<'_>, at: Point<Pixels>, button: MouseButton) {
    o.cx.simulate_mouse_down(at, button, Modifiers::none());
    o.cx.run_until_parked();
}

fn mouse_to(o: &mut Opened<'_>, at: Point<Pixels>) {
    o.cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
    o.cx.run_until_parked();
}

fn let_go(o: &mut Opened<'_>, at: Point<Pixels>) {
    o.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    o.cx.run_until_parked();
}

/// The pointer goes to `at`, with nothing pressed.
fn point_at(o: &mut Opened<'_>, at: Point<Pixels>) {
    (o.cx).simulate_mouse_move(at, None, Modifiers::none());
    o.cx.run_until_parked();
}

/// Pick up what's at `from` and carry it to `to`, without letting go.
fn carry(o: &mut Opened<'_>, from: Point<Pixels>, to: Point<Pixels>) {
    point_at(o, from);
    mouse_down(o, from, MouseButton::Left);
    mouse_to(o, from + point(px(4.0), px(0.0)));
    mouse_to(o, from + point(px(12.0), px(0.0)));
    mouse_to(o, to);
}

#[gpui::test]
fn the_stage_is_one_stop_and_the_arrows_go_from_tile_to_tile(cx: &mut TestAppContext) {
    let (mut o, people, _) = four(cx);
    let [a, b, c, d] = people[..] else { panic!() };
    let person = |user| Some(TileId::Person(user));
    assert_eq!(tab_to_the_stage(&mut o), TileId::Person(a));
    o.press("tab");
    assert_eq!(on(&mut o), None, "one stop");
    o.press("shift-tab");
    assert_eq!(on(&mut o), person(a));
    for (key, to) in [
        ("right", b),
        ("down", d),
        ("left", c),
        ("up", a),
        ("up", a),
        ("end", d),
        ("home", a),
    ] {
        o.press(key);
        assert_eq!(on(&mut o), person(to), "{key}");
    }
    // Away and back again, it's where the keys were.
    o.press("down");
    o.press("tab");
    o.press("shift-tab");
    assert_eq!(on(&mut o), person(c));
    assert_eq!(order(&mut o, &people), people, "nobody moved");
}

#[gpui::test]
fn shift_and_an_arrow_moves_it_and_says_where_it_is(cx: &mut TestAppContext) {
    let (mut o, people, _) = four(cx);
    let [a, b, c, d] = people[..] else { panic!() };
    let tile = tab_to_the_stage(&mut o);
    o.press("shift-right");
    assert_eq!(order(&mut o, &people), [b, a, c, d]);
    assert_eq!(on(&mut o), Some(tile), "the keys go with it");
    assert!(said(&mut o, "place 2 of 4, next to"));
    o.press("shift-down");
    assert_eq!(order(&mut o, &people), [b, d, c, a]);
    assert!(said(&mut o, "place 4 of 4"));
    o.press("shift-right");
    assert_eq!(order(&mut o, &people), [b, d, c, a], "no further");
    assert!(said(&mut o, "It can't go further right."));
    // What has other keys held is somebody else's.
    o.press("alt-left");
    assert_eq!(order(&mut o, &people), [b, d, c, a]);
}

#[gpui::test]
fn plus_makes_it_bigger_and_minus_as_the_others(cx: &mut TestAppContext) {
    let (mut o, people, _) = four(cx);
    let before = tile(&mut o, people[1]).size.width;
    tab_to_the_stage(&mut o);
    o.press("+");
    glided(&mut o);
    let (big, other) = (tile(&mut o, people[0]), tile(&mut o, people[1]));
    assert!(big.size.width > other.size.width * 2.0, "{big:?} {other:?}");
    assert!(said(&mut o, "place 1 of 4, bigger."));
    let room = bounds(&mut o, "stage-tiles");
    for user in &people {
        let is = tile(&mut o, *user);
        assert!(is.right() <= room.right() + px(0.5) && is.bottom() <= room.bottom() + px(0.5));
    }
    o.press("-");
    glided(&mut o);
    assert_eq!(tile(&mut o, people[0]).size.width, before);
}

#[gpui::test]
fn dragged_onto_another_they_change_places(cx: &mut TestAppContext) {
    let (mut o, people, _) = four(cx);
    let [a, b, c, d] = people[..] else { panic!() };
    let (from, to) = (tile(&mut o, a).center(), tile(&mut o, d).center());
    carry(&mut o, from, to);
    assert_eq!(order(&mut o, &people), [d, b, c, a], "as it would be");
    assert!(o.cx.debug_bounds("dragged-tile").is_some());
    let_go(&mut o, to);
    assert_eq!(order(&mut o, &people), [d, b, c, a]);
    assert!(o.cx.debug_bounds("dragged-tile").is_none());

    // Back over where it stood, or outside: nothing happens.
    let from = tile(&mut o, a).center();
    let other = tile(&mut o, b).center();
    carry(&mut o, from, other);
    mouse_to(&mut o, point(px(20.0), px(20.0)));
    assert_eq!(order(&mut o, &people), [d, b, c, a]);
    let_go(&mut o, point(px(20.0), px(20.0)));
    assert_eq!(order(&mut o, &people), [d, b, c, a]);
}

#[gpui::test]
fn escape_during_a_drag_puts_everything_back(cx: &mut TestAppContext) {
    let (mut o, people, _) = four(cx);
    let (from, to) = (
        tile(&mut o, people[0]).center(),
        tile(&mut o, people[3]).center(),
    );
    carry(&mut o, from, to);
    assert_ne!(order(&mut o, &people), people);
    o.press("escape");
    assert_eq!(order(&mut o, &people), people);
    let_go(&mut o, to);
    assert_eq!(order(&mut o, &people), people);
    assert!(!o.shell(|s, _, _| s.stage_look.is_arranged()));
}

/// Ada's screen and Bo's, on the stage.
fn two_shares(cx: &mut TestAppContext) -> (Opened<'_>, UserId) {
    let mut o = watching(cx, 1200.0);
    let bo = o.shell(|s, _, cx| {
        let (lounge, bo) = (s.channel.expect("open"), UserId::new());
        s.client.pretend_voice_joined(sharing(lounge, bo, true));
        s.client.watch_share(bo);
        s.enlarge_share(None, cx);
        bo
    });
    o.cx.run_until_parked();
    (o, bo)
}

#[gpui::test]
fn a_press_that_slips_is_still_a_press(cx: &mut TestAppContext) {
    let (mut o, _) = two_shares(cx);
    // The last share drawn.
    let at = bounds(&mut o, "share-tile").center();
    mouse_down(&mut o, at, MouseButton::Left);
    mouse_to(&mut o, at + point(px(4.0), px(0.0)));
    let_go(&mut o, at + point(px(4.0), px(0.0)));
    assert!(o.shell(|s, _, _| s.large_tile()).is_some(), "it's large");
    assert!(!o.shell(|s, _, _| s.stage_look.is_arranged()));
}

/// The pointer is far already when it's first heard of again: how far it went is from where
/// it was pressed.
#[gpui::test]
fn a_quick_flick_is_no_press(cx: &mut TestAppContext) {
    let (mut o, _) = two_shares(cx);
    let at = bounds(&mut o, "share-tile").center();
    let there = at + point(px(40.0), px(0.0));
    point_at(&mut o, at);
    mouse_down(&mut o, at, MouseButton::Left);
    mouse_to(&mut o, there);
    let_go(&mut o, there);
    assert!(o.shell(|s, _, _| s.large_tile()).is_none(), "not large");
}

#[gpui::test]
fn nor_is_one_of_the_corner(cx: &mut TestAppContext) {
    let (mut o, people, _) = four(cx);
    let corner = TileId::Person(people[0]).part("corner");
    let at = bounds(&mut o, &corner).center();
    let there = at - point(px(20.0), px(20.0));
    point_at(&mut o, at);
    // Whatever was pressed before isn't where this one began.
    o.shell(|s, _, _| s.stage_look.arranging.pressed = there);
    mouse_down(&mut o, at, MouseButton::Left);
    mouse_to(&mut o, there);
    let_go(&mut o, there);
    assert!(!o.shell(|s, _, _| s.stage_look.is_arranged()), "not bigger");
}

#[gpui::test]
fn a_press_of_the_corner_that_slips_is_still_a_press(cx: &mut TestAppContext) {
    let (mut o, people, _) = four(cx);
    let corner = TileId::Person(people[0]).part("corner");
    let at = bounds(&mut o, &corner).center();
    let there = at + point(px(4.0), px(0.0));
    point_at(&mut o, at);
    mouse_down(&mut o, at, MouseButton::Left);
    mouse_to(&mut o, there);
    let_go(&mut o, there);
    assert!(o.shell(|s, _, _| s.stage_look.is_arranged()), "bigger");
}

/// The buttons on a tile are pressed, never dragged, and only the tile with the keys has
/// its own among the stops.
#[gpui::test]
fn a_tile_s_buttons_are_its_own(cx: &mut TestAppContext) {
    let (mut o, bo) = two_shares(cx);
    tab_to_the_stage(&mut o);
    let mut stops = 0;
    for _ in 0..12 {
        o.press("tab");
        let tree = tree(o.cx);
        let mut on = (tree.nodes.iter()).filter(|n| Some(&n.key) == tree.focus.as_ref());
        let label = on.next().and_then(|n| n.label.clone());
        stops += usize::from(label.as_deref() == Some("Stop watching"));
    }
    assert_eq!(stops, 1);
    let id = TileId::Share(bo.into());
    let stop = bounds(&mut o, &id.part("Stop watching"));
    mouse_down(&mut o, stop.center(), MouseButton::Left);
    mouse_to(&mut o, stop.center() + point(px(4.0), px(0.0)));
    mouse_to(&mut o, stop.center() + point(px(60.0), px(60.0)));
    assert!(o.cx.debug_bounds("dragged-tile").is_none());
    let_go(&mut o, stop.center());
    assert!(o.shell(|s, _, _| s.large_tile()).is_none());
}

#[gpui::test]
fn its_corner_makes_it_bigger_dragged_or_pressed(cx: &mut TestAppContext) {
    let (mut o, people, _) = four(cx);
    let bigger = |o: &mut Opened<'_>| {
        glided(o);
        let (one, other) = (tile(o, people[0]), tile(o, people[1]));
        one.size.width > other.size.width * 2.0
    };
    let corner = TileId::Person(people[0]).part("corner");
    let at = bounds(&mut o, &corner).center();
    // It's there under the pointer.
    point_at(&mut o, at);
    press(&mut o, at, 1);
    assert!(bigger(&mut o));
    let at = bounds(&mut o, &corner).center();
    press(&mut o, at, 1);
    assert!(!bigger(&mut o));

    let is = tile(&mut o, people[0]);
    let at = bounds(&mut o, &corner).center();
    carry(
        &mut o,
        at,
        at + point(is.size.width * 0.8, is.size.height * 0.8),
    );
    assert!(bigger(&mut o), "as it would be");
    o.press("escape");
    assert!(!bigger(&mut o));
    let_go(&mut o, at);
    let to = at + point(is.size.width * 0.8, is.size.height * 0.8);
    carry(&mut o, at, to);
    let_go(&mut o, to);
    assert!(bigger(&mut o));
}

#[gpui::test]
fn every_tile_s_menu_moves_it_and_makes_it_bigger(cx: &mut TestAppContext) {
    let (mut o, people, _) = four(cx);
    let [a, b, c, d] = people[..] else { panic!() };
    let at = tile(&mut o, a).center();
    mouse_down(&mut o, at, MouseButton::Right);
    let rows = tree(o.cx);
    assert!(rows.has("MenuItem", "Bigger"), "a face too");
    assert!(rows.has("MenuItem", "Move the tile"));
    o.press("escape");
    // By keyboard, of the tile it's opened from.
    tab_to_the_stage(&mut o);
    o.press("shift-f10");
    for _ in 0..3 {
        let rows = tree(o.cx);
        let mut on = (rows.nodes.iter()).filter(|n| Some(&n.key) == rows.active.as_ref());
        if on.any(|n| n.label.as_deref() == Some("Move the tile")) {
            break;
        }
        o.press("down");
    }
    o.press("right");
    let rows = tree(o.cx);
    assert!(rows.has("MenuItem", "Right") && rows.has("MenuItem", "Down"));
    assert!(!rows.has("MenuItem", "Left"), "nobody's there");
    o.press("enter");
    o.cx.run_until_parked();
    assert_eq!(order(&mut o, &people), [b, a, c, d]);
    assert_eq!(on(&mut o), Some(TileId::Person(a)), "the keys are back");
}

/// Small, with four bigger ones close round it: there's one under it, but no change of two
/// takes it down.
#[test]
fn the_menu_has_the_ways_that_work() {
    let call = ChannelId::new();
    let tiles: Vec<TileId> = (0..5).map(|_| TileId::Person(UserId::new())).collect();
    let mut stage = Standing::new(None, None, Default::default());
    stage.order.follow(call, &tiles);
    for tile in &tiles[1..] {
        stage.order.make_bigger(*tile, true);
    }
    let room = size(px(876.0), px(360.0));
    let columns = None;
    stage.is_laid_out(LaidOut::Stage { room, columns }, &tiles);
    let ways = |open| stage.moves(tiles[0], open).map(|moves| moves.ways);
    assert_eq!(ways(false), Some([false, true, false, true]), "who's there");
    assert_eq!(ways(true), Some([false, true, false, false]));
}

#[gpui::test]
fn whoever_comes_stands_last_and_whoever_is_back_where_they_were(cx: &mut TestAppContext) {
    let (mut o, people, lounge) = four(cx);
    let [a, b, c, d] = people[..] else { panic!() };
    tab_to_the_stage(&mut o);
    o.press("shift-right");
    let new = UserId::new();
    let now = |o: &mut Opened<'_>, there: &[UserId]| {
        let seats = there.iter().map(|user| seat(lounge, *user)).collect();
        o.shell(|s, _, cx| {
            s.client.pretend_in_voice(lounge, seats);
            cx.notify();
        });
        order(o, there)
    };
    assert_eq!(now(&mut o, &[new, a, b, c, d]), [b, a, c, d, new]);
    assert_eq!(now(&mut o, &[new, a, c, d]), [a, c, d, new], "no hole");
    assert_eq!(now(&mut o, &[new, a, b, c, d]), [b, a, c, d, new]);
}

/// You're in the call in `room` now, with `there`.
fn in_voice(o: &mut Opened<'_>, room: ChannelId, there: &[UserId]) {
    let seats = there.iter().map(|user| seat(room, *user)).collect();
    o.shell(|s, _, cx| {
        s.client.pretend_in_voice(room, seats);
        cx.notify();
    });
    o.cx.run_until_parked();
}

fn in_another_call(o: &mut Opened<'_>) {
    let me = o.shell(|s, _, _| s.client.user_id());
    in_voice(o, ChannelId::new(), &[me]);
}

#[gpui::test]
fn the_room_looks_the_same_next_time(cx: &mut TestAppContext) {
    let (mut o, people, lounge) = four(cx);
    let [a, b, c, d] = people[..] else { panic!() };
    tab_to_the_stage(&mut o);
    o.press("shift-right");
    o.press("+");
    in_another_call(&mut o);
    in_voice(&mut o, lounge, &[d, c, b, a]);
    glided(&mut o);
    let (one, other) = (tile(&mut o, a), tile(&mut o, b));
    assert!(one.size.width > other.size.width * 2.0, "still bigger");
    assert!((other.top(), other.left()) < (one.top(), one.left()));
    // It's written down for the next start too.
    let kept = o.until(|s| s.client.arranged_rooms().of(lounge).is_some());
    assert!(kept);
}

#[gpui::test]
fn tidy_puts_all_back_and_undo_your_arrangement(cx: &mut TestAppContext) {
    let (mut o, people, _) = four(cx);
    let [a, b, c, d] = people[..] else { panic!() };
    let button = |o: &mut Opened<'_>| o.cx.debug_bounds("tidy");
    assert!(button(&mut o).is_none(), "nothing to tidy");
    tab_to_the_stage(&mut o);
    o.press("shift-right");
    assert!(button(&mut o).is_some());
    o.press("0");
    assert_eq!(order(&mut o, &people), people);
    assert!(button(&mut o).is_none());
    o.cx.simulate_keystrokes("cmd-z");
    o.cx.run_until_parked();
    assert_eq!(order(&mut o, &people), [b, a, c, d]);
    // By its button, and from the empty stage's menu.
    let at = button(&mut o).expect("arranged again").center();
    press(&mut o, at, 1);
    assert_eq!(order(&mut o, &people), people);
    o.cx.simulate_keystrokes("cmd-z");
    let stage = bounds(&mut o, "stage");
    let empty = stage.origin + point(px(4.0), px(4.0));
    mouse_down(&mut o, empty, MouseButton::Right);
    assert!(tree(o.cx).has("MenuItem", "Tidy"));
    o.press("down");
    o.press("enter");
    o.cx.run_until_parked();
    assert_eq!(order(&mut o, &people), people);
}

/// What you did since isn't undone with it: the offer goes with the next change, and stays
/// while there's none.
#[gpui::test]
fn undo_is_offered_until_you_move_a_tile_again(cx: &mut TestAppContext) {
    let (mut o, people, _) = four(cx);
    let [a, b, c, d] = people[..] else { panic!() };
    let offered =
        |o: &mut Opened<'_>| o.shell(|s, _, _| s.toasts.showing().is_some_and(|(_, undo)| undo));
    tab_to_the_stage(&mut o);
    o.press("shift-right");
    o.press("0");
    // As the others already.
    o.press("-");
    assert!(offered(&mut o));
    o.press("shift-down");
    let moved = order(&mut o, &people);
    assert_ne!(moved, people);
    assert!(!offered(&mut o));
    o.cx.simulate_keystrokes("cmd-z");
    o.cx.run_until_parked();
    assert_eq!(order(&mut o, &people), moved);
    // Another toast isn't its to take away.
    o.press("0");
    o.shell(|s, _, cx| s.show_toast("Sent", None, cx));
    o.press("shift-right");
    assert_eq!(order(&mut o, &people), [b, a, c, d]);
    let toast = o.shell(|s, _, _| s.toasts.showing().map(|(text, _)| text.to_string()));
    assert_eq!(toast.as_deref(), Some("Sent"));
}

#[test]
fn what_is_kept_says_who_is_away_longest() {
    let tiles: Vec<TileId> = (0..4).map(|_| TileId::Person(UserId::new())).collect();
    let arranged = Arrangement {
        bigger: [tiles[1]].into(),
        away: vec![tiles[3], tiles[0]],
        tiles,
    };
    let kept = to_keep(&arranged);
    let away: Vec<u32> = kept.iter().map(|tile| tile.away).collect();
    assert_eq!(away, [1, 0, 0, 2]);
    assert_eq!(arrangement(&kept), arranged);
}

/// The toast is still there once you've left, and what it offers isn't lost.
#[gpui::test]
fn undo_after_you_left_gives_the_room_its_arrangement_back(cx: &mut TestAppContext) {
    let (mut o, people, lounge) = four(cx);
    let [a, b, c, d] = people[..] else { panic!() };
    tab_to_the_stage(&mut o);
    o.press("shift-right");
    o.press("0");
    in_another_call(&mut o);
    o.cx.simulate_keystrokes("cmd-z");
    o.cx.run_until_parked();
    in_voice(&mut o, lounge, &[d, c, b, a]);
    assert_eq!(order(&mut o, &people), [b, a, c, d]);
}

/// A call that isn't kept is over, and its arrangement with it: that's said.
#[gpui::test]
fn undo_after_a_call_that_isnt_kept_says_so(cx: &mut TestAppContext) {
    let (mut o, ..) = four(cx);
    tab_to_the_stage(&mut o);
    o.press("shift-right");
    o.press("0");
    o.shell(|s, _, _| s.workspaces.clear());
    in_another_call(&mut o);
    o.cx.simulate_keystrokes("cmd-z");
    o.cx.run_until_parked();
    let toast = o.shell(|s, _, _| s.toasts.showing().map(|(text, _)| text.to_string()));
    assert_eq!(
        toast.as_deref(),
        Some("How the tiles stood went with the call")
    );
}

/// You and five others with their cameras on, and how wide each is asked for once the sizes
/// have rested.
fn with_cameras(cx: &mut TestAppContext) -> (Opened<'_>, Vec<UserId>) {
    let (mut o, people, lounge) = in_a_call_of(cx, 6);
    with_its_bar(&mut o);
    resize(&mut o, [820.0, 640.0]);
    let me = o.shell(|s, _, _| s.client.user_id());
    let others: Vec<UserId> = people.into_iter().filter(|user| *user != me).collect();
    let theirs = others.clone();
    o.shell(|s, _, cx| {
        for user in theirs {
            let seat = seat(lounge, user);
            (s.client).pretend_voice_joined(VoiceStateDto {
                camera: true,
                ..seat
            });
        }
        cx.notify();
    });
    o.cx.run_until_parked();
    (o, others)
}

fn asked(o: &mut Opened<'_>, user: UserId) -> u32 {
    for _ in 0..2 {
        // By the clock on the wall too, which says how long a size has rested.
        glided(o);
        o.cx.run_until_parked();
    }
    o.shell(|s, _, _| s.client.pretend_cameras_asked()[&user].width)
}

#[gpui::test]
fn a_bigger_camera_is_asked_for_bigger(cx: &mut TestAppContext) {
    let (mut o, others) = with_cameras(cx);
    let (one, other) = (others[0], others[1]);
    assert_eq!(asked(&mut o, one), asked(&mut o, other));
    keys_to(&mut o, TileId::Person(one));
    o.press("+");
    let (bigger, usual) = (asked(&mut o, one), asked(&mut o, other));
    assert!(bigger > usual, "{bigger} and {usual}");
}

/// Then nobody is bigger than anyone: they're drawn, asked for and named so.
#[gpui::test]
fn all_of_them_bigger_are_as_big_as_the_others(cx: &mut TestAppContext) {
    let (mut o, others) = with_cameras(cx);
    let me = o.shell(|s, _, _| s.client.user_id());
    let before = asked(&mut o, others[0]);
    for user in others.iter().copied().chain([me]) {
        assert!(!said(&mut o, "as big as"));
        o.keys_to_tile(TileId::Person(user));
        o.press("+");
    }
    assert!(said(&mut o, ", as big as the others, next to"));
    assert!(!said(&mut o, ", bigger"));
    assert_eq!(asked(&mut o, others[0]), before);
}

#[gpui::test]
fn whom_you_watch_is_bigger_until_you_stop(cx: &mut TestAppContext) {
    let (mut o, bo) = two_shares(cx);
    keys_to(&mut o, TileId::Share(bo.into()));
    let bigger = |o: &mut Opened<'_>| {
        glided(o);
        o.shell(|s, _, _| {
            (
                s.stage_look.is_bigger(TileId::Share(bo.into())),
                s.stage_look.is_arranged(),
            )
        })
    };
    o.press("h");
    assert_eq!(bigger(&mut o), (false, false));
    o.press("h");
    assert_eq!(bigger(&mut o), (true, true), "and Tidy evens them");
    let lounge = o.shell(|s, _, _| s.channel.expect("open"));
    let kept = o.shell(|s, _, _| s.client.arranged_rooms().of(lounge).is_some());
    assert!(!kept, "it isn't how you arranged the room");
    o.press("0");
    assert_eq!(bigger(&mut o), (false, false));
    o.cx.simulate_keystrokes("cmd-z");
    assert_eq!(bigger(&mut o), (true, true));
    o.press("h");
    assert_eq!(bigger(&mut o), (false, false), "watched no longer");
}

/// A temporary room is gone tomorrow: how it's arranged lasts as long as the call.
#[gpui::test]
fn a_temporary_room_is_arranged_for_the_call_only(cx: &mut TestAppContext) {
    let (mut o, people, lounge) = four(cx);
    let client = o.shell(|s, _, _| s.client.clone());
    client.pretend_server_has_rooms();
    assert!(o.shell(|s, _, _| s.keeps_tiles_of(lounge)));
    assert!(
        !o.shell(|s, _, _| s.keeps_tiles_of(ChannelId::new())),
        "a direct call"
    );
    let mut home = workspace("Home", Role::Member, &["lounge"]);
    home.channels[0].id = lounge;
    home.channels[0].medium = ChannelMedium::Voice;
    home.channels[0].room = Some(RoomDto {
        made_by: Some(people[0]),
    });
    let listed = client.list_for_tests(ListWorkspacesResponse {
        workspaces: vec![home],
        direct: Vec::new(),
    });
    o.rt.block_on(listed).expect("listed");
    assert!(!o.shell(|s, _, _| s.keeps_tiles_of(lounge)));
    tab_to_the_stage(&mut o);
    o.press("shift-right");
    assert_ne!(order(&mut o, &people), people);
    assert!(!o.shell(|s, _, _| s.client.arranged_rooms().of(lounge).is_some()));
}

#[gpui::test]
fn h_hides_yours_and_shows_it_again(cx: &mut TestAppContext) {
    let (mut o, bo) = two_shares(cx);
    let watched =
        |o: &mut Opened<'_>| o.shell(|s, _, _| s.client.watched_shares().contains(&bo.into()));
    keys_to(&mut o, TileId::Share(bo.into()));
    assert!(watched(&mut o));
    o.press("h");
    assert!(!watched(&mut o));
    o.press("h");
    assert!(watched(&mut o));
}

/// Along something large they're one row, of one size.
#[gpui::test]
fn they_move_along_something_large_too(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let me = o.shell(|s, _, _| s.client.user_id());
    let first = tab_to_the_stage(&mut o);
    let at = |o: &mut Opened<'_>| {
        glided(o);
        tile(o, me)
    };
    let before = at(&mut o);
    assert!(o.cx.debug_bounds("large-strip").is_some());
    let sideways = {
        let strip = bounds(&mut o, "large-strip").size;
        strip.width > strip.height
    };
    o.press(if sideways { "right" } else { "down" });
    assert_ne!(on(&mut o), Some(first));
    o.press(if sideways { "shift-left" } else { "shift-up" });
    let after = at(&mut o);
    assert_ne!(before.origin, after.origin);
    o.press("+");
    assert_eq!(at(&mut o).size, before.size, "all of one size there");
}
