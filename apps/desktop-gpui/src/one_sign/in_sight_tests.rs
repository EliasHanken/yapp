//! When the line that you share isn't there: only while the tile of everything you share is
//! in front of you, and never without a sign of it and a Stop.

use std::time::Duration;

use gpui::{Modifiers, TestAppContext, px, size};
use yapp_client_core::call::{
    ShareId, ShareSoundState, ShareStarted, ShareTarget, SoundOf, YourCamera, YourTerminal,
};
use yapp_client_core::{ClientEvent, call::ScreenShare};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::{ShareDto, ShareKind, ShareSlot};

use super::in_sight::{InSight, LEAST, say_it_all};
use super::shell_tests::{HIDDEN, VISIBLE, back};
use crate::a11y_tree::tree;
use crate::call_controls::shell_tests::in_call;
use crate::shell_fixture::Opened;
use crate::stage::shell_tests::bounds;
use crate::stage::{Detail, Grid, TileId, named};

const SCREEN: ShareTarget = ShareTarget::Screen(1);

/// You share a screen in "lounge", which is open: `seen` says others see YAPP on it.
fn sharing(cx: &mut TestAppContext, seen: bool) -> Opened<'_> {
    let mut o = in_call(cx, YourCamera::Off);
    let started = ShareStarted {
        shows_this_app: seen,
        leaves_app_out: !seen,
        sound: Some(SoundOf::Computer),
        ..ShareStarted::default()
    };
    o.shell(|s, _, _| s.client.pretend_sharing(SCREEN, started));
    news(&mut o);
    crate::motion::frames::a_second(o.cx);
    o
}

fn news(o: &mut Opened<'_>) {
    o.shell(|s, _, cx| s.on_event(Some(ClientEvent::ShareChanged), cx));
    o.cx.run_until_parked();
}

fn second_is(o: &mut Opened<'_>, share: ScreenShare) {
    o.shell(|s, _, _| {
        (s.client).pretend_share_in(ShareSlot::Second, share, ShareStarted::default())
    });
    news(o);
}

/// `count` others come into the call.
fn others_come(o: &mut Opened<'_>, count: usize) {
    o.shell(|s, _, cx| {
        let room = s.channel.expect("lounge");
        let mut seats = s.client.voice_in(room);
        seats.truncate(1);
        let other = seats[0];
        seats.extend((0..count).map(|_| VoiceStateDto {
            user_id: yapp_domain::UserId::new(),
            ..other
        }));
        s.client.pretend_in_call(room, seats, YourCamera::Off);
        cx.notify();
    });
    news(o);
}

/// Another comes into the call and shares a screen, which you watch.
fn another_shares(o: &mut Opened<'_>) -> ShareId {
    others_come(o, 1);
    let share = o.shell(|s, _, cx| {
        let room = s.channel.expect("lounge");
        let mut seats = s.client.voice_in(room);
        let me = s.client.user_id();
        let other = seats.iter_mut().find(|seat| seat.user_id != me);
        let other = other.expect("another");
        other.sharing = Some(ShareDto {
            kind: Some(ShareKind::Screen),
            since: time::OffsetDateTime::UNIX_EPOCH,
            sound: false,
        });
        let share = other.user_id.into();
        s.client.pretend_voice(seats);
        s.client.watch_share(share);
        cx.notify();
        share
    });
    news(o);
    share
}

fn large(o: &mut Opened<'_>, share: Option<ShareId>) {
    o.shell(|s, _, cx| s.enlarge_share(share, cx));
}

fn folds(o: &mut Opened<'_>, away: bool) {
    o.shell(|s, _, cx| {
        s.stage_folded = s.channel.filter(|_| away);
        cx.notify();
    });
}

fn is(o: &mut Opened<'_>, width: f32, height: f32) {
    o.cx.simulate_resize(size(px(width), px(height)));
    o.cx.run_until_parked();
}

fn line(o: &mut Opened<'_>) -> bool {
    o.cx.run_until_parked();
    o.cx.debug_bounds("sharing-bar").is_some()
}

