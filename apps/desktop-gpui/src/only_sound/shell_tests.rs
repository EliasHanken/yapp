//! Sharing only the sound of a program, inside the shell: picking one, the sign, and all that
//! ends it.

use std::sync::{Arc, Mutex};

use gpui::TestAppContext;
use yapp_client_core::ClientEvent;
use yapp_client_core::call::{
    CallState, OnlySound, PretendCall, ProgramSound, ScreenShare, ShareStarted, ShareStop,
    ShareTarget, SoundOf, Unheard, YourCamera,
};
use yapp_domain::ChannelUse;
use yapp_protocol::company::VoiceCompanyDto;
use yapp_protocol::http::VoiceStateDto;

use super::{OLD_SERVER, SOUND_RECORDING_SETTINGS};
use crate::a11y_tree::{A11yTree, tree};
use crate::call_controls::shell_tests::{focused, in_call, to_the_bar};
use crate::camera_view::shell_tests::OneCamera;
use crate::lifecycle::PutAway;
use crate::palette::Command;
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
    assert_eq!(s.says("Safari"), cfg!(target_os = "macos"));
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
    let ida = person("Ida");
    let client = s.o.shell(|s, _, _| s.client.clone());
    (s.o.rt.block_on(client.pretend_people(vec![ida.clone()]))).expect("kept");
    s.o.shell(|s, _, cx| {
        let lounge = s.channel.expect("the lounge");
        let you = s.client.voice_in(lounge)[0];
        let theirs = VoiceStateDto {
            user_id: ida.id,
            ..you
        };
        s.client.pretend_in_voice(lounge, vec![you, theirs]);
        s.client.pretend_company(VoiceCompanyDto {
            silent: vec![ida.id],
            ..VoiceCompanyDto::none(lounge)
        });
        cx.notify();
    });
    assert!(s.says("Ida's app is too old to say if they listen. They may hear it."));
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
    sound_is(&mut s.o, player_on());
    s.goes(PutAway::WindowClosed);
    assert_eq!(s.catch_up(), player_on(), "you may still listen yourself");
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
    assert_eq!(s.rows(), [super::LABEL]);
    s.o.cx.simulate_keystrokes("down enter");
    s.o.run_jobs();
    assert_eq!(s.listed().0, ["Player"]);
    s.o.press("escape");

    sound_is(&mut s.o, player_on());
    s.reach_the_share_button();
    s.o.press("shift-f10");
    assert_eq!(s.rows(), [super::ANOTHER, super::STOP]);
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
    let off = "The others hear nothing: this computer's sound is off.";
    assert!(s.tree().has("Status", off));
    sound_is(&mut s.o, on(false, Some(Unheard::NothingComes)));
    assert!(s.tree().has("Status", "The others may hear nothing of it."));
    s.o.tab_to("About what you share");
    s.o.press("enter");
    assert!(s.says("YAPP may not be allowed to record sound"));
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
        s.your_share.title = Some("Notes".into());
    });
    sound_is(&mut s.o, player_on());
    let line = "Sharing “Notes” and the sound of Player in lounge";
    assert!(s.tree().has("Region", line));
    // The window's own sound would take its place, which its switch says.
    let switch = s.o.shell(|s, _, _| s.your_sound_switch());
    let note = switch.and_then(|switch| switch.note).expect("a switch");
    assert!(note.starts_with("Your sound is Player's now"), "{note}");
    s.o.tab_to("About what you share");
    s.o.press("enter");
    s.o.cx.simulate_keystrokes("end enter");
    assert_eq!(s.catch_up(), OnlySound::Stopped(ShareStop::You));
    let share = s.o.shell(|s, _, _| s.client.screen_share());
    assert_eq!(share, ScreenShare::On(ShareTarget::Window(7)));
}
