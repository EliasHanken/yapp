//! One tile large, with the others along it.

use std::collections::HashSet;

use gpui::{Bounds, Pixels, TestAppContext, point, px, size};
use yapp_client_core::call::YourCamera;
use yapp_domain::UserId;
use yapp_protocol::http::VoiceStateDto;

use crate::a11y_tree::tree;
use crate::shell_fixture::{Opened, TIGHT};
use crate::stage::TileId;
use crate::stage::moving::shell_tests::keys_to;
use crate::ui::in_view::place_with_keys;
use crate::watch_and_talk::tests::{press, seat, shows, watching};

/// Ada's screen large, with Bo's beside it: Ada and Bo.
fn two_shares(cx: &mut TestAppContext, width: f32) -> (Opened<'_>, [UserId; 2]) {
    let mut o = watching(cx, width);
    let who = o.shell(|s, _, cx| {
        let (ada, bo) = (s.enlarged_share.expect("Ada's").user, UserId::new());
        let lounge = s.channel.expect("open");
        s.client.pretend_voice_joined(seat(lounge, bo, true));
        s.client.watch_share(bo);
        cx.notify();
        [ada, bo]
    });
    o.cx.run_until_parked();
    (o, who)
}

fn large(o: &mut Opened<'_>) -> Option<TileId> {
    o.shell(|s, _, _| s.large_tile())
}

fn strip(o: &mut Opened<'_>) -> Option<Bounds<Pixels>> {
    o.cx.debug_bounds("large-strip")
}

#[gpui::test]
fn the_others_stand_along_it_and_a_press_makes_that_one_large(cx: &mut TestAppContext) {
    let (mut o, [ada, bo]) = two_shares(cx, 1200.0);
    assert_eq!(large(&mut o), Some(TileId::Share(ada.into())));
    let along = strip(&mut o).expect("a strip");
    let picture = o.cx.debug_bounds("large-picture").expect("large");
    assert!(along.left() >= picture.right() || along.top() >= picture.bottom());
    assert!(picture.size.width > along.size.width * 2.0 || picture.size.height > px(300.0));

    let theirs = o.cx.debug_bounds("share-tile").expect("Bo's");
    assert!(along.contains(&theirs.center()));
    press(&mut o, theirs.center(), 1);
    assert_eq!(large(&mut o), Some(TileId::Share(bo.into())));
}

#[gpui::test]
fn a_double_click_in_the_strip_is_for_one_of_them(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.shell(|s, _, cx| {
        let lounge = s.channel.expect("open");
        for user in [UserId::new(), UserId::new()] {
            s.client.pretend_voice_joined(seat(lounge, user, true));
            s.client.watch_share(user);
        }
        cx.notify();
    });
    o.cx.run_until_parked();
    // The last of the shares drawn.
    let theirs = o.cx.debug_bounds("share-tile").expect("a share").center();
    press(&mut o, theirs, 1);
    let one = large(&mut o);
    let next = o.cx.debug_bounds("share-tile").expect("another's");
    assert!(next.contains(&theirs), "has come under the pointer");
    press(&mut o, theirs, 2);
    assert_eq!(large(&mut o), one, "it stays");
}

/// More of them than there's room for: the arrows bring each into sight, sideways and down.
#[gpui::test]
fn the_keys_are_never_on_a_tile_out_of_sight(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.shell(|s, _, cx| {
        let lounge = s.channel.expect("open");
        for _ in 0..14 {
            let user = UserId::new();
            s.client.pretend_voice_joined(seat(lounge, user, true));
            s.client.watch_share(user);
        }
        cx.notify();
    });
    for (wide, sideways) in [(1200.0, true), (1900.0, false)] {
        o.cx.simulate_resize(size(px(wide), px(800.0)));
        o.cx.run_until_parked();
        let along = strip(&mut o).expect("a strip");
        assert_eq!(along.size.width > along.size.height, sideways);
        let mut on_shares = HashSet::new();
        while !o.shell(|s, window, cx| {
            let keys = window.focused(cx);
            keys.is_some_and(|keys| s.stage_look.tile_with(&keys).is_some())
        }) {
            o.press("tab");
        }
        // To the first, all along them, and back.
        let (there, back) = if sideways {
            ("right", "left")
        } else {
            ("down", "up")
        };
        let ways = [vec!["home"], vec![there; 20], vec![back; 20], vec!["end"]];
        for key in ways.concat() {
            o.press(key);
            o.cx.run_until_parked();
            let on = o.shell(|s, window, cx| {
                let keys = window.focused(cx)?;
                s.stage_look.tile_with(&keys)
            });
            on_shares.insert(on.expect("a tile"));
            let at = o.cx.update(|_, cx| place_with_keys(cx)).expect("its place");
            let whole = at.left() >= along.left() && at.right() <= along.right();
            let whole = whole && at.top() >= along.top() && at.bottom() <= along.bottom();
            assert!(whole, "{wide}: {at:?} in {along:?}");
        }
        assert!(on_shares.len() >= 14, "{on_shares:?}");
    }
}

