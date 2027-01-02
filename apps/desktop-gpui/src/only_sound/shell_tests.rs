//! Sharing only the sound of a program, inside the shell: picking one, the sign, and all that
//! ends it.

use std::sync::{Arc, Mutex};

use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext, px, size};
use yapp_client_core::ClientEvent;
use yapp_client_core::call::{
    CallState, OnlySound, PretendCall, ProgramSound, ScreenShare, ShareStarted, ShareStop,
    ShareTarget, SoundOf, Unheard, YourCamera,
};
use yapp_domain::{ChannelId, ChannelUse};
use yapp_protocol::company::{OnlySoundDto, VoiceCompanyDto};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::ShareSlot;

use super::{OLD_SERVER, SOUND_RECORDING_SETTINGS};
use crate::a11y_tree::{A11yTree, tree};
use crate::call_controls::shell_tests::{focused, in_call, to_the_bar};
use crate::camera_view::shell_tests::OneCamera;
use crate::lifecycle::PutAway;
use crate::palette::Command;
use crate::share::ShareAction;
use crate::shell::ModalKind;
use crate::shell_fixture::{Opened, not_for_you, person};

type Playing = Arc<Mutex<Vec<&'static str>>>;

struct Sharer<'a> {
    o: Opened<'a>,
    call: PretendCall,
    playing: Playing,
}