/// The buttons that stop a share or all.
fn stops(o: &mut Opened<'_>) -> usize {
    let tree = tree(o.cx);
    let buttons = tree.with_role("Button").into_iter();
    let stops = buttons.filter(|n| n.label.as_deref().is_some_and(|l| l.starts_with("Stop")));
    stops.count()
}

#[gpui::test]
fn beside_your_own_tile_there_is_no_line_and_anywhere_else_there_is(cx: &mut TestAppContext) {
    let mut o = sharing(cx, false);
    assert!(!line(&mut o), "the tile says it");
    assert_eq!(stops(&mut o), 1, "and stops it");
    o.shell(|s, window, cx| s.open_requests(window, cx));
    assert!(line(&mut o), "another page");
    back(&mut o);
    // At once, without the line for one draw.
    assert!(!line(&mut o), "back");

    folds(&mut o, true);
    assert!(line(&mut o), "the call's tiles are folded away");
    folds(&mut o, false);
    assert!(!line(&mut o));
}

#[gpui::test]
fn a_press_on_what_the_line_names_goes_to_the_call(cx: &mut TestAppContext) {
    let mut o = sharing(cx, false);
    o.shell(|s, window, cx| s.open_requests(window, cx));
    assert!(line(&mut o));
    assert!(tree(o.cx).has("Button", "Back to the call in lounge"));
    let name = o.cx.debug_bounds("sharing-what").expect("its name");
    o.cx.simulate_click(name.center(), Modifiers::none());
    o.cx.run_until_parked();
    assert!(o.shell(|s, _, _| s.call_in_view()));
    assert!(!line(&mut o));
}

/// Someone else's share, large, with the call open or folded to that alone: yours is small
/// along it, or not there at all.
#[gpui::test]
fn beside_what_another_shows_large_the_line_is_there(cx: &mut TestAppContext) {
    let mut o = sharing(cx, false);
    let ada = another_shares(&mut o);
    assert!(!line(&mut o), "both have a tile");
    large(&mut o, Some(ada));
    assert_eq!(o.shell(|s, _, _| s.large_tile()), Some(TileId::Share(ada)));
    assert!(line(&mut o), "yours is small along it");
    folds(&mut o, true);
    assert!(line(&mut o), "only theirs is left");
    folds(&mut o, false);
    large(&mut o, None);
    assert!(!line(&mut o));

    let yours = o.shell(|s, _, _| s.client.user_id().into());
    large(&mut o, Some(yours));
    folds(&mut o, true);
    assert!(!line(&mut o), "only yours is left");
    second_is(&mut o, ScreenShare::On(ShareTarget::Window(7)));
    assert!(line(&mut o), "your other isn't there");
}

/// The same for a terminal of yours.
#[gpui::test]
fn a_terminal_folded_away_beside_a_large_share_has_the_line(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let ada = another_shares(&mut o);
    o.shell(|s, _, _| {
        let on = YourTerminal::On { watchers: vec![] };
        s.client.pretend_your_terminal(on);
    });
    news(&mut o);
    assert!(!line(&mut o), "it has its tile");
    large(&mut o, Some(ada));
    assert_eq!(o.shell(|s, _, _| s.large_tile()), Some(TileId::Share(ada)));
    assert!(line(&mut o));
    folds(&mut o, true);
    assert!(line(&mut o));
    assert!(stops(&mut o) > 0);
}

/// Only what the last layout had counts, and nothing once a draw had neither line nor stage.
#[test]
fn a_tile_that_was_not_laid_out_does_not_count() {
    let me = yapp_domain::UserId::new();
    let first = TileId::Share(me.into());
    let second = TileId::Share(ShareId::new(me, ShareSlot::Second));
    let terminal = TileId::Terminal(me);
    let mut at = InSight::default();
    assert!(!at.says(first), "nothing was laid out yet");

    at.begin(false);
    assert!(at.lay_out(vec![(first, true), (terminal, false)]));
    assert!(!at.end());
    assert!(at.says(first));
    assert!(!at.says(terminal), "too small");
    assert!(!at.says(second), "it wasn't there");

    at.begin(true);
    assert!(at.lay_out(vec![(second, true)]), "news: another draw");
    assert!(!at.end());
    assert!(at.says(second) && !at.says(first));

    at.begin(true);
    assert!(at.end(), "no stage after a good one: another draw");
    assert!(!at.says(second));
    at.begin(false);
    at.lay_out(Vec::new());
    assert!(
        !at.says(first) && !at.says(second),
        "nor after one without them"
    );
}

