//! The key for talking to everyone, held in the shell: whenever its release may go unheard,
//! the microphone closes.

use gpui::{Modifiers, TestAppContext};
use yapp_client_core::VoiceInput;
use yapp_domain::{ChannelMedium, Role};

use crate::lifecycle::PutAway;
use crate::shell_fixture::{Opened, open, workspace};

/// You're in a call, and `key` opens the microphone.
fn in_a_call<'a>(cx: &'a mut TestAppContext, key: &str) -> Opened<'a> {
    let mut dto = workspace("Home", Role::Member, &["general", "lounge"]);
    dto.channels[1].medium = ChannelMedium::Voice;
    let lounge = dto.channels[1].id;
    let mut o = open(cx, vec![dto], Vec::new());
    let client = o.shell(|s, _, _| s.client.clone());
    o.rt.block_on(client.set_push_to_talk_key(Some(key)))
        .expect("the key is kept");
    o.rt.block_on(client.set_voice_input(VoiceInput::PushToTalk))
        .expect("so is the way to talk");
    o.shell(|s, _, cx| {
        s.client.pretend_online();
        s.client.pretend_in_voice(lounge, Vec::new());
        cx.notify();
    });
    assert!(!talks(&mut o));
    o
}

fn talks(o: &mut Opened<'_>) -> bool {
    o.shell(|s, _, _| s.client.mic_open())
}

fn modifiers(o: &mut Opened<'_>, down: Modifiers) {
    o.cx.simulate_modifiers_change(down);
    o.cx.run_until_parked();
}

#[gpui::test]
fn it_talks_while_the_key_is_down(cx: &mut TestAppContext) {
    let mut o = in_a_call(cx, "v");
    o.hold("v", 2);
    assert!(talks(&mut o));
    o.comes_up("v");
    assert!(!talks(&mut o));
}

#[gpui::test]
fn it_talks_where_a_community_is_run_too(cx: &mut TestAppContext) {
    let mut o = in_a_call(cx, "v");
    o.shell(|s, window, cx| s.show_run(0, crate::running::RunPage::People, window, cx));
    o.hold("v", 1);
    assert!(talks(&mut o));
    o.comes_up("v");
    assert!(!talks(&mut o));
}

/// macOS says nothing of a key that comes up while ⌘ is down.
#[gpui::test]
fn it_stops_as_command_goes_down(cx: &mut TestAppContext) {
    let mut o = in_a_call(cx, "v");
    o.cx.simulate_keystrokes("v");
    assert!(talks(&mut o));
    modifiers(&mut o, Modifiers::command());
    assert!(!talks(&mut o), "V may come up unheard from here on");
    modifiers(&mut o, Modifiers::none());
    assert!(!talks(&mut o), "and has, for all anyone knows");
    // Still repeated without ⌘, it's down, and its release will be heard.
    o.goes_on("v", 1);
    assert!(talks(&mut o));
    o.comes_up("v");
    assert!(!talks(&mut o));
}

#[gpui::test]
fn it_stops_under_settings_too(cx: &mut TestAppContext) {
    let mut o = in_a_call(cx, "v");
    o.cx.simulate_keystrokes("v");
    o.shell(|s, window, cx| s.toggle_settings(window, cx));
    assert!(talks(&mut o));
    modifiers(&mut o, Modifiers::command());
    assert!(!talks(&mut o));
}

/// A shortcut with the key in it isn't the key.
#[gpui::test]
fn it_never_begins_with_command_down(cx: &mut TestAppContext) {
    let mut o = in_a_call(cx, "k");
    modifiers(&mut o, Modifiers::command());
    o.cx.simulate_keystrokes("cmd-k");
    assert!(!talks(&mut o));
    modifiers(&mut o, Modifiers::none());
    assert!(!talks(&mut o));
}

/// GPUI says nothing of ⌘ if it believes that it's down already, as after ⌘Tab: the key, with
/// ⌘ on it, does.
#[gpui::test]
fn it_stops_as_the_key_is_repeated_with_command(cx: &mut TestAppContext) {
    let mut o = in_a_call(cx, "j");
    o.cx.simulate_keystrokes("j");
    assert!(talks(&mut o));
    o.goes_on("cmd-j", 1);
    assert!(!talks(&mut o));
}

/// And a change to what was so all along means that one went unsaid.
#[cfg(target_os = "macos")]
#[gpui::test]
fn it_stops_when_a_modifier_went_unsaid(cx: &mut TestAppContext) {
    let mut o = in_a_call(cx, "v");
    o.cx.simulate_keystrokes("v");
    assert!(talks(&mut o));
    modifiers(&mut o, Modifiers::none());
    assert!(!talks(&mut o));
}

/// With Shift, "å" comes up as "Å". V stays V.
#[gpui::test]
fn it_stops_with_shift_only_if_that_renames_the_key(cx: &mut TestAppContext) {
    let mut o = in_a_call(cx, "å");
    o.cx.simulate_keystrokes("å");
    assert!(talks(&mut o));
    modifiers(&mut o, Modifiers::shift());
    assert!(!talks(&mut o));

    let client = o.shell(|s, _, _| s.client.clone());
    o.rt.block_on(client.set_push_to_talk_key(Some("v")))
        .expect("another key");
    modifiers(&mut o, Modifiers::none());
    o.cx.simulate_keystrokes("v");
    modifiers(&mut o, Modifiers::shift());
    assert!(talks(&mut o));
    o.comes_up("shift-v");
    assert!(!talks(&mut o));
}

#[gpui::test]
fn it_stops_as_the_window_is_left_or_put_away(cx: &mut TestAppContext) {
    let mut o = in_a_call(cx, "v");
    o.bring_to_front();
    o.cx.simulate_keystrokes("v");
    assert!(talks(&mut o));
    o.cx.deactivate_window();
    o.cx.run_until_parked();
    assert!(!talks(&mut o));
    for away in [
        PutAway::ScreenLocked,
        PutAway::Asleep,
        PutAway::WindowClosed,
    ] {
        o.cx.simulate_keystrokes("v");
        assert!(talks(&mut o));
        o.cx.update(|_, cx| cx.set_global(away));
        o.cx.run_until_parked();
        assert!(!talks(&mut o), "{away:?}");
    }
}

/// Signing out, or a screen that takes the chat's place.
#[gpui::test]
fn it_stops_as_the_chat_goes(cx: &mut TestAppContext) {
    let mut o = in_a_call(cx, "v");
    o.cx.simulate_keystrokes("v");
    let client = o.shell(|s, _, _| s.client.clone());
    assert!(client.mic_open());
    let Opened { shell, cx, .. } = o;
    cx.update(|window, cx| {
        window.replace_root(cx, |_, _| gpui::Empty);
        drop(shell);
    });
    cx.run_until_parked();
    assert!(!client.mic_open());
}