/// You alone in "lounge" on a computer where these play something and could be shared.
fn sharer<'a>(cx: &'a mut TestAppContext, playing: &[&'static str]) -> Sharer<'a> {
    let mut o = in_call(cx, YourCamera::Off);
    let playing = Playing::new(Mutex::new(playing.to_vec()));
    let programs = playing.clone();
    let call = o.shell(|s, _, _| {
        s.client.pretend_server_says_who_watches(true);
        s.client.pretend_call_state(CallState::Connected);
        let engine = OneCamera::that_shares_the_sound_of(programs);
        s.client.pretend_engine(Arc::new(engine))
    });
    Sharer { o, call, playing }
}

pub(crate) fn sound_is(o: &mut Opened<'_>, now: OnlySound) {
    o.shell(|s, _, cx| {
        s.client.pretend_only_sound(now);
        s.on_event(Some(ClientEvent::ShareChanged), cx);
    });
    o.cx.run_until_parked();
}

pub(crate) fn player_on() -> OnlySound {
    OnlySound::On {
        of: ProgramSound::new(7, "Player"),
        silenced: false,
        unheard: None,
    }
}

impl Sharer<'_> {
    fn reach_the_share_button(&mut self) {
        to_the_bar(&mut self.o);
        self.o.cx.simulate_keystrokes("home");
        for _ in 0..10 {
            if focused(&mut self.o) == "Share your screen" {
                return;
            }
            self.o.cx.simulate_keystrokes("right");
        }
        panic!("no share button on the bar");
    }

    fn open(&mut self) {
        self.o
            .shell(|s, window, cx| s.open_sound_picker(window, cx));
        self.o.run_jobs();
    }

    fn tree(&mut self) -> A11yTree {
        self.o.cx.run_until_parked();
        tree(self.o.cx)
    }

    /// The programs in the list, and which is picked.
    fn listed(&mut self) -> (Vec<String>, Option<String>) {
        let tree = self.tree();
        let rows = tree.with_role("RadioButton");
        let picked = |n: &&&crate::a11y_tree::A11yNode| n.toggled.as_deref() == Some("True");
        (
            rows.iter().filter_map(|n| n.label.clone()).collect(),
            rows.iter().find(picked).and_then(|n| n.label.clone()),
        )
    }

    /// The call does what it was asked, and the shell hears of it.
    fn catch_up(&mut self) -> OnlySound {
        self.o.run_jobs();
        self.call.catch_up();
        self.o.run_jobs();
        self.o.shell(|s, _, cx| {
            s.on_event(Some(ClientEvent::ShareChanged), cx);
            s.client.only_sound()
        })
    }

    fn says(&mut self, words: &str) -> bool {
        let tree = self.tree();
        let texts = |n: &crate::a11y_tree::A11yNode| {
            [n.label.clone(), n.value.clone(), n.description.clone()]
                .into_iter()
                .flatten()
                .any(|t| t.contains(words))
        };
        tree.nodes.iter().any(texts)
    }

    fn goes(&mut self, away: PutAway) {
        self.o.cx.update(|_, cx| cx.set_global(away));
        self.o.cx.run_until_parked();
    }

    /// You're in another call now; the app `heard` of it, or not yet.
    fn moved(&mut self, heard: bool) {
        self.o.shell(|s, _, cx| {
            let here = s.client.voice_here().expect("in a call");
            let you = s.client.voice_in(here)[0];
            let other = ChannelId::new();
            let seat = VoiceStateDto {
                channel_id: other,
                ..you
            };
            s.client.pretend_in_voice(other, vec![seat]);
            if heard {
                s.on_event(Some(ClientEvent::VoiceChanged), cx);
            }
        });
        self.o.cx.run_until_parked();
    }

    /// The `nth` click in a row, on `what`.
    fn clicks(&mut self, what: &'static str, nth: usize) {
        self.o.cx.run_until_parked();
        let bounds = self.o.cx.debug_bounds(what).expect(what);
        let position = match what {
            // Beside the dialog, which is in its middle.
            "modal-scrim" => bounds.origin + gpui::point(px(20.0), px(20.0)),
            _ => bounds.center(),
        };
        let (modifiers, button) = (Modifiers::none(), MouseButton::Left);
        self.o.cx.simulate_mouse_move(position, None, modifiers);
        self.o.cx.simulate_event(MouseDownEvent {
            position,
            modifiers,
            button,
            click_count: nth,
            first_mouse: false,
        });
        self.o.cx.simulate_event(MouseUpEvent {
            position,
            modifiers,
            button,
            click_count: nth,
        });
        self.o.cx.run_until_parked();
    }

    fn is_open(&mut self) -> bool {
        self.o.shell(|s, _, _| s.modal_is(ModalKind::SoundPicker))
    }

    /// Ida is in the call too, whose app is too old to say if they listen. These listen to
    /// what you share, if that's on.
    fn with_ida(&mut self, listeners: &[&str]) {
        let ida = person("Ida");
        let mut people: Vec<_> = listeners.iter().map(|name| person(name)).collect();
        let listeners = people.iter().map(|person| person.id).collect();
        people.push(ida.clone());
        let client = self.o.shell(|s, _, _| s.client.clone());
        (self.o.rt.block_on(client.pretend_people(people))).expect("kept");
        self.o.shell(|s, _, cx| {
            let lounge = s.channel.expect("the lounge");
            let you = s.client.voice_in(lounge)[0];
            let theirs = VoiceStateDto {
                user_id: ida.id,
                ..you
            };
            let yours = OnlySoundDto {
                user_id: you.user_id,
                from: Some("Player".into()),
                since: time::OffsetDateTime::UNIX_EPOCH,
                listeners,
                bot: false,
            };
            let on = s.client.only_sound().of().is_some();
            s.client.pretend_in_voice(lounge, vec![you, theirs]);
            s.client.pretend_company(VoiceCompanyDto {
                silent: vec![ida.id],
                sounds: on.then_some(yours).into_iter().collect(),
                ..VoiceCompanyDto::none(lounge)
            });
            cx.notify();
        });
    }

    fn offered(&mut self, command: Command) -> bool {
        let here = self.o.shell(|s, _, cx| s.here(&[], cx));
        crate::palette::commands(command.label(), &here).contains(&command)
    }

    /// The rows of the open menu.
    fn rows(&mut self) -> Vec<String> {
        let tree = self.tree();
        let rows = tree.nodes.iter().filter(|n| n.role.starts_with("MenuItem"));
        rows.filter_map(|n| n.label.clone()).collect()
    }
}

