//! Two shares of one person at once (issue #737), in the shell: another is offered beside the
//! first, each has its own tile and its own Stop, and someone else's are watched one by one.

use std::collections::HashSet;

use gpui::TestAppContext;
use yapp_client_core::call::{ScreenShare, ShareId, ShareStop, ShareTarget, YourCamera};
use yapp_domain::UserId;
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::{ShareDto, ShareKind, ShareSlot};

use super::shell_tests::{can_share, catch_up, share_is};
use super::{ANOTHER, Another, PICKING};
use crate::a11y_tree::tree;
use crate::lifecycle::PutAway;
use crate::palette::Command;
use crate::shell_fixture::Opened;
use crate::stage::{TileAction, TileId};

const SCREEN: ScreenShare = ScreenShare::On(ShareTarget::Screen(1));
const NOTES: ScreenShare = ScreenShare::On(ShareTarget::Window(7));
const STOPPED: ScreenShare = ScreenShare::Stopped(ShareStop::You);

/// Both of yours, as they stand.
fn yours(o: &mut Opened<'_>) -> [ScreenShare; 2] {
    o.run_jobs();
    o.shell(|s, _, _| ShareSlot::BOTH.map(|slot| s.client.your_share(slot)))
}

/// You share your screen, and a window beside it.
macro_rules! two_on {
    ($cx:ident, $o:ident, $call:ident) => {
        let (mut $o, mut $call) = can_share($cx, YourCamera::Off);
        $o.shell(|s, _, _| s.client.pretend_server_lets_two_share(true));
        share_is(&mut $o, SCREEN);
        $o.shell(|s, _, cx| {
            let target = ShareTarget::Window(7);
            s.start_share(ShareSlot::Second, target, None, true, cx)
        });
        catch_up(&mut $o, &mut $call);
        assert_eq!(yours(&mut $o), [SCREEN, NOTES]);
    };
}

fn does(o: &mut Opened<'_>, slot: ShareSlot, action: TileAction) {
    o.shell(|s, window, cx| {
        let id = ShareId::new(s.client.user_id(), slot);
        s.tile_does(TileId::Share(id), action, window, cx)
    });
    o.cx.run_until_parked();
}

#[gpui::test]
fn another_is_offered_beside_the_first_where_the_server_knows_two(cx: &mut TestAppContext) {
    let (mut o, _call) = can_share(cx, YourCamera::Off);
    let offered = |o: &mut Opened<'_>| {
        o.shell(|s, _, cx| {
            let me = s.client.user_id();
            let tile = s.brings(TileId::Share(me.into()));
            let in_menu = tile.is_some_and(|tile| tile.another == Some(Another::Offered));
            let here = s.here(&[], cx).may_share_another;
            assert_eq!(in_menu, here, "the tile and the search say the same");
            here
        })
    };
    assert!(!offered(&mut o), "nothing to be beside");
    share_is(&mut o, SCREEN);
    assert!(!offered(&mut o), "an older server");
    o.shell(|s, _, _| s.client.pretend_server_lets_two_share(true));
    assert!(offered(&mut o));

    // The app's own picker says that this one is silent.
    o.shell(|s, window, cx| s.run_command(Command::ShareAnotherScreen, window, cx));
    o.cx.run_until_parked();
    let picker = tree(o.cx);
    assert!(picker.has("Dialog", "Share another screen or window"));
    assert_eq!(ANOTHER, "Share another screen or window…");
}

/// The rows of the picker's tab that is open, and whether each can be picked.
fn rows(o: &mut Opened<'_>) -> Vec<(String, bool)> {
    o.run_jobs();
    o.cx.run_until_parked();
    let drawn = tree(o.cx);
    let rows = drawn.with_role("RadioButton").into_iter();
    let mut rows: Vec<_> = rows
        .map(|row| (row.label.clone().unwrap(), row.accepts("Click")))
        .collect();
    rows.sort();
    rows
}

