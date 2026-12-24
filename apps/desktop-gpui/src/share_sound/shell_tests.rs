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
    assert!(said(&mut o).starts_with(note));
    let shown = tree(o.cx);
    let shown = shown.with_role("Status");
    let shown = shown.iter().filter_map(|n| n.label.as_deref());
    assert_eq!(shown.filter(|label| label.starts_with(note)).count(), 1);
}