#[gpui::test]
fn you_pick_what_plays_and_read_who_hears_it_and_what_name_they_see(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Films", "Player"]);
    s.open();
    assert_eq!(
        s.listed(),
        (vec!["Films".into(), "Player".into()], Some("Films".into()))
    );
    assert!(s.says("goes to lounge, from all its windows and tabs"));
    assert!(s.says("Others see its name: “Films”."));
    let safari = s.says("Safari's sound can't be shared here.");
    assert_eq!(safari, cfg!(target_os = "macos"));
    assert!(!s.says("window instead"), "nobody knows that it helps");
    let mac = s.says("is set in the player, not with your Mac's volume");
    assert_eq!(mac, cfg!(target_os = "macos"));
    assert!(!s.says("too old"));
    assert_eq!(s.catch_up(), OnlySound::Off, "nothing before you say so");

    s.o.cx.simulate_keystrokes("down");
    assert!(s.says("Others see its name: “Player”."));
    s.o.press("enter");
    assert!(!s.o.shell(|s, _, _| s.modal_is(ModalKind::SoundPicker)));
    let shared = s.catch_up();
    assert_eq!(
        shared.of().and_then(|of| of.name.as_deref()),
        Some("Player")
    );
    assert!(
        s.tree()
            .has("Region", "Sharing the sound of Player in lounge")
    );

    // Another takes its place, and says so first.
    s.open();
    assert!(s.says("It takes the place of the sound of Player."));
    s.o.press("escape");
    s.o.tab_to("Stop sharing");
    s.o.press("enter");
    assert_eq!(s.catch_up(), OnlySound::Stopped(ShareStop::You));
    assert!(
        !s.says("sound of Player"),
        "you stopped it, so nothing is said"
    );
}

/// Old apps go by who shares alone, not by who pressed Listen.
#[gpui::test]
fn you_read_who_may_hear_it_unasked_before_you_start(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Player"]);
    s.open();
    s.with_ida(&[]);
    assert!(s.says("Ida's app is too old to say if they listen. They may hear it."));
    assert!(!s.says("choose whether to listen"), "not all of them do");
}

/// Nobody has said yet who else is there, as just after you joined.
#[gpui::test]
fn while_its_not_known_who_is_there_you_read_that_before_you_start(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Player"]);
    s.open();
    assert!(s.says("It isn't known yet who is in the call"));
    assert!(!s.says("choose whether to listen"));
    s.o.shell(|s, _, cx| {
        let lounge = s.channel.expect("the lounge");
        let seats = s.client.voice_in(lounge);
        s.client.pretend_in_voice(lounge, seats);
        s.client.pretend_company(VoiceCompanyDto::none(lounge));
        cx.notify();
    });
    assert!(!s.says("It isn't known yet"));
    assert!(s.says("The others choose whether to listen."));
}

/// It would go to people you didn't mean.
#[gpui::test]
fn what_you_pick_goes_to_the_call_you_read_and_to_no_other(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Player"]);
    s.open();
    s.moved(true);
    assert!(!s.is_open(), "it closes with that call");
    s.o.press("enter");
    assert_eq!(s.catch_up(), OnlySound::Off);

    // Moved again, and you press before the app heard of it.
    s.open();
    s.moved(false);
    s.o.press("enter");
    assert_eq!(s.catch_up(), OnlySound::Off);
    assert!(s.says("You're in another call now, so nothing was shared."));
}

#[gpui::test]
fn a_pick_that_no_longer_plays_isnt_swapped_for_another(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Films", "Player"]);
    s.open();
    s.o.cx.simulate_keystrokes("down");
    *s.playing.lock().unwrap() = vec!["Album", "Films"];
    s.o.tab_to("Look again");
    s.o.press("enter");
    s.o.run_jobs();
    assert_eq!(s.listed(), (vec!["Album".into(), "Films".into()], None));
    assert!(s.says("“Player” no longer plays anything. Pick another."));
    s.clicks("sound-picker-share", 1);
    assert!(s.is_open());
    assert_eq!(s.catch_up(), OnlySound::Off);
    // Nor when you look once more.
    s.o.tab_to("Look again");
    s.o.press("enter");
    s.o.run_jobs();
    assert_eq!(s.listed().1, None);
    s.o.cx.simulate_keystrokes("down");
    assert_eq!(s.listed().1.as_deref(), Some("Album"), "from the first on");
    s.o.press("enter");
    let shared = s.catch_up();
    assert_eq!(shared.of().and_then(|of| of.name.as_deref()), Some("Album"));
}