/// Too small to say it all, or in a crowd that scrolls, a tile isn't enough.
#[gpui::test]
fn beside_a_small_tile_the_line_stays(cx: &mut TestAppContext) {
    let mut o = sharing(cx, false);
    is(&mut o, 560.0, 340.0);
    assert!(line(&mut o), "a small window");
    is(&mut o, 1200.0, 900.0);
    assert!(!line(&mut o));
    others_come(&mut o, 40);
    assert!(line(&mut o), "a crowd");
    others_come(&mut o, 1);
    assert!(!line(&mut o));
}

#[gpui::test]
fn the_line_is_there_unless_all_you_share_has_its_tile(cx: &mut TestAppContext) {
    let mut o = sharing(cx, false);
    second_is(&mut o, ScreenShare::On(ShareTarget::Window(7)));
    assert!(!line(&mut o), "both have theirs");
    assert_eq!(stops(&mut o), 2);
    o.shell(|s, _, cx| {
        let me = s.client.user_id();
        s.enlarge_share(Some(ShareId::new(me, ShareSlot::Second)), cx);
    });
    assert!(line(&mut o), "the other is small, along the large one");
    second_is(&mut o, ScreenShare::Off);
    o.shell(|s, _, cx| s.enlarge_share(Some(s.client.user_id().into()), cx));
    assert!(!line(&mut o), "the only one is large");
    assert_eq!(stops(&mut o), 1);

    o.shell(|s, _, cx| s.enlarge_share(None, cx));
    o.shell(|s, _, _| {
        let on = YourTerminal::On { watchers: vec![] };
        s.client.pretend_your_terminal(on);
    });
    news(&mut o);
    assert!(!line(&mut o), "a terminal has its tile too");
}

#[gpui::test]
fn you_never_share_without_a_sign_and_a_stop(cx: &mut TestAppContext) {
    let mut o = sharing(cx, false);
    always_a_sign_and_a_stop(&mut o);
}

#[gpui::test]
fn nor_with_your_share_hidden_from_yourself(cx: &mut TestAppContext) {
    let mut o = sharing(cx, true);
    o.shell(|s, _, cx| s.hide_your_share(ShareSlot::First, true, cx));
    always_a_sign_and_a_stop(&mut o);
}

#[gpui::test]
fn nor_with_your_terminal_hidden_from_yourself(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    o.shell(|s, _, cx| {
        let on = YourTerminal::On { watchers: vec![] };
        s.client.pretend_your_terminal(on);
        s.hide_your_terminal(true, cx);
    });
    news(&mut o);
    always_a_sign_and_a_stop(&mut o);
}

/// Your tile counts once it stands: while the stage opens, the line stays.
#[gpui::test]
fn nor_while_the_stage_opens_or_folds(cx: &mut TestAppContext) {
    let mut o = sharing(cx, false);
    assert!(!line(&mut o));
    for away in [true, false] {
        folds(&mut o, away);
        assert!(line(&mut o), "from the first frame, folds: {away}");
        for frame in 0..60 {
            crate::motion::frames::frame(o.cx);
            let on = o.cx.debug_bounds("share-tile");
            let stands = on.is_some_and(|on| on.size.height >= px(LEAST.height));
            assert!(line(&mut o) || (stands && !away), "{frame}, folds: {away}");
            assert!(stops(&mut o) > 0, "{frame}, folds: {away}");
        }
    }
    assert!(!line(&mut o), "it stands");
}

