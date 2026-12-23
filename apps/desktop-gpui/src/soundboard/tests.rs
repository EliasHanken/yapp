//! The call's sounds in the shell, on an offline client told what the server would have
//! said.

use gpui::{
    Focusable as _, KeyDownEvent, Keystroke, Modifiers, MouseButton, TestAppContext, px, size,
};
use yapp_client_core::{ConnectionState, HeldBack, KnownSounds};
use yapp_domain::{ChannelId, ChannelMedium, Role, SoundId, SoundName, UserId};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::soundboard::SoundDto;
use yapp_protocol::voice_host::HeldBackBy;

use super::SHOWN_FOR;
use crate::a11y_tree;
use crate::confirm::{Confirmation, asks};
use crate::shell::Shell;
use crate::shell_fixture::{COVERS, Cover, Opened, open, workspace};

struct Call<'a> {
    o: Opened<'a>,
    lounge: ChannelId,
    general: ChannelId,
    kim: UserId,
    horn: SoundDto,
}

fn seat(room: ChannelId, user: UserId) -> VoiceStateDto {
    VoiceStateDto {
        user_id: user,
        channel_id: room,
        self_mute: false,
        self_deaf: false,
        sharing: None,
        camera: false,
        terminal: None,
        muted_by_staff: false,
    }
}

/// You and Kim in the lounge, with the call on screen and the keys in the message box.
fn in_a_call(cx: &mut TestAppContext) -> Call<'_> {
    cx.update(super::bind_keys);
    let mut home = workspace("Home", Role::Member, &["general", "lounge"]);
    home.channels[1].medium = ChannelMedium::Voice;
    let (ws, general, lounge) = (home.id, home.channels[0].id, home.channels[1].id);
    let mut o = open(cx, vec![home], vec![]);
    let sound = |name: &str| SoundDto {
        id: SoundId::new(),
        workspace_id: ws,
        name: SoundName::parse(name).expect("a name"),
        emoji: None,
        duration_ms: 4_000,
        created_by: None,
    };
    let sounds = vec![sound("Airhorn"), sound("Drum roll"), sound("Sad trombone")];
    let (horn, kim) = (sounds[0].clone(), UserId::new());
    o.shell(|s, window, cx| {
        s.client.pretend_online();
        s.client.pretend_server_has_soundboard(true);
        let seats = vec![seat(lounge, s.client.user_id()), seat(lounge, kim)];
        s.client.pretend_in_voice(lounge, seats);
        let known = KnownSounds::Known(sounds.into());
        s.client.pretend_call_sounds(ws, &[lounge], known);
        s.select_channel(lounge, cx);
        s.focus_composer(window, cx);
    });
    Call {
        o,
        lounge,
        general,
        kim,
        horn,
    }
}

impl Call<'_> {
    fn drawn(&mut self, what: String) -> bool {
        self.o.cx.debug_bounds(what.leak()).is_some()
    }

    fn keys(&mut self, keys: &str) {
        self.o.cx.simulate_keystrokes(keys);
        self.o.cx.run_until_parked();
    }

    fn labels(&mut self, role: &str) -> Vec<String> {
        let tree = a11y_tree::tree(self.o.cx);
        let nodes = tree.with_role(role);
        nodes.iter().filter_map(|n| n.label.clone()).collect()
    }

    fn is_open(&mut self) -> bool {
        self.drawn("sound-panel".into())
    }

    fn hears_any(&mut self) -> bool {
        self.o.shell(|s, _, _| s.client.soundboard_prefs().on)
    }

    /// Kim plays the horn.
    fn kim_plays(&mut self) {
        let (room, kim, horn) = (self.lounge, self.kim, self.horn.id);
        let rt = self.o.rt.handle().clone();
        let _in_it = rt.enter();
        self.o
            .shell(|s, _, _| s.client.pretend_sound_played(room, kim, horn));
        self.o.cx.run_until_parked();
    }

    /// Whether the message box has the keys.
    fn writing(&mut self) -> bool {
        self.o.shell(|s, window, cx| {
            let composer = s.composer(crate::composer::ComposeTarget::Channel);
            composer.is_some_and(|c| c.input.read(cx).focus_handle(cx).is_focused(window))
        })
    }

    /// Whether a sound was asked for: with no server there it fails, and says so.
    fn asked_for_one(&mut self) -> bool {
        self.o.run_jobs();
        self.drawn("sounds-problem".into())
    }
}