/// Pressed again before the list was there.
#[gpui::test]
fn looking_twice_at_once_keeps_the_pick(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Films", "Player"]);
    s.open();
    s.o.cx.simulate_keystrokes("down");
    let playing = s.playing.clone();
    let answer_waits = playing.lock().unwrap();
    s.clicks("sound-picker-again", 1);
    assert!(s.listed().0.is_empty(), "it looks still");
    s.clicks("sound-picker-again", 1);
    drop(answer_waits);
    s.o.run_jobs();
    assert_eq!(s.listed().1.as_deref(), Some("Player"));
}

/// The dialog comes up under the pointer, between the two clicks on what opens it.
#[gpui::test]
fn the_click_that_opened_it_shares_nothing(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Films", "Player"]);
    for what in ["sound-picker-share", "program-sound-1"] {
        s.open();
        for nth in [2, 3] {
            s.clicks(what, nth);
            assert!(s.is_open(), "{what}, {nth}");
        }
        assert_eq!(s.catch_up(), OnlySound::Off, "{what}");
        assert_eq!(s.listed().1.as_deref(), Some("Films"), "{what}");
        s.o.press("escape");
    }
    // Beside the dialog it doesn't close it either.
    s.open();
    s.clicks("modal-scrim", 2);
    assert!(s.is_open());
    s.o.press("escape");
    // Nor does a key still held from choosing it in the search.
    s.open();
    s.o.goes_on("enter", 3);
    assert_eq!(s.catch_up(), OnlySound::Off);

    // Both clicks on the same row, or it's only picked.
    s.clicks("program-sound-0", 1);
    s.clicks("program-sound-1", 2);
    assert!(s.is_open());
    assert_eq!(s.listed().1.as_deref(), Some("Player"));
    s.clicks("program-sound-1", 1);
    s.clicks("program-sound-1", 2);
    assert!(!s.is_open());
    let shared = s.catch_up();
    assert_eq!(
        shared.of().and_then(|of| of.name.as_deref()),
        Some("Player")
    );
}

/// Whoever may hear it unasked matters more than the names of who said they listen.
#[gpui::test]
fn in_a_narrow_window_the_line_keeps_who_may_hear_it_unasked(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Player"]);
    sound_is(&mut s.o, player_on());
    s.with_ida(&["Ada", "Bo", "Mira", "Noor"]);
    let mut wide = |width: f32| {
        s.o.cx.simulate_resize(size(px(width), px(800.0)));
        s.o.cx.run_until_parked();
        let words = s.o.cx.debug_bounds("may-hear-it").expect("it's said");
        words.size.width
    };
    let (whole, narrow) = (wide(1800.0), wide(1100.0));
    assert!(whole - narrow < px(1.0), "{whole} and {narrow}");
}

#[gpui::test]
fn its_looked_for_as_it_opens_and_when_you_ask_again(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &[]);
    s.open();
    assert!(s.says("No program whose sound can be shared plays anything now."));
    s.o.press("enter");
    assert_eq!(s.catch_up(), OnlySound::Off, "there's nothing to share");
    s.playing.lock().unwrap().extend(["Films", "Player"]);
    s.o.cx.run_until_parked();
    assert_eq!(s.listed().0.len(), 0, "not by itself");
    s.o.tab_to("Look again");
    s.o.press("enter");
    s.o.run_jobs();
    assert_eq!(s.listed().0, ["Films", "Player"]);
    s.o.cx.simulate_keystrokes("down");
    s.playing.lock().unwrap().insert(0, "Album");
    s.o.tab_to("Look again");
    s.o.press("enter");
    s.o.run_jobs();
    let now = s.listed();
    assert_eq!(now.0, ["Album", "Films", "Player"]);
    assert_eq!(now.1.as_deref(), Some("Player"), "the pick stays");
}

