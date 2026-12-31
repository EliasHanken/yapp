//! Your own share's tile in the shell once you've hidden it from yourself: it stays in its
//! place, grey, and its two buttons work by keyboard and from a right-click.

use gpui::{Modifiers, MouseButton, TestAppContext, WindowVisibility};
use yapp_client_core::call::{
    PretendCall, ScreenShare, ShareStarted, ShareStop, ShareTarget, SoundOf, YourCamera,
};
use yapp_protocol::share::ShareSlot;

use crate::a11y_tree::tree;
use crate::share::SWITCH;
use crate::share::shell_tests::{can_share, catch_up, share_is};
use crate::shell_fixture::Opened;
use crate::stage::TileId;

const SCREEN: ShareTarget = ShareTarget::Screen(1);

/// You alone in a call, sharing your screen, which you've hidden from yourself.
fn hidden(cx: &mut TestAppContext) -> (Opened<'_>, PretendCall) {
    let (mut o, call) = can_share(cx, YourCamera::Off);
    share_is(&mut o, ScreenShare::On(SCREEN));
    let shown = o.cx.debug_bounds("share-tile").expect("your share's tile");
    o.shell(|s, _, cx| s.hide_your_share(ShareSlot::First, true, cx));
    let grey = o.cx.debug_bounds("share-tile").expect("it stays");
    assert_eq!(grey, shown, "in its place");
    (o, call)
}

fn buttons(o: &mut Opened<'_>) -> Vec<String> {
    tree(o.cx).buttons_in("Your screen. Hidden for you. Others still see it.")
}

fn menu_items(o: &mut Opened<'_>) -> Vec<String> {
    let tree = tree(o.cx);
    let items = tree.with_role("MenuItem").into_iter();
    items.filter_map(|item| item.label.clone()).collect()
}

/// The keys go to your share's tile.
fn to_your_tile(o: &mut Opened<'_>) {
    let me = o.shell(|s, _, _| s.client.user_id());
    o.keys_to_tile(TileId::Share(me.into()));
}

fn right_click_the_tile(o: &mut Opened<'_>) {
    let at = o.cx.debug_bounds("share-tile").expect("drawn").center();
    o.cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    o.cx.run_until_parked();
}

#[gpui::test]
fn your_hidden_share_stays_as_a_grey_tile_with_show_and_stop_sharing(cx: &mut TestAppContext) {
    let (mut o, mut call) = hidden(cx);
    assert_eq!(buttons(&mut o), ["Show", "Stop sharing"]);
    assert!(
        !tree(o.cx).has("Button", "Show your share on the stage"),
        "no icon in the bar to look for"
    );
    // It isn't drawn for you, and still goes out.
    assert_eq!(o.shell(|s, _, _| s.client.your_share_preview()), None);
    assert_eq!(catch_up(&mut o, &mut call), ScreenShare::On(SCREEN));
}

#[gpui::test]
fn show_by_keyboard_draws_it_for_you_again_and_starts_nothing(cx: &mut TestAppContext) {
    let (mut o, mut call) = hidden(cx);
    to_your_tile(&mut o);
    o.tab_to("Show");
    o.press("enter");
    o.cx.run_until_parked();
    assert!(!o.shell(|s, _, _| s.your_share_hidden[0]));
    assert!(tree(o.cx).has("Button", "Your screen, enlarge"));
    assert!(o.shell(|s, _, _| s.client.your_share_preview()).is_some());
    assert_eq!(
        catch_up(&mut o, &mut call),
        ScreenShare::On(SCREEN),
        "as it was"
    );
    assert_eq!(call.shares_started(), 0, "nothing was captured anew");
}

#[gpui::test]
fn stop_sharing_by_keyboard_stops_it(cx: &mut TestAppContext) {
    let (mut o, mut call) = hidden(cx);
    // The tile's own, after its Show (the bar above has one too).
    to_your_tile(&mut o);
    o.tab_to("Show");
    o.cx.simulate_keystrokes("tab");
    let tree = tree(o.cx);
    let on = tree
        .nodes
        .iter()
        .find(|n| Some(&n.key) == tree.focus.as_ref());
    assert_eq!(
        on.and_then(|n| n.label.as_deref()),
        Some("Stop sharing"),
        "the keys are on it, and it shows"
    );
    o.press("enter");
    assert_eq!(
        catch_up(&mut o, &mut call),
        ScreenShare::Stopped(ShareStop::You)
    );
    assert!(o.cx.debug_bounds("share-tile").is_none(), "its tile goes");
}