#[gpui::test]
fn what_you_share_cant_be_picked_again_for_another(cx: &mut TestAppContext) {
    let (mut o, mut call) = can_share(cx, YourCamera::Off);
    o.shell(|s, _, _| s.client.pretend_server_lets_two_share(true));
    share_is(&mut o, SCREEN);
    o.shell(|s, window, cx| s.share_another(window, cx));
    let there = [("Screen 1, shared now", false), ("Screen 2", true)];
    let there = there.map(|(name, can)| (name.to_owned(), can));
    assert_eq!(rows(&mut o), there);

    // A double click on it does nothing, nor do the arrows go there.
    let row = o.cx.debug_bounds("share-source-0").expect("its row");
    for click_count in [1, 2] {
        o.cx.simulate_event(gpui::MouseDownEvent {
            position: row.center(),
            click_count,
            ..Default::default()
        });
        o.cx.simulate_event(gpui::MouseUpEvent {
            position: row.center(),
            click_count,
            ..Default::default()
        });
    }
    catch_up(&mut o, &mut call);
    assert!(tree(o.cx).has("Dialog", "Share another screen or window"));
    o.cx.simulate_keystrokes("up up enter");
    catch_up(&mut o, &mut call);
    let second = ScreenShare::On(ShareTarget::Screen(2));
    assert_eq!(yours(&mut o), [SCREEN, second], "the one that's free");
}

#[gpui::test]
fn a_share_cant_switch_to_what_the_other_shows(cx: &mut TestAppContext) {
    two_on!(cx, o, call);
    o.shell(|s, window, cx| s.switch_share(ShareSlot::Second, window, cx));
    // On the tab with its own window, which is the only one.
    assert_eq!(rows(&mut o), [("Notes, shared now".to_owned(), false)]);
    o.cx.simulate_keystrokes("down enter");
    let tab = o.cx.debug_bounds("share-tab-0").expect("the tab");
    o.cx.simulate_click(tab.center(), Default::default());
    let there = [("Screen 1, shared now", false), ("Screen 2", true)];
    let there = there.map(|(name, can)| (name.to_owned(), can));
    assert_eq!(rows(&mut o), there);
    o.cx.simulate_keystrokes("home enter");
    catch_up(&mut o, &mut call);
    let second = ScreenShare::On(ShareTarget::Screen(2));
    assert_eq!(yours(&mut o), [SCREEN, second]);
}

/// Nobody has to know of the right-click.
#[gpui::test]
fn the_first_has_a_button_for_another_small_and_large(cx: &mut TestAppContext) {
    let (mut o, _call) = can_share(cx, YourCamera::Off);
    share_is(&mut o, SCREEN);
    o.cx.run_until_parked();
    assert!(!tree(o.cx).has("Button", ANOTHER), "an older server");
    o.shell(|s, _, cx| {
        s.client.pretend_server_lets_two_share(true);
        cx.notify();
    });
    o.cx.run_until_parked();
    assert!(tree(o.cx).has("Button", ANOTHER));
    does(&mut o, ShareSlot::First, TileAction::Large);
    let large = tree(o.cx);
    assert!(large.has("Button", ANOTHER) && large.has("Button", "Stop sharing"));
}

#[gpui::test]
fn one_being_picked_has_a_place_of_its_own_that_says_so_until_you_cancel(cx: &mut TestAppContext) {
    let (mut o, mut call) = can_share(cx, YourCamera::Off);
    o.shell(|s, _, _| s.client.pretend_server_lets_two_share(true));
    let picks = ScreenShare::Starting(ShareTarget::SystemPicker);
    share_is(&mut o, picks.clone());
    o.cx.run_until_parked();
    assert!(o.cx.debug_bounds("share-tile").is_none(), "not alone");

    share_is(&mut o, SCREEN);
    o.shell(|s, _, _| {
        let none = Default::default();
        s.client.pretend_share_in(ShareSlot::Second, picks, none)
    });
    o.run_jobs();
    o.cx.run_until_parked();
    assert!(o.cx.debug_bounds("share-tile").is_some());
    assert!(o.cx.debug_bounds("second-share-tile").is_some());
    let drawn = tree(o.cx);
    let place = format!("Your second share. {PICKING}");
    assert!(drawn.has("Group", &place));
    assert!(!drawn.has("Button", ANOTHER), "one at a time");
    o.shell(|s, _, _| {
        let me = s.client.user_id();
        let first = s.brings(TileId::Share(me.into())).expect("a tile");
        assert_eq!(first.another, Some(Another::Picking));
        let rows: Vec<_> = first.rows().into_iter().flatten().collect();
        assert!(rows.contains(&TileAction::ShareAnother), "its row stays");
    });

    does(&mut o, ShareSlot::Second, TileAction::CallOff);
    catch_up(&mut o, &mut call);
    assert_eq!(yours(&mut o), [SCREEN, STOPPED]);
    assert!(o.cx.debug_bounds("second-share-tile").is_none());
    assert!(tree(o.cx).has("Button", ANOTHER));
}