#[gpui::test]
fn where_none_can_be_shared_it_says_why(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Films"]);
    s.o.shell(|s, _, _| s.client.pretend_server_says_who_watches(false));
    s.open();
    assert!(s.says(OLD_SERVER));
    assert!(s.says("You can still listen"));
    assert!(!s.tree().has("Button", "Share sound"));
    assert!(s.listed().0.is_empty(), "nor is anything looked for");
    s.o.press("enter");
    assert_eq!(s.catch_up(), OnlySound::Off);
    s.o.press("escape");
    assert!(!s.o.shell(|s, _, _| s.modal_is(ModalKind::SoundPicker)));
}

#[gpui::test]
fn on_a_computer_that_cant_its_there_and_says_why(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    let call = o.shell(|s, _, _| {
        s.client.pretend_server_says_who_watches(true);
        s.client.pretend_engine(Arc::new(OneCamera::that_shares()))
    });
    let playing = Playing::default();
    let mut s = Sharer { o, call, playing };
    assert!(s.offered(Command::ShareOnlySound));
    s.open();
    assert!(s.says("Not on this computer."));
    assert!(!s.tree().has("Button", "Share sound"));
}

#[gpui::test]
fn it_ends_when_nobody_is_there_also_before_it_began(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Player"]);
    for (away, why) in [
        (PutAway::ScreenLocked, "when the screen locked"),
        (PutAway::Asleep, "went to sleep"),
        (PutAway::SwitchedUser, "when you switched users"),
        // Nothing in sight would say any more that it goes on.
        (PutAway::WindowClosed, "when you closed the window"),
    ] {
        sound_is(&mut s.o, player_on());
        assert!(!s.says("Your shared sound"), "{away:?}: read and done with");
        s.goes(away);
        assert_eq!(s.catch_up(), OnlySound::Stopped(ShareStop::You), "{away:?}");
        assert!(s.says("Your shared sound stopped"), "{away:?}");
        assert!(s.says(why), "{away:?}");

        let starting = OnlySound::Starting(ProgramSound::new(7, "Player"));
        sound_is(&mut s.o, starting);
        s.goes(away);
        assert_eq!(s.catch_up(), OnlySound::Stopped(ShareStop::You), "{away:?}");

        // The call gets round to the press only after the lock.
        sound_is(&mut s.o, OnlySound::Off);
        s.open();
        s.o.press("enter");
        s.goes(away);
        assert_eq!(s.catch_up().of(), None, "{away:?}");
    }
}

#[gpui::test]
fn a_closed_window_ends_the_sound_and_leaves_the_screen_on(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Player"]);
    let screen = ShareTarget::Screen(1);
    (s.o).shell(|s, _, _| (s.client).pretend_sharing(screen, ShareStarted::default()));
    sound_is(&mut s.o, player_on());
    s.goes(PutAway::WindowClosed);
    assert_eq!(s.catch_up(), OnlySound::Stopped(ShareStop::You));
    let share = s.o.shell(|s, _, _| s.client.screen_share());
    assert_eq!(share, ScreenShare::On(screen));
}

#[gpui::test]
fn one_that_ended_by_itself_says_so_until_you_close_it(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Player"]);
    sound_is(&mut s.o, player_on());
    sound_is(&mut s.o, OnlySound::Stopped(ShareStop::SourceClosed));
    let closed = "You no longer share the sound of Player: it closed, or was updated meanwhile. Share it again if you like.";
    assert!(s.tree().has("Status", closed));
    s.o.tab_to("Close");
    s.o.press("enter");
    assert!(!s.tree().has("Status", closed));
}