#[gpui::test]
fn a_right_click_offers_the_same_two_in_words(cx: &mut TestAppContext) {
    let (mut o, mut call) = hidden(cx);
    right_click_the_tile(&mut o);
    assert_eq!(
        menu_items(&mut o),
        ["Show", "Bigger", "Move the tile", SWITCH, "Stop sharing"]
    );
    o.cx.simulate_keystrokes("escape");
    o.cx.run_until_parked();
    assert!(menu_items(&mut o).is_empty());
    assert!(o.shell(|s, _, _| s.your_share_hidden[0]), "nothing chosen");

    right_click_the_tile(&mut o);
    o.cx.simulate_keystrokes("end enter");
    o.cx.run_until_parked();
    assert_eq!(
        catch_up(&mut o, &mut call),
        ScreenShare::Stopped(ShareStop::You)
    );

    // And Show, from the keys alone: the Menu key on its button.
    share_is(&mut o, ScreenShare::On(SCREEN));
    to_your_tile(&mut o);
    o.tab_to("Show");
    o.cx.dispatch_action(crate::ui::menu::ShowMenu);
    o.cx.run_until_parked();
    assert_eq!(
        menu_items(&mut o),
        ["Show", "Bigger", "Move the tile", SWITCH, "Stop sharing"]
    );
    o.cx.simulate_keystrokes("home enter");
    o.cx.run_until_parked();
    assert!(!o.shell(|s, _, _| s.your_share_hidden[0]));
}

#[gpui::test]
fn a_tile_too_small_for_a_button_is_the_button(cx: &mut TestAppContext) {
    let (mut o, _call) = hidden(cx);
    // A crowd in the smallest window: no room on a tile for more than its sign.
    o.shell(|s, _, cx| {
        let lounge = s.channel.expect("the lounge");
        let mut seats = s.client.voice_in(lounge);
        let you = seats[0];
        seats.extend((0..40).map(|_| yapp_protocol::http::VoiceStateDto {
            user_id: yapp_domain::UserId::new(),
            ..you
        }));
        s.client.pretend_in_voice(lounge, seats);
        cx.notify();
    });
    o.cx.simulate_resize(gpui::size(gpui::px(560.0), gpui::px(400.0)));
    o.cx.run_until_parked();
    to_your_tile(&mut o);
    o.press("enter");
    o.cx.run_until_parked();
    assert!(!o.shell(|s, _, _| s.your_share_hidden[0]));
}

/// Nobody sees it while the window is covered or hidden, so it isn't drawn: what goes out
/// goes on.
#[gpui::test]
fn your_share_isnt_drawn_for_you_while_the_window_cant_be_seen(cx: &mut TestAppContext) {
    let (mut o, mut call) = can_share(cx, YourCamera::Off);
    share_is(&mut o, ScreenShare::On(SCREEN));
    let preview = |o: &mut Opened<'_>| o.shell(|s, _, _| s.client.your_share_preview());
    let on_its_tile = preview(&mut o);
    assert!(on_its_tile.is_some());

    o.cx.simulate_visibility_change(WindowVisibility::Hidden);
    o.cx.run_until_parked();
    assert_eq!(preview(&mut o), None, "on its tile");
    assert_eq!(catch_up(&mut o, &mut call), ScreenShare::On(SCREEN));
    o.cx.simulate_visibility_change(WindowVisibility::Visible);
    o.cx.run_until_parked();
    assert_eq!(preview(&mut o), on_its_tile, "as it was");

    let me = o.shell(|s, _, _| s.client.user_id());
    o.shell(|s, _, cx| s.enlarge_share(Some(me.into()), cx));
    o.cx.run_until_parked();
    let enlarged = preview(&mut o);
    assert!(enlarged.is_some() && enlarged != on_its_tile);
    o.cx.simulate_visibility_change(WindowVisibility::Hidden);
    o.cx.run_until_parked();
    assert_eq!(preview(&mut o), None, "enlarged");
    o.cx.simulate_visibility_change(WindowVisibility::Visible);
    o.cx.run_until_parked();
    assert_eq!(preview(&mut o), enlarged);
}