#[gpui::test]
fn everything_in_it_is_reached_by_keyboard_and_escape_goes_back(cx: &mut TestAppContext) {
    let (mut o, [_, bo]) = two_shares(cx, 1200.0);
    keys_to(&mut o, TileId::Share(bo.into()));
    o.press("enter");
    assert_eq!(large(&mut o), Some(TileId::Share(bo.into())));
    o.press("escape");
    assert_eq!(large(&mut o), None);
    o.cx.run_until_parked();
    let on = o.shell(|s, window, cx| {
        let keys = window.focused(cx).expect("somewhere");
        s.stage_look.tile_with(&keys)
    });
    assert_eq!(on, Some(TileId::Share(bo.into())), "on its tile again");
}

/// Making one large and going back moves nobody.
#[gpui::test]
fn the_tiles_keep_their_order(cx: &mut TestAppContext) {
    let (mut o, [ada, bo]) = two_shares(cx, 1200.0);
    let order = |o: &mut Opened<'_>| {
        let tiles = tree(o.cx);
        let labels = tiles.nodes.iter().filter_map(|n| n.label.clone());
        labels.filter(|l| l.contains("enlarge")).count()
    };
    o.press("escape");
    assert_eq!((large(&mut o), order(&mut o)), (None, 2));
    let places = |o: &mut Opened<'_>| {
        o.shell(|s, _, cx| {
            let lounge = s.channel.expect("open");
            let people = s.client.voice_in(lounge);
            let shared = s.shared_tiles_in(&people);
            let all = s.standing(lounge, true, people, shared, vec![], cx);
            all.iter().map(|tile| tile.id()).collect::<Vec<_>>()
        })
    };
    let before = places(&mut o);
    for user in [bo, ada] {
        o.shell(|s, _, cx| s.enlarge_share(Some(user.into()), cx));
        o.cx.run_until_parked();
        assert_eq!(places(&mut o), before);
    }
}

#[gpui::test]
fn without_room_for_a_strip_their_faces_are_by_the_buttons(cx: &mut TestAppContext) {
    let (mut o, _) = two_shares(cx, 1200.0);
    let count = |o: &mut Opened<'_>| tree(o.cx).has("List", "In the call");
    assert!(count(&mut o));
    let me = o.shell(|s, _, _| s.client.user_id());
    let face: &'static str = Box::leak(format!("tile-{me}").into_boxed_str());
    assert!(shows(&mut o, face), "you're among the others");
    o.cx.simulate_resize(size(px(TIGHT), px(400.0)));
    o.cx.run_until_parked();
    assert!(strip(&mut o).is_none() && shows(&mut o, "call-strip"));
    assert!(!o.shell(|s, _, _| s.call_tiles_in_view()));
    o.cx.simulate_resize(size(px(1200.0), px(800.0)));
    o.cx.run_until_parked();
    assert!(strip(&mut o).is_some());
    assert!(o.shell(|s, _, _| s.call_tiles_in_view()));
}

#[gpui::test]
fn a_picture_alone_has_none(cx: &mut TestAppContext) {
    let (mut o, _) = two_shares(cx, 1200.0);
    o.cx.simulate_keystrokes("cmd-shift-f");
    o.cx.run_until_parked();
    assert!(strip(&mut o).is_none());
    assert!(!o.shell(|s, _, _| s.call_tiles_in_view()));
}

