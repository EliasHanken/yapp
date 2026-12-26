//! How loud a share you watch is for you, by mouse and by keyboard: on its tile, and where
//! it's enlarged.

use gpui::{Modifiers, MouseButton, TestAppContext, px, size};
use yapp_client_core::call::{PersonVolume, ShareVolume, YourCamera};
use yapp_domain::{ChannelId, ChannelMedium, Role, UserId};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::{ShareDto, ShareKind};

use super::QUIETER;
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

/// The keys to the share's slider: the row under Enlarge.
const TO_THE_SLIDER: &str = "home down";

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

/// Whether the menu has Quieter while people talk, and if it's ticked.
fn quieter(o: &mut Opened<'_>) -> Option<String> {
    let tree = tree(o.cx);
    let mut its = tree
        .nodes
        .iter()
        .filter(|n| n.label.as_deref() == Some(QUIETER));
    its.next()?.toggled.clone()
}

#[gpui::test]
fn quieter_while_people_talk_is_ticked_in_its_menu_until_you_turn_it_off(cx: &mut TestAppContext) {
    let (mut o, ada) = watching(cx);
    let tile = o.cx.debug_bounds("share-tile").expect("their share");
    for (was, key) in [(true, "enter"), (false, "enter"), (true, "escape")] {
        (o.cx).simulate_mouse_down(tile.center(), MouseButton::Right, Modifiers::none());
        o.cx.run_until_parked();
        let ticked = if was { "True" } else { "False" };
        assert_eq!(quieter(&mut o).as_deref(), Some(ticked));
        assert_eq!(o.shell(|s, _, _| s.client.quieter_shares()), was);
        o.cx.simulate_keystrokes(TO_THE_SLIDER);
        o.cx.simulate_keystrokes("down");
        o.cx.simulate_keystrokes(key);
        o.cx.run_until_parked();
        assert_eq!(quieter(&mut o), None, "closed");
    }
    assert_eq!(
        volume(&mut o, ada),
        ShareVolume::default(),
        "as loud as before"
    );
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
    // Under Back and Only the picture.
    o.cx.simulate_keystrokes("home down down");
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
    assert_eq!(quieter(&mut o), None);
}

/// With all that may stand beside it: three digits, and the way back to the usual.
#[gpui::test]
fn its_words_arent_cut_off(cx: &mut TestAppContext) {
    let (mut o, ada) = watching(cx);
    o.shell(|s, _, cx| {
        s.client.set_share_volume(ada, ShareVolume::new(100));
        cx.notify();
    });
    let tile = o.cx.debug_bounds("share-tile").expect("their share");
    (o.cx).simulate_mouse_down(tile.center(), MouseButton::Right, Modifiers::none());
    o.cx.run_until_parked();
    assert_eq!(slider(&mut o).as_deref(), Some("100 %"));
    let words = SLIDER;
    let row = format!("slider: {words}").leak();
    let room = o.cx.debug_bounds(row).expect("its words").size.width;
    let wide = o.cx.update(|window, _| {
        let run = gpui::TextRun {
            len: words.len(),
            font: crate::ui_font::ui_font(),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let size = px(crate::theme::Theme::load(false).size.body);
        let text = window.text_system();
        text.layout_line(words, size, &[run], None).width
    });
    assert!(wide <= room, "{wide:?} of words in {room:?}");
}