/// Your own share answers a right-click with what its buttons do, small and large.
#[gpui::test]
fn your_share_answers_a_right_click_with_quick_actions(cx: &mut TestAppContext) {
    let (mut o, mut call) = can_share(cx, YourCamera::Off);
    share_is(&mut o, ScreenShare::On(SCREEN));
    right_click_the_tile(&mut o);
    let small = [
        "Enlarge",
        "Bigger",
        "Move the tile",
        "Hide for me",
        SWITCH,
        "Stop sharing",
        "Pop out",
    ];
    assert_eq!(menu_items(&mut o), small);
    o.cx.simulate_keystrokes("escape");
    to_your_tile(&mut o);
    o.cx.dispatch_action(crate::ui::menu::ShowMenu);
    o.cx.run_until_parked();
    assert_eq!(menu_items(&mut o), small, "and by the keys");
    o.cx.simulate_keystrokes("home enter");
    o.cx.run_until_parked();
    assert!(o.shell(|s, _, _| s.enlarged_share_here().is_some()));

    let at = o.cx.debug_bounds("large-picture").expect("it's large");
    (o.cx).simulate_mouse_down(at.center(), MouseButton::Right, Modifiers::none());
    let large = |only| {
        [
            "Back to the call",
            only,
            "Hide for me",
            SWITCH,
            "Stop sharing",
            "Pop out",
        ]
    };
    assert_eq!(menu_items(&mut o), large("Only the picture"));
    o.cx.simulate_keystrokes("home down enter");
    o.cx.run_until_parked();
    assert!(o.shell(|s, _, _| s.picture_alone()));
    // Alone in the window there is nothing the keys are on, and still a menu.
    o.cx.dispatch_action(crate::ui::menu::ShowMenu);
    o.cx.run_until_parked();
    assert_eq!(menu_items(&mut o), large("Show everything"));
    o.cx.simulate_keystrokes("end enter");
    assert_eq!(
        catch_up(&mut o, &mut call),
        ScreenShare::Stopped(ShareStop::You)
    );
    assert!(menu_items(&mut o).is_empty());
}

/// You share something else while the menu is open: its row for the sound was of the other.
#[gpui::test]
fn the_menu_closes_when_you_share_something_else(cx: &mut TestAppContext) {
    let (mut o, _call) = can_share(cx, YourCamera::Off);
    let shares = |o: &mut Opened<'_>, id, app: &str| {
        let started = ShareStarted {
            sound: Some(SoundOf::App(Some(app.to_owned()))),
            ..ShareStarted::default()
        };
        o.shell(|s, _, _| (s.client).pretend_sharing(ShareTarget::Window(id), started));
        o.run_jobs();
    };
    shares(&mut o, 1, "Films");
    right_click_the_tile(&mut o);
    assert!(menu_items(&mut o).len() > 2);
    shares(&mut o, 2, "Mail");
    assert_eq!(
        menu_items(&mut o),
        [""; 0],
        "Mail's sound isn't what you asked for"
    );
}

/// Whatever the keys were on goes away: they're never left on nothing.
#[gpui::test]
fn the_keys_stay_at_hand_when_your_share_is_hidden_or_shrinks(cx: &mut TestAppContext) {
    let (mut o, _call) = can_share(cx, YourCamera::Off);
    share_is(&mut o, ScreenShare::On(SCREEN));
    let on = |o: &mut Opened<'_>| {
        o.cx.run_until_parked();
        let tree = tree(o.cx);
        let mut nodes = tree.nodes.iter();
        let node = nodes.find(|n| Some(&n.key) == tree.focus.as_ref());
        node.and_then(|n| n.label.clone()).unwrap_or_default()
    };
    to_your_tile(&mut o);
    o.cx.simulate_keystrokes("shift-f10");
    o.cx.run_until_parked();
    o.cx.simulate_keystrokes("home down down down enter");
    let grey = "Your screen. Hidden for you. Others still see it.";
    assert_eq!(on(&mut o), grey, "still on its tile");
    to_your_tile(&mut o);
    o.tab_to("Show");
    o.press("enter");
    assert_eq!(on(&mut o), "Your screen, enlarge");

    o.press("enter");
    o.shell(|s, _, cx| s.close_large(cx));
    assert_eq!(on(&mut o), "Your screen, enlarge", "back where they were");
    o.press("enter");
    o.cx.simulate_keystrokes("shift-f10");
    o.cx.run_until_parked();
    o.cx.simulate_keystrokes("end up up enter");
    assert_eq!(on(&mut o), grey);
}

#[gpui::test]
fn more_on_your_tile_opens_its_menu_and_stop_is_one_press(cx: &mut TestAppContext) {
    let (mut o, mut call) = can_share(cx, YourCamera::Off);
    share_is(&mut o, ScreenShare::On(SCREEN));
    to_your_tile(&mut o);
    let mut after = Vec::new();
    for _ in 0..5 {
        o.cx.simulate_keystrokes("tab");
        let tree = tree(o.cx);
        let mut nodes = tree.nodes.iter();
        let on = nodes.find(|n| Some(&n.key) == tree.focus.as_ref());
        after.extend(on.and_then(|n| n.label.clone()));
    }
    assert_eq!(
        after,
        ["Enlarge", SWITCH, "Hide for me", "Stop sharing", "More"]
    );
    o.press("enter");
    o.cx.run_until_parked();
    assert_eq!(
        menu_items(&mut o),
        [
            "Enlarge",
            "Bigger",
            "Move the tile",
            "Hide for me",
            SWITCH,
            "Stop sharing",
            "Pop out",
        ]
    );
    o.cx.simulate_keystrokes("escape shift-tab");
    o.press("enter");
    let stopped = ScreenShare::Stopped(ShareStop::You);
    assert_eq!(catch_up(&mut o, &mut call), stopped);
}