#[gpui::test]
fn stop_everything_stops_it_too(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Player"]);
    assert!(!s.offered(Command::StopEverything));
    assert!(s.offered(Command::ShareOnlySound) && !s.offered(Command::ShareAnotherSound));
    sound_is(&mut s.o, player_on());
    assert!(s.offered(Command::StopEverything) && s.offered(Command::StopOnlySound));
    assert!(!s.offered(Command::ShareOnlySound) && s.offered(Command::ShareAnotherSound));
    s.o.press("cmd-.");
    s.o.press("ctrl-.");
    assert_eq!(s.catch_up(), OnlySound::Stopped(ShareStop::You));
}

#[gpui::test]
fn the_share_buttons_menu_has_it_where_your_role_may_share_and_speak(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Player"]);
    s.reach_the_share_button();
    s.o.press("shift-f10");
    let screen = "Share your screen…";
    assert_eq!(s.rows(), [screen, super::LABEL]);
    s.o.cx.simulate_keystrokes("down down enter");
    s.o.run_jobs();
    assert_eq!(s.listed().0, ["Player"]);
    s.o.press("escape");

    sound_is(&mut s.o, player_on());
    s.reach_the_share_button();
    s.o.press("shift-f10");
    let stop = "Stop sharing the sound of Player";
    assert_eq!(s.rows(), [screen, super::ANOTHER, stop]);
    s.o.press("end enter");
    assert_eq!(s.catch_up(), OnlySound::Stopped(ShareStop::You));

    for role in [ChannelUse::Share, ChannelUse::Speak] {
        s.o.shell(|s, _, _| {
            let (home, lounge) = (s.workspaces[0].id, s.channel.expect("the lounge"));
            s.client.pretend_access(home, lounge, not_for_you(role));
        });
        assert!(!s.offered(Command::ShareOnlySound), "{role:?}");
    }
}

#[gpui::test]
fn what_keeps_it_from_being_heard_is_on_the_sign_with_the_way_out(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Player"]);
    let on = |silenced, unheard| OnlySound::On {
        of: ProgramSound::new(7, "Player"),
        silenced,
        unheard,
    };
    sound_is(&mut s.o, on(false, Some(Unheard::OutputOff)));
    let off = "The others hear nothing now: this computer's sound is off.";
    assert!(s.tree().has("Status", off));
    sound_is(&mut s.o, on(false, Some(Unheard::OnlyByYou)));
    let heard = "Your Mac is muted, but others can still hear it.";
    assert!(s.tree().has("Status", heard));
    sound_is(&mut s.o, on(false, Some(Unheard::NothingComes)));
    assert!(s.tree().has("Status", "The others may hear nothing of it."));
    s.o.tab_to("More about what you share");
    s.o.press("enter");
    assert!(s.says(match cfg!(target_os = "windows") {
        true => "try another output in Windows' sound settings",
        false => "YAPP may not be allowed to record sound",
    }));
    let mut rows = vec!["Stop sharing the sound of Player"];
    if cfg!(target_os = "macos") {
        rows.insert(0, "Open System Settings…");
        assert_eq!(s.rows(), rows);
        s.o.cx.simulate_keystrokes("home enter");
        let opened = s.o.cx.opened_url();
        assert_eq!(opened.as_deref(), Some(SOUND_RECORDING_SETTINGS));
    } else {
        assert_eq!(s.rows(), rows);
    }
    sound_is(&mut s.o, player_on());
    assert!(!s.tree().has("Status", off));
}

/// The two begin and end each by itself, whatever your screen does.
#[gpui::test]
fn your_screen_and_a_sound_have_one_line_and_a_stop_each(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Player"]);
    s.o.shell(|s, _, _| {
        let started = ShareStarted {
            sound: Some(SoundOf::App(Some("Notes".into()))),
            ..ShareStarted::default()
        };
        (s.client).pretend_sharing(ShareTarget::Window(7), started);
        (s.your_share).picked(ShareTarget::Window(7), Some("Notes".into()));
    });
    sound_is(&mut s.o, player_on());
    let line = "Sharing “Notes” and the sound of Player in lounge";
    assert!(s.tree().has("Region", line));
    // The window's own sound would take its place, which its switch says.
    let switch = s.o.shell(|s, _, _| s.your_sound_switch());
    let note = switch.and_then(|switch| switch.note).expect("a switch");
    assert!(note.starts_with("Your sound is Player's now"), "{note}");
    s.o.tab_to("More about what you share");
    s.o.press("enter");
    s.o.cx.simulate_keystrokes("end enter");
    assert_eq!(s.catch_up(), OnlySound::Stopped(ShareStop::You));
    let share = s.o.shell(|s, _, _| s.client.screen_share());
    assert_eq!(share, ScreenShare::On(ShareTarget::Window(7)));
}