/// On the smallest tile the line is away for, all its buttons are on it, beside each other.
#[gpui::test]
fn where_the_line_is_away_the_tiles_buttons_have_room(cx: &mut TestAppContext) {
    let mut o = sharing(cx, false);
    others_come(&mut o, 3);
    let mut least = f32::MAX;
    for wide in (600..1400).step_by(20) {
        is(&mut o, wide as f32, 800.0);
        if line(&mut o) {
            continue;
        }
        let me = o.shell(|s, _, _| s.client.user_id());
        let id = TileId::Share(me.into());
        let on = o.cx.debug_bounds("share-tile").expect("your tile");
        least = least.min(on.size.width.into());
        let tile = o.shell(|s, _, _| s.brings(id)).expect("its tile");
        let buttons = tile.buttons(Detail::All);
        let mut names: Vec<_> = buttons.into_iter().map(|action| named(action).1).collect();
        // The sound's has a name of its own.
        names.retain(|name| !name.to_lowercase().contains("sound"));
        assert!(names.contains(&"Stop sharing"));
        names.push("more");
        for name in names {
            let at = bounds(&mut o, &id.part(name));
            let within = at.left() >= on.left() && at.right() <= on.right();
            assert!(within, "{name}, {wide} wide: {at:?} on {on:?}");
        }
    }
    assert!(least < 240.0, "{least}");
}

/// What covers the window covers the tile: the line is there, and the page stays put.
#[gpui::test]
fn over_what_is_covered_the_line_lies_and_nothing_moves(cx: &mut TestAppContext) {
    let mut o = sharing(cx, true);
    let tile = |o: &mut Opened<'_>| o.cx.debug_bounds("share-tile").expect("your tile");
    let was = tile(&mut o);
    assert!(!line(&mut o));

    o.shell(|s, window, cx| s.toggle_search(window, cx));
    assert!(line(&mut o), "a dialog");
    assert!(o.cx.debug_bounds("line-over").is_some());
    assert!(o.cx.debug_bounds("sharing-yapp").is_some(), "its warning");
    assert_eq!(tile(&mut o), was);
    o.shell(|s, window, cx| s.toggle_search(window, cx));
    assert!(!line(&mut o), "closed");
    assert_eq!(tile(&mut o), was);

    // Where the line has its place already, it stays in that.
    o.shell(|s, window, cx| s.open_requests(window, cx));
    o.shell(|s, window, cx| s.toggle_search(window, cx));
    assert!(line(&mut o));
    assert!(o.cx.debug_bounds("line-over").is_none());
}

/// Whatever the window's size and however many are there: a sign, and a Stop.
fn always_a_sign_and_a_stop(o: &mut Opened<'_>) {
    let (mut with, mut without) = (0, 0);
    for others in [0, 1, 3, 8, 30] {
        others_come(o, others);
        for high in (300..=1000).step_by(70) {
            for wide in [480.0, 700.0, 900.0, 1100.0, 1500.0] {
                is(o, wide, high as f32);
                match line(o) {
                    true => with += 1,
                    false => without += 1,
                }
                assert!(stops(o) > 0, "{others} others, {wide} × {high}");
            }
        }
    }
    assert!(with > 20 && without > 20, "{with} with, {without} without");
}

/// The room the line gives back makes the tiles larger or places them anew, and never brings
/// it back: wherever it goes it stays away, however much of that room the stage gets.
#[test]
fn the_line_never_goes_back_and_forth() {
    // It only calculates, for over a minute on a slow machine: each thread has every fourth width.
    const THREADS: usize = 4;
    let went: usize = std::thread::scope(|threads| {
        let parts: Vec<_> = (0..THREADS)
            .map(|first| {
                let wides = (240..2000).step_by(37).skip(first).step_by(THREADS);
                threads.spawn(move || wides.map(stays_away_at).sum::<usize>())
            })
            .collect();
        parts.into_iter().map(|part| part.join().unwrap()).sum()
    });
    assert!(went > 1000, "{went}");
}

/// In how many of the stages this `wide` the line goes, having checked that it stays away.
fn stays_away_at(wide: i32) -> usize {
    let mut went = 0;
    for count in 1..=12 {
        for bigger in [false, true] {
            let mut tiles = vec![false; count];
            tiles[0] = bigger;
            for high in (120..1300).step_by(13) {
                let room = |more: f32| size(px(wide as f32), px(high as f32 + more));
                let columns = Grid::fitting(room(0.0), &tiles, None).columns();
                let says = |room, away, columns| {
                    let lay = |room| {
                        let grid = Grid::fitting(room, &tiles, Some(columns));
                        vec![grid.fits().then(|| grid.size(0))]
                    };
                    say_it_all(room, away, lay)[0]
                };
                if !says(room(0.0), false, columns) {
                    continue;
                }
                went += 1;
                for more in [0.0, 13.0, 25.0, super::LINE_HIGH] {
                    // Drawn twice: the columns stay from draw to draw.
                    let mut columns = columns;
                    for _ in 0..2 {
                        let room = room(more);
                        let at = format!("{count} in {wide} × {high} + {more}, {bigger}");
                        assert!(says(room, true, columns), "{at}");
                        columns = Grid::fitting(room, &tiles, Some(columns)).columns();
                    }
                }
            }
        }
    }
    went
}

