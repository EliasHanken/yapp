//! How loud a share you watch is for you, by mouse and by keyboard: on its tile, and where
//! it's enlarged.

use gpui::{Modifiers, MouseButton, TestAppContext, px, size};
use yapp_client_core::call::{PersonVolume, ShareVolume, YourCamera};
use yapp_domain::{ChannelId, ChannelMedium, Role, UserId};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::{ShareDto, ShareKind};

use crate::a11y_tree::tree;
use crate::shell_fixture::{Opened, open, workspace};

const SLIDER: &str = "Their share's sound";
const BUTTON: &str = "Sound of this share";

fn seat(room: ChannelId, user: UserId, shares: bool) -> VoiceStateDto {
    VoiceStateDto {
        user_id: user,
        channel_id: room,
        self_mute: false,
        self_deaf: false,
        sharing: shares.then_some(ShareDto {
            kind: Some(ShareKind::Screen),
            since: time::OffsetDateTime::UNIX_EPOCH,
        }),
        camera: false,
        muted_by_staff: false,
        terminal: None,
        aside: None,
    }
}

/// You in a call with Ada, whose share you watch.
fn watching(cx: &mut TestAppContext) -> (Opened<'_>, UserId) {
    let mut home = workspace("Home", Role::Member, &["lounge"]);
    home.channels[0].medium = ChannelMedium::Voice;
    let lounge = home.channels[0].id;
    let mut o = open(cx, vec![home], Vec::new());
    o.cx.simulate_resize(size(px(1200.0), px(800.0)));
    let ada = o.shell(|s, _, cx| {
        let (ada, me) = (UserId::new(), s.client.user_id());
        let seats = vec![seat(lounge, ada, true), seat(lounge, me, false)];
        s.client.pretend_in_call(lounge, seats, YourCamera::Off);
        s.client.watch_share(ada);
        s.select_channel(lounge, cx);
        cx.notify();
        ada
    });
    o.cx.run_until_parked();
    (o, ada)
}

fn volume(o: &mut Opened<'_>, of: UserId) -> ShareVolume {
    o.shell(|s, _, _| s.client.share_volume(of))
}

/// What the slider of the share says, if there is one.
fn slider(o: &mut Opened<'_>) -> Option<String> {
    let tree = tree(o.cx);
    let sliders = tree.with_role("Slider").into_iter();
    let mut its = sliders.filter(|n| n.label.as_deref() == Some(SLIDER));
    its.next()?.value.clone()
}

fn button_says(o: &mut Opened<'_>) -> String {
    tree(o.cx).labelled(BUTTON).description.clone().unwrap()
}

/// The keys to the share's slider: the last row, under Mute for me and their volume.
const TO_THE_SLIDER: &str = "end";

#[gpui::test]
fn a_right_click_on_a_share_you_watch_sets_how_loud_it_is_and_leaves_their_voice(
    cx: &mut TestAppContext,
) {
    let (mut o, ada) = watching(cx);
    let tile = o.cx.debug_bounds("share-tile").expect("their share");
    (o.cx).simulate_mouse_down(tile.center(), MouseButton::Right, Modifiers::none());
    o.cx.run_until_parked();
    assert_eq!(slider(&mut o).as_deref(), Some("70 %"));
    o.cx.simulate_keystrokes(TO_THE_SLIDER);
    o.cx.simulate_keystrokes("left left");
    o.cx.run_until_parked();
    assert_eq!(slider(&mut o).as_deref(), Some("60 %"), "it stays open");
    assert_eq!(volume(&mut o, ada), ShareVolume::new(60));
    let voice = o.shell(|s, _, _| s.client.person_volume(ada));
    assert_eq!(voice, PersonVolume::default());
}

#[gpui::test]
fn the_menu_key_on_its_tile_has_it_too(cx: &mut TestAppContext) {
    let (mut o, ada) = watching(cx);
    let tiles = tree(o.cx);
    let tile = (tiles.nodes.iter())
        .filter_map(|n| n.label.clone())
        .find(|label| label.ends_with("screen, enlarge"))
        .expect("their share");
    o.tab_to(&tile);
    o.cx.simulate_keystrokes("shift-f10");
    o.cx.run_until_parked();
    assert!(slider(&mut o).is_some());
    o.cx.simulate_keystrokes(TO_THE_SLIDER);
    o.cx.simulate_keystrokes("right");
    assert_eq!(volume(&mut o, ada), ShareVolume::new(75));
}

#[gpui::test]
fn enlarged_a_button_says_how_loud_it_is_and_sets_it(cx: &mut TestAppContext) {
    let (mut o, ada) = watching(cx);
    o.shell(|s, _, cx| {
        s.enlarged_share = Some(ada);
        cx.notify();
    });
    o.cx.run_until_parked();
    o.tab_to(BUTTON);
    assert_eq!(button_says(&mut o), "Sound of this share: 70 % for you");
    o.press("enter");
    o.cx.run_until_parked();
    assert!(slider(&mut o).is_some());
    o.cx.simulate_keystrokes(TO_THE_SLIDER);
    o.cx.simulate_keystrokes("left escape");
    o.cx.run_until_parked();
    assert_eq!(volume(&mut o, ada), ShareVolume::new(65));
    assert_eq!(button_says(&mut o), "Sound of this share: 65 % for you");
}

#[gpui::test]
fn a_share_you_dont_watch_has_no_volume_to_set(cx: &mut TestAppContext) {
    let (mut o, ada) = watching(cx);
    o.shell(|s, _, cx| {
        s.client.unwatch_share(ada);
        cx.notify();
    });
    o.cx.run_until_parked();
    let face =
        o.cx.debug_bounds(Box::leak(format!("tile-{ada}").into_boxed_str()));
    let at = face.expect("their face").center();
    (o.cx).simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    o.cx.run_until_parked();
    let tree = tree(o.cx);
    assert_eq!(tree.with_role("Slider").len(), 1, "their voice's");
    assert_eq!(slider(&mut o), None);
}