/// The smallest box has no room for a button: a press on it opens its menu, which has Cancel.
#[gpui::test]
fn one_being_picked_can_be_cancelled_on_the_smallest_box_too(cx: &mut TestAppContext) {
    let (mut o, mut call) = can_share(cx, YourCamera::Off);
    o.shell(|s, _, _| s.client.pretend_server_lets_two_share(true));
    share_is(&mut o, SCREEN);
    o.shell(|s, _, _| {
        let picks = ScreenShare::Starting(ShareTarget::SystemPicker);
        (s.client).pretend_share_in(ShareSlot::Second, picks, Default::default())
    });
    o.run_jobs();
    o.cx.run_until_parked();
    assert!(o.cx.debug_bounds("cancel-picking").is_some());

    // A crowd in the smallest window.
    o.shell(|s, _, cx| {
        let lounge = s.channel.expect("the lounge");
        let mut seats = s.client.voice_in(lounge);
        let you = seats[0];
        seats.extend((0..40).map(|_| VoiceStateDto {
            user_id: UserId::new(),
            ..you
        }));
        s.client.pretend_in_voice(lounge, seats);
        cx.notify();
    });
    o.cx.simulate_resize(gpui::size(gpui::px(560.0), gpui::px(400.0)));
    o.cx.run_until_parked();
    assert!(o.cx.debug_bounds("cancel-picking").is_none(), "no room");
    let tile = o.cx.debug_bounds("second-share-tile").expect("the box");
    o.cx.simulate_click(tile.center(), Default::default());
    o.cx.run_until_parked();
    assert!(tree(o.cx).has("MenuItem", "Cancel"));
    o.cx.simulate_keystrokes("down enter");
    catch_up(&mut o, &mut call);
    assert_eq!(yours(&mut o), [SCREEN, STOPPED]);
}

#[gpui::test]
fn each_has_a_tile_and_a_stop_of_its_own(cx: &mut TestAppContext) {
    two_on!(cx, o, call);
    assert!(o.cx.debug_bounds("share-tile").is_some());
    assert!(o.cx.debug_bounds("second-share-tile").is_some());
    let drawn = tree(o.cx);
    assert!(drawn.has("Button", "Your screen, enlarge"));
    assert!(drawn.has("Button", "Your second window, enlarge"));
    let others = o.shell(|s, _, cx| s.here(&[], cx).may_share_another);
    assert!(!others, "two, and no more");

    does(&mut o, ShareSlot::First, TileAction::StopSharing);
    catch_up(&mut o, &mut call);
    assert_eq!(yours(&mut o), [STOPPED, NOTES], "the other goes on");
    assert!(o.cx.debug_bounds("share-tile").is_none());
    assert!(o.cx.debug_bounds("second-share-tile").is_some());

    // Share fills the free place again, and the second is stopped by itself.
    share_is(&mut o, SCREEN);
    does(&mut o, ShareSlot::Second, TileAction::StopSharing);
    catch_up(&mut o, &mut call);
    assert_eq!(yours(&mut o), [SCREEN, STOPPED]);
}

#[gpui::test]
fn the_button_stays_stop_while_only_the_second_goes_out(cx: &mut TestAppContext) {
    two_on!(cx, o, call);
    does(&mut o, ShareSlot::First, TileAction::StopSharing);
    catch_up(&mut o, &mut call);
    assert_eq!(yours(&mut o), [STOPPED, NOTES]);
    let hint = tree(o.cx).labelled("Share your screen").description.clone();
    assert_eq!(hint.as_deref(), Some("Stop sharing your screen"));
    let here = o.shell(|s, _, cx| s.here(&[], cx));
    assert!(here.may_share_another, "the first's place is free");
    assert!(!here.may_share, "that would be beside the one that's on");
    assert!(here.sharing_second && !here.sharing, "one row stops it");

    // Another goes in the free place, which is the one that may have sound.
    o.shell(|s, window, cx| s.share_another(window, cx));
    o.cx.run_until_parked();
    assert!(!tree(o.cx).has("Dialog", "Share another screen or window"));
    assert!(tree(o.cx).has("Dialog", "Share your screen"));
    o.shell(|s, window, cx| s.close_modal(window, cx));

    o.shell(|s, window, cx| s.share_from_keys(window, cx));
    catch_up(&mut o, &mut call);
    assert_eq!(yours(&mut o), [STOPPED, STOPPED]);
}