#[gpui::test]
fn the_keys_open_it_find_a_sound_play_it_and_go_back(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.keys("cmd-shift-s");
    assert!(c.is_open());
    let all = ["Airhorn", "Drum roll", "Sad trombone"];
    assert_eq!(c.labels("ListBoxOption"), all);
    c.o.cx.simulate_input("ROLL");
    c.o.cx.run_until_parked();
    assert_eq!(c.labels("ListBoxOption"), ["Drum roll"]);
    c.keys("enter");
    assert!(c.asked_for_one());
    assert!(c.is_open(), "for the next one");
    c.keys("escape");
    assert!(!c.is_open());
    assert!(c.writing(), "the keys are back in the message box");
}

#[gpui::test]
fn enter_held_down_plays_nothing_by_itself(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    // As after Enter on it in ⌘K, held a moment too long.
    c.o.shell(|s, window, cx| s.open_sounds(window, cx));
    let keystroke = Keystroke::parse("enter").expect("a key");
    for _ in 0..3 {
        c.o.cx.simulate_event(KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: true,
            prefer_character_input: false,
        });
    }
    assert!(!c.asked_for_one());
    c.keys("enter");
    assert!(c.asked_for_one(), "pressed anew");
}

#[gpui::test]
fn it_closes_under_whatever_covers_the_window(cx: &mut TestAppContext) {
    cx.update(crate::confirm::bind_keys);
    let question: Cover = ("a question", |s, window, cx| {
        let asked = Confirmation::new(asks::end_room("den", 0), cx, |_: &mut Shell, _, _| ());
        s.ask(asked, window, cx)
    });
    for (name, cover) in COVERS.into_iter().chain([question]) {
        let mut c = in_a_call(cx);
        c.keys("cmd-shift-s");
        assert!(c.is_open());
        c.o.shell(cover);
        c.o.cx.run_until_parked();
        assert!(!c.is_open(), "{name}");
        c.keys("escape");
        assert!(c.writing(), "{name}: the keys are back");
    }
}

#[gpui::test]
fn from_a_page_the_keys_go_on_to_the_message_box(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    let client = c.o.shell(|s, _, _| s.client.clone());
    c.o.rt.block_on(client.pretend_inbox(Some(vec![]))).unwrap();
    c.o.shell(|s, window, cx| s.open_activity(window, cx));
    c.o.cx.run_until_parked();
    assert!(!c.writing(), "the page has them");
    c.o.shell(|s, window, cx| s.toggle_sounds(window, cx));
    c.o.cx.run_until_parked();
    assert!(c.is_open());
    c.keys("escape");
    assert!(!c.is_open());
    assert!(c.writing());
}

#[gpui::test]
fn a_click_plays_one_and_a_click_on_the_button_or_elsewhere_closes(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    let button = c.o.cx.debug_bounds("stage-sounds").expect("drawn").center();
    c.o.cx.simulate_click(button, Modifiers::none());
    assert!(c.is_open());
    let horn: &'static str = format!("sound-{}", c.horn.id).leak();
    let horn = c.o.cx.debug_bounds(horn).expect("drawn").center();
    c.o.cx.simulate_click(horn, Modifiers::none());
    assert!(c.asked_for_one());
    c.o.cx.simulate_input("sad");
    c.o.cx.run_until_parked();
    let typed = c.labels("ListBoxOption");
    assert_eq!(typed, ["Sad trombone"], "the keys stayed in the field");
    c.o.cx.simulate_click(button, Modifiers::none());
    assert!(!c.is_open());
    c.o.cx.simulate_click(button, Modifiers::none());
    assert!(c.is_open());
    let messages = gpui::point(px(5.0), px(5.0));
    c.o.cx.simulate_click(messages, Modifiers::none());
    assert!(!c.is_open());
}

/// The menu opened by the press that closes the panel remembers what had the keys.
#[gpui::test]
fn after_a_right_click_elsewhere_and_its_menu_you_can_type(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.keys("cmd-shift-s");
    assert!(c.is_open());
    let kim = format!("tile-{}", c.kim).leak();
    let kim = c.o.cx.debug_bounds(kim).expect("drawn").center();
    let (right, none) = (MouseButton::Right, Modifiers::none());
    c.o.cx.simulate_mouse_down(kim, right, none);
    c.o.cx.simulate_mouse_up(kim, right, none);
    c.o.cx.run_until_parked();
    assert!(!c.is_open());
    assert!(!c.labels("Menu").is_empty(), "Kim's");
    c.keys("escape");
    assert!(c.labels("Menu").is_empty());
    assert!(c.writing());
}