impl Sharer<'_> {
    /// The app's own share picker, on its tab for only sound, by keyboard alone.
    fn open_as_a_tab(&mut self) {
        self.o.shell(|s, window, cx| {
            s.press_share(ShareAction::OurPicker, window, cx);
        });
        self.o.run_jobs();
        self.o.tab_to("What to share");
        self.o.cx.simulate_keystrokes("end");
        self.o.run_jobs();
    }

    fn tabs(&mut self) -> Vec<(String, bool)> {
        let tree = self.tree();
        let tabs = tree.with_role("Tab").into_iter();
        tabs.map(|tab| (tab.label.clone().unwrap(), tab.selected == Some(true)))
            .collect()
    }
}

#[gpui::test]
fn the_share_picker_has_only_sound_as_a_tab_and_looks_once_you_go_to_it(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Films", "Player"]);
    s.o.shell(|s, window, cx| s.press_share(ShareAction::OurPicker, window, cx));
    s.o.run_jobs();
    let tab = |name: &str, chosen| (name.to_owned(), chosen);
    let at_first = [
        tab("Screens", true),
        tab("Windows", false),
        tab("Only sound", false),
    ];
    assert_eq!(s.tabs(), at_first);
    // What came since is there: nothing was looked for before.
    s.playing.lock().unwrap().push("Album");
    s.o.tab_to("What to share");
    s.o.cx.simulate_keystrokes("end");
    s.o.run_jobs();
    assert_eq!(s.tabs()[2], tab("Only sound", true));
    assert_eq!(s.listed().0, ["Films", "Player", "Album"]);
    assert!(s.says("goes to lounge, from all its windows and tabs"));
    let along = s.says("Programs it starts are heard too.");
    assert_eq!(along, cfg!(target_os = "windows"));
    assert!(s.tree().has("Dialog", "Share only sound"));

    // Arrows and Enter as in the dialog of its own, and the pick stays while you look elsewhere.
    s.o.cx.simulate_keystrokes("down");
    assert_eq!(s.listed().1.as_deref(), Some("Player"));
    s.o.cx.simulate_keystrokes("shift-tab home");
    assert_eq!(s.tabs(), at_first);
    s.o.cx.simulate_keystrokes("end down");
    assert_eq!(s.listed().1.as_deref(), Some("Album"));
    s.o.cx.simulate_keystrokes("up");
    s.o.press("enter");
    assert!(!s.o.shell(|s, _, _| s.modal_is(ModalKind::SharePicker)));
    let shared = s.catch_up();
    assert_eq!(
        shared.of().and_then(|of| of.name.as_deref()),
        Some("Player")
    );
}

#[gpui::test]
fn the_tabs_buttons_share_or_close_it(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Films", "Player"]);
    s.open_as_a_tab();
    s.o.tab_to("Cancel");
    s.o.press("enter");
    assert!(!s.o.shell(|s, _, _| s.modal_is(ModalKind::SharePicker)));
    assert_eq!(s.catch_up(), OnlySound::Off);
    s.open_as_a_tab();
    s.clicks("program-sound-1", 1);
    s.clicks("sound-picker-share", 1);
    let shared = s.catch_up();
    assert_eq!(
        shared.of().and_then(|of| of.name.as_deref()),
        Some("Player")
    );
}

#[gpui::test]
fn the_tab_goes_to_the_call_you_read_and_to_no_other(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Player"]);
    s.open_as_a_tab();
    s.moved(true);
    assert!(!s.o.shell(|s, _, _| s.modal_is(ModalKind::SharePicker)));
    assert_eq!(s.catch_up(), OnlySound::Off);
    s.open_as_a_tab();
    s.moved(false);
    s.o.press("enter");
    assert_eq!(s.catch_up(), OnlySound::Off);
}

