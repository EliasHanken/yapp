//! The call's sounds in the shell, on an offline client told what the server would have
//! said.

use gpui::{Focusable as _, Modifiers, MouseButton, TestAppContext, px, size};
use yapp_client_core::call::CallQuiet;
use yapp_client_core::{ConnectionState, HeldBack, KnownSounds};
use yapp_domain::{ChannelId, ChannelMedium, Role, SoundId, SoundName, UserId};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::soundboard::SoundDto;
use yapp_protocol::voice_host::HeldBackBy;

use super::SHOWN_FOR;
use crate::a11y_tree;
use crate::call_controls::shell_tests::{focused, to_the_bar};
use crate::call_menu::shell_tests::with_devices;
use crate::confirm::{Confirmation, asks};
use crate::form::testing::run_jobs_until;
use crate::keys::held::testing::as_on_x11;
use crate::reach_tests::wrongs;
use crate::shell::Shell;
use crate::shell_fixture::{COVERS, Cover, Opened, open, workspace};

/// Its row in the call bar's More.
const IN_MORE: &str = "Play a sound…";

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
        aside: None,
        muted_by_staff: false,
        second_share: None,
        asking: None,
    }
}

/// You and Kim in the lounge, with the call on screen and the keys in the message box.
fn in_a_call(cx: &mut TestAppContext) -> Call<'_> {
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

    fn click(&mut self, what: &'static str) {
        let at = self.o.cx.debug_bounds(what).expect("drawn").center();
        self.o.cx.simulate_click(at, Modifiers::none());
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
        let rt = crate::job::Jobs::on(self.o.rt.handle());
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

    /// Waits until a sound was asked for, and says whether it was: with no server there it
    /// fails, and says so.
    fn asked_for_one(&mut self) -> bool {
        run_jobs_until(&self.o.rt, self.o.cx, |cx| {
            cx.debug_bounds("sounds-problem").is_some()
        })
    }

    /// That none is asked for, for about a second.
    fn asked_for_none(&mut self) -> bool {
        self.o.run_jobs();
        !self.drawn("sounds-problem".into())
    }
}