/// Ada's screen large, and `count` people with their cameras on along it.
fn with_cameras(cx: &mut TestAppContext, count: usize) -> (Opened<'_>, Vec<UserId>) {
    let mut o = watching(cx, 1200.0);
    let people: Vec<UserId> = (0..count).map(|_| UserId::new()).collect();
    let theirs = people.clone();
    o.shell(|s, _, cx| {
        let lounge = s.channel.expect("open");
        for user in theirs {
            let with_camera = VoiceStateDto {
                camera: true,
                ..seat(lounge, user, false)
            };
            s.client.pretend_voice_joined(with_camera);
        }
        cx.notify();
    });
    o.cx.run_until_parked();
    (o, people)
}

/// Whose cameras are asked for now.
fn asked(o: &mut Opened<'_>) -> Vec<UserId> {
    o.shell(|s, _, _| s.client.pretend_cameras_asked().into_keys().collect())
}

#[gpui::test]
fn the_cameras_along_it_are_asked_for_while_theyre_there(cx: &mut TestAppContext) {
    let (mut o, people) = with_cameras(cx, 2);
    assert_eq!(asked(&mut o).len(), people.len());
    // No strip, no cameras: known with the very draw that has none.
    for (width, height, there) in [(TIGHT, 400.0, 0), (1200.0, 800.0, 2)] {
        o.cx.simulate_resize(size(px(width), px(height)));
        assert_eq!(strip(&mut o).is_some(), there > 0);
        assert_eq!(asked(&mut o).len(), there, "{width} x {height}");
    }
    o.cx.simulate_keystrokes("cmd-shift-f");
    o.cx.run_until_parked();
    assert!(asked(&mut o).is_empty(), "nor beside a picture alone");
}

/// Nine are received at most: those you see, wherever you scrolled.
#[gpui::test]
fn whom_you_scroll_to_is_asked_for(cx: &mut TestAppContext) {
    let (mut o, people) = with_cameras(cx, 24);
    let along = o.shell(|s, _, cx| {
        let lounge = s.channel.expect("open");
        let seats = s.client.voice_in(lounge);
        let all = s.standing(lounge, true, seats, vec![], vec![], cx);
        let who = all.iter().map(|tile| tile.id().whose());
        who.collect::<Vec<_>>()
    });
    let mut along = along.into_iter().filter(|user| people.contains(user));
    let (first, last) = (along.next().expect("one"), along.next_back().expect("more"));
    let has = |o: &mut Opened<'_>, user: UserId| asked(o).contains(&user);
    assert!(has(&mut o, first) && !has(&mut o, last));
    o.shell(|s, _, cx| {
        let scroll = &s.stage_look.strip_scroll;
        scroll.set_offset(-point(scroll.max_offset().x, scroll.max_offset().y));
        cx.notify();
    });
    o.cx.run_until_parked();
    assert!(has(&mut o, last));
}

/// Your own picture isn't drawn thirty times a second where nobody sees it.
#[gpui::test]
fn your_own_camera_isnt_drawn_while_your_tile_is_scrolled_away(cx: &mut TestAppContext) {
    let (mut o, _) = with_cameras(cx, 24);
    o.shell(|s, _, cx| {
        let lounge = s.channel.expect("open");
        let seats = s.client.voice_in(lounge);
        s.client.pretend_in_call(lounge, seats, YourCamera::On);
        cx.notify();
    });
    let mut drawn = Vec::new();
    for to_the_end in [false, true] {
        o.shell(|s, _, cx| {
            let scroll = &s.stage_look.strip_scroll;
            let far = scroll.max_offset();
            let to = if to_the_end {
                -point(far.x, far.y)
            } else {
                point(px(0.0), px(0.0))
            };
            scroll.set_offset(to);
            cx.notify();
        });
        o.cx.run_until_parked();
        drawn.push(o.shell(|s, _, _| {
            let me = s.client.user_id();
            let seen = s.stage_look.seen_along().expect("a strip").contains(&me);
            (seen, s.your_camera_drawn((1200.0, 800.0)).is_some())
        }));
    }
    drawn.sort_unstable();
    assert_eq!(
        drawn,
        [(false, false), (true, true)],
        "seen at one end only"
    );
}