/// Not back to what had them before the panel.
#[gpui::test]
fn a_click_elsewhere_puts_the_keys_where_it_went(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.o.tab_to("Sounds");
    c.keys("cmd-shift-s");
    assert!(c.is_open() && !c.writing());
    let message_box = c.o.cx.debug_bounds("composer-box").expect("drawn");
    let text = message_box.center();
    c.o.cx.simulate_click(text, Modifiers::none());
    c.o.cx.run_until_parked();
    assert!(!c.is_open());
    assert!(c.writing());
}

#[gpui::test]
fn from_elsewhere_it_goes_to_the_call_first(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    let (general, lounge) = (c.general, c.lounge);
    c.keys("cmd-shift-s");
    c.o.shell(|s, _, cx| s.select_channel(general, cx));
    let still = c.o.shell(|s, _, _| s.sounds_open());
    assert!(!still, "it closes with the call's buttons");
    c.o.shell(|s, window, cx| s.focus_composer(window, cx));
    c.keys("cmd-shift-s");
    assert!(c.is_open());
    assert_eq!(c.o.shell(|s, _, _| s.channel), Some(lounge));
}

#[gpui::test]
fn a_workspace_without_sounds_has_no_button(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    assert!(c.drawn("stage-sounds".into()));
    c.keys("cmd-shift-s");
    c.o.shell(|s, _, cx| {
        let ws = s.workspaces[0].id;
        s.client.pretend_call_sounds(ws, &[], KnownSounds::Loading);
        cx.notify();
    });
    assert!(!c.is_open(), "turned off while it was open");
    assert!(!c.drawn("stage-sounds".into()));
    c.keys("cmd-shift-s");
    assert!(!c.is_open());
}

#[gpui::test]
fn whoever_may_not_play_is_told_why_and_can_still_mute_them_all(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.o.shell(|s, _, cx| {
        s.client.pretend_held_back(HeldBack {
            by: HeldBackBy::Mute,
            until: None,
        });
        cx.notify();
    });
    c.keys("cmd-shift-s");
    assert!(c.is_open());
    assert!(c.labels("ListBoxOption").is_empty());
    assert!(c.hears_any());
    c.o.tab_to("Mute all sounds for me");
    c.o.press("space");
    c.o.cx.run_until_parked();
    assert!(!c.hears_any());
    c.keys("escape");
    assert!(!c.is_open());
}

#[gpui::test]
fn who_played_what_shows_beside_them_and_nothing_plays_meanwhile(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.keys("cmd-shift-s");
    c.kim_plays();
    let kim = c.kim;
    for place in ["tile", "list"] {
        assert!(c.drawn(format!("{place}-played-{kim}")), "{place}");
    }
    let people = c.labels("ListItem");
    let said = people.iter().any(|p| p.ends_with(", played Airhorn"));
    assert!(said, "{people:?}");
    c.keys("enter");
    assert!(!c.asked_for_one(), "one at a time");
    c.o.cx.executor().advance_clock(SHOWN_FOR);
    c.o.cx.run_until_parked();
    assert!(!c.drawn(format!("tile-played-{kim}")));
}

#[gpui::test]
fn while_reconnecting_nothing_is_asked_for(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.keys("cmd-shift-s");
    c.o.shell(|s, _, _| (s.client).pretend_connection(ConnectionState::Connecting));
    c.keys("enter");
    assert!(!c.asked_for_one());
}

#[gpui::test]
fn it_fits_the_smallest_window(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    let window = size(px(crate::NARROWEST_WINDOW), px(400.0));
    c.o.cx.simulate_resize(window);
    c.keys("cmd-shift-s");
    let panel = c.o.cx.debug_bounds("sound-panel").expect("drawn");
    assert!(
        panel.left() >= px(0.0) && panel.right() <= window.width,
        "{panel:?}"
    );
    assert!(
        panel.top() >= px(0.0) && panel.bottom() <= window.height,
        "{panel:?}"
    );
}
