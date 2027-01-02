//! The switch in the "You're sharing" bar, pressed.

use gpui::{Modifiers, TestAppContext, px, size};
use yapp_client_core::ClientEvent;
use yapp_client_core::call::{
    PretendShareSound, ShareSoundState, ShareStarted, ShareTarget, SoundOf, YourCamera,
};
use yapp_domain::{ChannelMedium, Role};

use crate::a11y_tree::tree;
use crate::shell_fixture::{Opened, open, workspace};

const SWITCH: &str = "Sound of Films";

/// You share a window of Films in the voice room "lounge".
fn sharing(cx: &mut TestAppContext) -> (Opened<'_>, PretendShareSound) {
    let mut studio = workspace("Studio", Role::Owner, &["lounge"]);
    studio.channels[0].medium = ChannelMedium::Voice;
    let room = studio.channels[0].id;
    let mut o = open(cx, vec![studio], Vec::new());
    o.cx.simulate_resize(size(px(1440.0), px(900.0)));
    let asked = o.shell(|s, _, cx| {
        s.client.pretend_in_call(room, Vec::new(), YourCamera::Off);
        s.select_channel(room, cx);
        s.client.pretend_share_sound()
    });
    shares(&mut o, 7);
    crate::motion::frames::a_second(o.cx);
    (o, asked)
}

/// You share window `id` now.
fn shares(o: &mut Opened<'_>, id: u64) {
    o.shell(|s, _, cx| {
        let started = ShareStarted {
            sound: Some(SoundOf::App(Some("Films".into()))),
            ..ShareStarted::default()
        };
        s.client.pretend_sharing(ShareTarget::Window(id), started);
        s.on_event(Some(ClientEvent::ShareChanged), cx);
    });
}

fn sound_is(o: &mut Opened<'_>, state: ShareSoundState) {
    o.shell(|s, _, cx| {
        s.client.pretend_share_sound_is(state);
        s.on_event(Some(ClientEvent::ShareChanged), cx);
    });
}

/// What a screen reader says of the switch besides its name.
fn said(o: &mut Opened<'_>) -> String {
    tree(o.cx).labelled(SWITCH).description.clone().unwrap()
}

#[gpui::test]
fn the_switch_turns_the_sound_on_and_off_by_mouse_and_by_keyboard(cx: &mut TestAppContext) {
    let (mut o, mut asked) = sharing(cx);
    let click = |o: &mut Opened<'_>| {
        let switch = o.cx.debug_bounds("sharing-sound").expect("the switch");
        o.cx.simulate_click(switch.center(), Modifiers::none());
    };
    assert_eq!(asked.next_ask(), None, "off with every share");
    click(&mut o);
    assert_eq!(asked.next_ask(), Some(true));
    sound_is(&mut o, ShareSoundState::On);
    click(&mut o);
    assert_eq!(asked.next_ask(), Some(false));
    sound_is(&mut o, ShareSoundState::Off);

    o.tab_to(SWITCH);
    o.press("space");
    assert_eq!(asked.next_ask(), Some(true));
    sound_is(&mut o, ShareSoundState::On);
    o.press("enter");
    assert_eq!(asked.next_ask(), Some(false), "the keys stayed on it");
    assert_eq!(asked.next_ask(), None);
}

#[gpui::test]
fn what_goes_along_is_said_before_the_sound_is_on(cx: &mut TestAppContext) {
    let (mut o, _asked) = sharing(cx);
    let note = "With it on, everything Films plays is shared, from its other windows too.";
    let says = said(&mut o);
    assert!(
        says.starts_with(&format!("Sound of Films: off. {note}")),
        "{says}"
    );
    sound_is(&mut o, ShareSoundState::On);
    assert_eq!(said(&mut o), "Sound of Films: on");
}