#[gpui::test]
fn what_may_not_be_as_you_think_is_on_the_tile_then(cx: &mut TestAppContext) {
    let mut o = sharing(cx, true);
    assert!(!line(&mut o));
    assert!(tree(o.cx).has("Status", VISIBLE), "small");
    let failed = "its sound couldn't be had";
    let state = ShareSoundState::Failed(failed.into());
    o.shell(|s, _, _| s.client.pretend_share_sound_is(state));
    news(&mut o);
    let said = |o: &mut Opened<'_>| {
        let tree = tree(o.cx);
        let all = tree.with_role("Status").into_iter();
        let mut labels = all.filter_map(|n| n.label.clone());
        labels.any(|label| label.contains(failed))
    };
    assert!(!line(&mut o));
    assert!(said(&mut o), "why it isn't heard");
    o.shell(|s, _, cx| s.enlarge_share(Some(s.client.user_id().into()), cx));
    assert!(!line(&mut o));
    assert!(tree(o.cx).has("Status", VISIBLE), "large");
    assert!(said(&mut o));
}

/// Put away and small, it has no room for that beside its name: the line says it.
#[gpui::test]
fn a_small_tile_put_away_leaves_the_warning_to_the_line(cx: &mut TestAppContext) {
    let mut o = sharing(cx, true);
    o.shell(|s, _, cx| s.hide_your_share(ShareSlot::First, true, cx));
    assert!(!line(&mut o));
    assert!(o.cx.debug_bounds("said-on-tile").is_some(), "on the tile");
    others_come(&mut o, 2);
    is(&mut o, 780.0, 450.0);
    assert!(line(&mut o));
    assert!(o.cx.debug_bounds("sharing-yapp").is_some(), "in the line");
    assert!(o.cx.debug_bounds("said-on-tile").is_none());
}

/// That others don't see YAPP is no news: it's in the menu of the tile, as in the line's.
#[gpui::test]
fn the_tiles_menu_says_all_the_lines_does(cx: &mut TestAppContext) {
    let mut o = sharing(cx, false);
    let notes = o.shell(|s, _, cx| {
        s.your_share.picked(SCREEN, Some("Screen 2".into()));
        let tile = s.brings(TileId::Share(s.client.user_id().into()));
        s.notes_on(&tile.expect("its tile"), cx)
    });
    assert_eq!(notes[..2], ["Sharing Screen 2.", HIDDEN], "{notes:?}");
    assert!(!tree(o.cx).has("Status", HIDDEN));
}

/// It's over at once, mostly: the line doesn't come for that.
#[gpui::test]
fn what_only_ends_brings_the_line_when_that_takes_long(cx: &mut TestAppContext) {
    let mut o = sharing(cx, false);
    o.shell(|s, _, _| s.client.pretend_share(ScreenShare::Stopping));
    news(&mut o);
    assert!(!line(&mut o));
    o.cx.executor().advance_clock(Duration::from_millis(1100));
    assert!(line(&mut o), "it says that it's stopping");
}

#[gpui::test]
fn what_is_on_its_way_has_the_line_until_its_tile_is_there(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let starting = ScreenShare::Starting(SCREEN);
    o.shell(|s, _, _| s.client.pretend_share(starting));
    news(&mut o);
    assert!(line(&mut o));
    assert!(tree(o.cx).has("Button", "Cancel"));
    o.shell(|s, _, _| (s.client).pretend_sharing(SCREEN, ShareStarted::default()));
    news(&mut o);
    assert!(!line(&mut o));
}