#[gpui::test]
fn the_keys_open_it_find_a_sound_play_it_and_go_back(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.keys("cmd-shift-p");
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

/// The Enter that chose it in ⌘K, held a moment too long, would play one to everybody.
#[gpui::test]
fn enter_held_down_plays_nothing_by_itself(cx: &mut TestAppContext) {
    for on_x11 in [false, true] {
        let mut c = in_a_call(cx);
        if on_x11 {
            c.o.cx.update(|_, cx| as_on_x11(cx));
        }
        c.keys("cmd-k");
        c.o.cx.simulate_input("play a sound");
        c.o.cx.run_until_parked();
        c.o.hold("enter", 3);
        assert!(c.is_open());
        assert!(c.asked_for_none(), "held, X11: {on_x11}");
        c.o.comes_up("enter");
        c.o.press("enter");
        assert!(c.asked_for_one(), "pressed anew, X11: {on_x11}");
    }
}

#[gpui::test]
fn it_closes_under_whatever_covers_the_window(cx: &mut TestAppContext) {
    let question: Cover = ("a question", |s, window, cx| {
        let asked = Confirmation::new(asks::end_room("den", 0), cx, |_: &mut Shell, _, _| ());
        s.ask(asked, window, cx)
    });
    for (name, cover) in COVERS.into_iter().chain([question]) {
        let mut c = in_a_call(cx);
        c.keys("cmd-shift-p");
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

/// Whether More, open or not, has the row for it.
fn more_has_it(c: &mut Call<'_>) -> bool {
    let has = |c: &mut Call<'_>| c.labels("MenuItem").iter().any(|row| row == IN_MORE);
    c.click("stage-more");
    let there = has(c);
    c.keys("escape");
    assert!(!has(c));
    there
}

#[gpui::test]
fn more_opens_it_by_keyboard_and_gets_the_keys_back(cx: &mut TestAppContext) {
    for width in [1200.0, crate::NARROWEST_WINDOW] {
        let mut c = in_a_call(cx);
        c.o.cx.simulate_resize(size(px(width), px(400.0)));
        to_the_bar(&mut c.o);
        c.keys("end");
        c.o.press("enter");
        let rows = c.labels("MenuItem");
        let at = rows.iter().position(|row| row == IN_MORE).expect("in More");
        c.keys(&vec!["down"; at + 1].join(" "));
        c.o.press("enter");
        assert!(c.is_open(), "at {width}");
        c.o.cx.simulate_input("sad");
        c.o.cx.run_until_parked();
        assert_eq!(c.labels("ListBoxOption"), ["Sad trombone"], "at {width}");
        c.keys("escape");
        assert!(!c.is_open());
        assert_eq!(focused(&mut c.o), "More", "at {width}");
    }
}

#[gpui::test]
fn it_can_be_walked_by_keyboard(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.keys("cmd-shift-p");
    assert_eq!(wrongs(c.o.cx), Vec::<String>::new());
}

#[gpui::test]
fn the_arrows_go_round_the_sounds(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.keys("cmd-shift-p");
    for (key, lit) in [
        ("down", "Drum roll"),
        ("down", "Sad trombone"),
        ("down", "Airhorn"),
        ("up", "Sad trombone"),
        ("home", "Airhorn"),
        ("end", "Sad trombone"),
    ] {
        c.keys(key);
        let tree = a11y_tree::tree(c.o.cx);
        let rows = tree.with_role("ListBoxOption").into_iter();
        let on: Vec<_> = rows.filter(|n| n.selected == Some(true)).collect();
        assert_eq!(on.len(), 1);
        assert_eq!(on[0].label.as_deref(), Some(lit), "{key}");
    }
}

#[gpui::test]
fn a_click_plays_one_and_a_click_elsewhere_closes(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.keys("cmd-shift-p");
    let horn = format!("sound-{}", c.horn.id).leak();
    c.click(horn);
    assert!(c.asked_for_one());
    c.o.cx.simulate_input("sad");
    c.o.cx.run_until_parked();
    let typed = c.labels("ListBoxOption");
    assert_eq!(typed, ["Sad trombone"], "the keys stayed in the field");
    let messages = gpui::point(px(5.0), px(5.0));
    c.o.cx.simulate_click(messages, Modifiers::none());
    assert!(!c.is_open());
    // One press on More puts it away and shows what else is there.
    c.keys("cmd-shift-p");
    c.click("stage-more");
    assert!(!c.is_open());
    assert!(c.labels("Menu").contains(&"More".to_owned()));
}

/// The menu opened by the press that closes the panel remembers what had the keys.
#[gpui::test]
fn after_a_right_click_elsewhere_and_its_menu_you_can_type(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.keys("cmd-shift-p");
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
    to_the_bar(&mut c.o);
    c.keys("cmd-shift-p");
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
    c.keys("cmd-shift-p");
    c.o.shell(|s, _, cx| s.select_channel(general, cx));
    let still = c.o.shell(|s, _, _| s.sounds_open());
    assert!(!still, "it closes with the call's buttons");
    c.o.shell(|s, window, cx| s.focus_composer(window, cx));
    c.keys("cmd-shift-p");
    assert!(c.is_open());
    assert_eq!(c.o.shell(|s, _, _| s.channel), Some(lounge));
}

#[gpui::test]
fn a_workspace_without_sounds_has_none_in_more(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    // More is there either way.
    with_devices(&mut c.o);
    assert!(more_has_it(&mut c));
    c.keys("cmd-shift-p");
    c.o.shell(|s, _, cx| {
        let ws = s.workspaces[0].id;
        s.client.pretend_call_sounds(ws, &[], KnownSounds::Loading);
        cx.notify();
    });
    assert!(!c.is_open(), "turned off while it was open");
    assert!(!more_has_it(&mut c));
    c.keys("cmd-shift-p");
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
    c.keys("cmd-shift-p");
    assert!(c.is_open());
    assert!(c.labels("ListBoxOption").is_empty());
    let why = "A moderator muted you, so you can't play sounds for now.";
    crate::a11y_tree::tree(c.o.cx).explains(&[why]);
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
    c.keys("cmd-shift-p");
    c.kim_plays();
    let kim = c.kim;
    for place in ["tile", "list"] {
        assert!(c.drawn(format!("{place}-played-{kim}")), "{place}");
    }
    let people = c.labels("ListItem");
    let said = people.iter().any(|p| p.ends_with(", played Airhorn"));
    assert!(said, "{people:?}");
    c.keys("enter");
    assert!(c.asked_for_none(), "one at a time");
    c.o.cx.executor().advance_clock(SHOWN_FOR);
    c.o.cx.run_until_parked();
    assert!(!c.drawn(format!("tile-played-{kim}")));
}

#[gpui::test]
fn while_reconnecting_nothing_is_asked_for(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.keys("cmd-shift-p");
    let says_it_cant = |c: &mut Call<'_>| {
        let tree = a11y_tree::tree(c.o.cx);
        let sounds = tree.with_role("ListBoxOption");
        sounds.iter().map(|n| n.disabled).collect::<Vec<_>>()
    };
    assert_eq!(says_it_cant(&mut c), [false; 3]);
    c.o.shell(|s, _, _| (s.client).pretend_connection(ConnectionState::Connecting));
    c.keys("down");
    assert_eq!(says_it_cant(&mut c), [true; 3]);
    c.keys("enter");
    assert!(c.asked_for_none());
}

#[gpui::test]
fn it_fits_the_smallest_window(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    let window = size(px(crate::NARROWEST_WINDOW), px(400.0));
    c.o.cx.simulate_resize(window);
    c.keys("cmd-shift-p");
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

#[gpui::test]
fn whoever_may_add_sounds_gets_there_from_the_panel(cx: &mut TestAppContext) {
    use crate::running::RunPage;
    let mut c = in_a_call(cx);
    c.keys("cmd-shift-p");
    assert!(!c.drawn("sounds-add".into()), "a member may not");
    // Made an admin while it's open.
    c.o.shell(|s, _, cx| {
        s.workspaces[0].standing = yapp_domain::Standing::built_in(Role::Admin);
        cx.notify();
    });
    c.o.tab_to("Add a sound…");
    c.o.press("enter");
    c.o.cx.run_until_parked();
    assert!(!c.is_open(), "it made way");
    let run = c.o.shell(|s, _, _| s.run_panel()).expect("open");
    let inside = run.read_with(c.o.cx, |run, cx| {
        use crate::paged::Paged as _;
        (run.frame().tab, run.inner_page(cx))
    });
    assert_eq!(inside, (RunPage::Sounds, Some("Add a sound".into())));
    assert_eq!(focused(&mut c.o), "Choose a file…");
}

#[gpui::test]
fn unmuting_while_you_try_a_sound_says_why_the_call_hears_nothing(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    let why = |c: &mut Call<'_>| c.o.shell(|s, _, _| s.unmuted_for_later());
    assert_eq!(why(&mut c), None);
    let quiet =
        c.o.shell(|s, _, _| (s.client).quiet_call(CallQuiet::Microphone));
    let until = "The call can't hear you until you stop listening";
    assert_eq!(why(&mut c), Some(until));
    drop(quiet);
    assert_eq!(why(&mut c), None);
}