#[gpui::test]
fn without_the_right_to_speak_the_share_picker_has_no_tab_for_only_sound(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Player"]);
    s.o.shell(|s, window, cx| {
        let (home, lounge) = (s.workspaces[0].id, s.channel.expect("the lounge"));
        (s.client).pretend_access(home, lounge, not_for_you(ChannelUse::Speak));
        s.press_share(ShareAction::OurPicker, window, cx);
    });
    s.o.run_jobs();
    let tabs: Vec<_> = s.tabs().into_iter().map(|(name, _)| name).collect();
    assert_eq!(tabs, ["Screens", "Windows"]);
}

/// A second share has no sound (issue #737), so its picker offers none.
#[gpui::test]
fn the_picker_for_a_second_share_has_no_tab_for_only_sound(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Player"]);
    s.o.shell(|s, window, cx| {
        let screen = ShareStarted::default();
        (s.client).pretend_sharing(ShareTarget::Screen(1), screen);
        s.client.pretend_server_lets_two_share(true);
        s.share_another(window, cx);
    });
    s.o.run_jobs();
    let is_ours = s.tree().has("Dialog", "Share another screen or window");
    assert!(is_ours || !cfg!(target_os = "windows"));
    if !is_ours {
        // The system's own picker, where there is one.
        return;
    }
    let tabs = ["Screens", "Windows"].map(str::to_owned);
    let names: Vec<String> = s.tabs().into_iter().map(|(name, _)| name).collect();
    assert_eq!(names, tabs);
}

/// A sound can't take a picture's place: who picked one would think their screen is gone while
/// others still see it.
#[gpui::test]
fn the_picker_for_switching_has_no_tab_for_only_sound(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Player"]);
    let names = |s: &mut Sharer<'_>| -> Vec<String> {
        s.tabs().into_iter().map(|(name, _)| name).collect()
    };
    // The same person has it when they start to share.
    s.open_as_a_tab();
    assert_eq!(names(&mut s), ["Screens", "Windows", "Only sound"]);
    s.o.press("escape");
    for now in [ShareTarget::Screen(1), ShareTarget::Window(7)] {
        s.o.shell(|s, window, cx| {
            s.client.pretend_sharing(now, ShareStarted::default());
            s.switch_share(ShareSlot::First, window, cx);
        });
        s.o.run_jobs();
        assert!(s.tree().has("Dialog", "Switch what you share"));
        assert_eq!(names(&mut s), ["Screens", "Windows"], "from {now:?}");
        s.o.press("escape");
    }
}

/// Every tab whole, and the buttons to press, in the smallest window there can be.
#[gpui::test]
fn the_tabs_and_the_buttons_are_in_the_narrowest_window(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Films", "Player"]);
    let window = size(px(crate::NARROWEST_WINDOW), px(400.0));
    s.o.cx.simulate_resize(window);
    s.open_as_a_tab();
    for what in ["share-tab-0", "share-tab-2", "program-sound-1"] {
        let at = s.o.cx.debug_bounds(what).expect(what);
        assert!(
            at.left() >= px(0.0) && at.right() <= window.width,
            "{what}: {at:?}"
        );
    }
}

#[gpui::test]
fn that_it_couldnt_be_listed_is_said_at_once(cx: &mut TestAppContext) {
    let mut s = sharer(cx, &["Player"]);
    s.open();
    s.o.shell(|s, _, cx| {
        let picker = s.modal_view::<super::SoundPickerDialog>(ModalKind::SoundPicker);
        picker
            .expect("open")
            .update(cx, |p, cx| p.pretend_failed("denied", cx));
    });
    let why = "Couldn't list what plays: denied";
    let tree = s.tree();
    assert!(
        tree.said().contains(&("Assertive", why)),
        "{:?}",
        tree.said()
    );
}