/// All that goes along is said when a share first gets its sound, and not at every press.
#[gpui::test]
fn turning_it_on_says_once_what_others_hear(cx: &mut TestAppContext) {
    let (mut o, _asked) = sharing(cx);
    let turned_on = |o: &mut Opened<'_>| {
        o.shell(|s, _, cx| {
            s.toasts = Default::default();
            s.turn_share_sound(true, cx);
        });
        o.cx.run_until_parked();
        let shown = tree(o.cx);
        let shown = shown.nodes.iter().filter_map(|n| n.label.clone());
        let told = |label: &String| {
            label.starts_with("Everything Films plays") && label.contains("Use headphones")
        };
        shown.filter(told).count()
    };
    assert_eq!(turned_on(&mut o), 1);
    assert_eq!(turned_on(&mut o), 0, "you know");
    shares(&mut o, 9);
    assert_eq!(turned_on(&mut o), 1, "another window, with no end between");
    shares(&mut o, 9);
    assert_eq!(turned_on(&mut o), 0, "the same one");
    o.shell(|s, _, cx| {
        s.client
            .pretend_share(yapp_client_core::call::ScreenShare::Off);
        s.on_event(Some(ClientEvent::ShareChanged), cx);
    });
    shares(&mut o, 8);
    assert_eq!(turned_on(&mut o), 1, "another share, another sound");
}

/// The same switch, in words, on the share itself.
#[gpui::test]
fn a_right_click_on_your_share_turns_its_sound_on_and_off(cx: &mut TestAppContext) {
    let mut o = crate::call_controls::shell_tests::in_call(cx, YourCamera::Off);
    let mut asked = o.shell(|s, _, _| s.client.pretend_share_sound());
    shares(&mut o, 7);
    for on in [true, false] {
        o.cx.run_until_parked();
        let tile = o.cx.debug_bounds("share-tile").expect("your share");
        let right = gpui::MouseButton::Right;
        (o.cx).simulate_mouse_down(tile.center(), right, Modifiers::none());
        o.cx.run_until_parked();
        let tree = tree(o.cx);
        let row = tree
            .nodes
            .iter()
            .find(|n| n.role.starts_with("MenuItem") && n.label.as_deref() == Some(SWITCH));
        assert!(row.is_some(), "{:?}", tree.with_role("MenuItem"));
        o.cx.simulate_keystrokes("home down down down down enter");
        assert_eq!(asked.next_ask(), Some(on));
        sound_is(
            &mut o,
            if on {
                ShareSoundState::On
            } else {
                ShareSoundState::Off
            },
        );
    }
}

/// Ticked is what you chose; the row says when nothing is sent all the same, as the bar does.
#[gpui::test]
fn the_row_says_when_the_sound_isnt_going_out(cx: &mut TestAppContext) {
    let mut o = crate::call_controls::shell_tests::in_call(cx, YourCamera::Off);
    shares(&mut o, 7);
    let says = |o: &mut Opened<'_>, state| {
        sound_is(o, state);
        o.cx.run_until_parked();
        let tile = o.cx.debug_bounds("share-tile").expect("your share");
        let right = gpui::MouseButton::Right;
        (o.cx).simulate_mouse_down(tile.center(), right, Modifiers::none());
        o.cx.run_until_parked();
        let tree = tree(o.cx);
        let mut rows = tree.nodes.iter().filter(|n| {
            let label = n.label.as_deref().unwrap_or_default();
            n.role.starts_with("MenuItem") && label.starts_with(SWITCH)
        });
        let label = rows.next().and_then(|row| row.label.clone());
        o.cx.simulate_keystrokes("escape");
        label.expect("its row")
    };
    assert_eq!(says(&mut o, ShareSoundState::Off), SWITCH);
    assert_eq!(says(&mut o, ShareSoundState::On), SWITCH);
    let starting = says(&mut o, ShareSoundState::Starting);
    assert_eq!(starting, "Sound of Films: starting…");
    let waiting = says(&mut o, ShareSoundState::NotAllowed);
    assert_eq!(waiting, "Sound of Films: waiting");
}

/// The new one is there, and the switch you press is still the old one's.
#[gpui::test]
fn the_sound_switch_of_the_one_before_turns_nothing_on(cx: &mut TestAppContext) {
    let (mut o, mut asked) = sharing(cx);
    let with = |of| ShareStarted {
        sound: Some(of),
        ..ShareStarted::default()
    };
    let films = with(SoundOf::App(Some("Films".into())));
    o.shell(|s, _, _| s.client.pretend_sharing(ShareTarget::Window(7), films));
    o.run_jobs();
    o.shell(|s, _, cx| {
        let whole = with(SoundOf::Computer);
        s.client.pretend_sharing(ShareTarget::Screen(1), whole);
        s.turn_share_sound(true, cx);
        assert_eq!(s.your_share.told_of_sound, None);
    });
    assert_eq!(asked.next_ask(), None);
    o.run_jobs();
    o.shell(|s, _, cx| s.turn_share_sound(true, cx));
    assert_eq!(asked.next_ask(), Some(true));
}
