//! One tile large, with the others along it.

use gpui::{Bounds, Pixels, TestAppContext, px, size};
use yapp_domain::UserId;

use crate::a11y_tree::tree;
use crate::shell_fixture::Opened;
use crate::stage::TileId;
use crate::watch_and_talk::tests::{press, seat, shows, watching};

/// Ada's screen large, with Bo's beside it: Ada and Bo.
fn two_shares(cx: &mut TestAppContext, width: f32) -> (Opened<'_>, [UserId; 2]) {
    let mut o = watching(cx, width);
    let who = o.shell(|s, _, cx| {
        let (ada, bo) = (s.enlarged_share.expect("Ada's"), UserId::new());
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
    assert_eq!(large(&mut o), Some(TileId::Share(ada)));
    let along = strip(&mut o).expect("a strip");
    let picture = o.cx.debug_bounds("large-picture").expect("large");
    assert!(along.left() >= picture.right() || along.top() >= picture.bottom());
    assert!(picture.size.width > along.size.width * 2.0 || picture.size.height > px(300.0));

    let theirs = o.cx.debug_bounds("share-tile").expect("Bo's");
    assert!(along.contains(&theirs.center()));
    press(&mut o, theirs.center(), 1);
    assert_eq!(large(&mut o), Some(TileId::Share(bo)));
    // A double-click began there: what has come under the pointer isn't pressed.
    press(&mut o, theirs.center(), 2);
    assert_eq!(large(&mut o), Some(TileId::Share(bo)), "it stays");
}

#[gpui::test]
fn everything_in_it_is_reached_by_keyboard_and_escape_goes_back(cx: &mut TestAppContext) {
    let (mut o, [_, bo]) = two_shares(cx, 1200.0);
    let name = o.shell(|s, _, _| s.brings(TileId::Share(bo)).expect("shared").name);
    // Both are called the same: one of them is large, the other is a tile.
    o.tab_to(&format!("{name}, enlarge"));
    o.press("enter");
    assert_eq!(large(&mut o), Some(TileId::Share(bo)));
    o.press("escape");
    assert_eq!(large(&mut o), None);
    o.cx.run_until_parked();
    let on = o.shell(|s, window, cx| {
        let keys = window.focused(cx).expect("somewhere");
        s.stage_look.tile_with(&keys)
    });
    assert_eq!(on, Some(TileId::Share(bo)), "on its tile again");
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
        o.shell(|s, _, cx| s.enlarge_share(Some(user), cx));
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
    o.cx.simulate_resize(size(px(crate::NARROWEST_WINDOW), px(400.0)));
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