#[gpui::test]
fn one_press_on_the_sign_stops_both(cx: &mut TestAppContext) {
    two_on!(cx, o, call);
    o.shell(|s, _, cx| {
        let sign = s.your_sign().expect("you share");
        assert_eq!((sign.stop, sign.ends.len()), (Some("Stop both"), 2));
        s.stop_all_yours(cx)
    });
    catch_up(&mut o, &mut call);
    assert_eq!(yours(&mut o), [STOPPED, STOPPED]);
}

#[gpui::test]
fn hiding_one_from_yourself_leaves_the_other_drawn(cx: &mut TestAppContext) {
    two_on!(cx, o, _call);
    does(&mut o, ShareSlot::Second, TileAction::Hide);
    let drawn = tree(o.cx);
    assert!(drawn.has("Button", "Your screen, enlarge"));
    assert!(!drawn.has("Button", "Your second window, enlarge"));
    assert_eq!(yours(&mut o), [SCREEN, NOTES], "both still go out");
}

#[gpui::test]
fn a_lock_ends_both_and_says_so_once(cx: &mut TestAppContext) {
    two_on!(cx, o, call);
    o.cx.update(|_, cx| cx.set_global(PutAway::ScreenLocked));
    o.cx.run_until_parked();
    catch_up(&mut o, &mut call);
    assert_eq!(yours(&mut o), [STOPPED, STOPPED]);
    let told = o.shell(|s, _, _| s.ended_unseen.note());
    assert_eq!(
        told.as_deref(),
        Some("Your screen share and second screen share stopped when the screen locked.")
    );
}

#[gpui::test]
fn what_ends_both_is_said_in_one_bar(cx: &mut TestAppContext) {
    two_on!(cx, o, _call);
    o.shell(|s, _, cx| {
        let lost = ScreenShare::Stopped(ShareStop::CallLost);
        for slot in ShareSlot::BOTH {
            (s.client).pretend_share_in(slot, lost.clone(), Default::default());
        }
        s.your_share_changed();
        assert_eq!(s.render_share_notes(cx).len(), 1);
        s.your_second_share.note = Some("Your share stopped: the window closed.".into());
        assert_eq!(s.render_share_notes(cx).len(), 2);
    });
}

/// Ada shares her screen and a window. Opening one asks for that one alone.
#[gpui::test]
fn watching_one_doesnt_watch_the_other(cx: &mut TestAppContext) {
    let (mut o, _call) = can_share(cx, YourCamera::Off);
    let ada = UserId::new();
    let since = time::OffsetDateTime::UNIX_EPOCH;
    let shares = |kind| {
        Some(ShareDto {
            kind: Some(kind),
            since,
            sound: false,
        })
    };
    o.shell(|s, _, cx| {
        let lounge = s.channel.expect("the lounge");
        let mut seats = s.client.voice_in(lounge);
        let you = seats[0];
        seats.push(VoiceStateDto {
            user_id: ada,
            sharing: shares(ShareKind::Screen),
            second_share: shares(ShareKind::Window),
            asking: None,
            ..you
        });
        s.client.pretend_in_voice(lounge, seats);
        cx.notify();
    });
    o.cx.run_until_parked();
    let [first, second] = ShareId::both(ada);
    let watched = |o: &mut Opened<'_>| o.shell(|s, _, _| s.client.watched_shares());
    let act = |o: &mut Opened<'_>, share, action| {
        o.shell(|s, window, cx| s.tile_does(TileId::Share(share), action, window, cx));
        o.cx.run_until_parked();
    };
    act(&mut o, second, TileAction::Watch);
    assert_eq!(watched(&mut o), HashSet::from([second]));
    o.shell(|s, _, _| {
        let tile = |share| s.brings(TileId::Share(share)).expect("a tile");
        assert_eq!(tile(second).volume, None, "it has no sound");
    });
    act(&mut o, first, TileAction::Watch);
    assert_eq!(watched(&mut o), HashSet::from([first, second]));
    act(&mut o, first, TileAction::StopWatching);
    assert_eq!(
        watched(&mut o),
        HashSet::from([second]),
        "the other plays on"
    );
}
