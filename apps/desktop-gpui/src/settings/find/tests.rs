use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{Global, Modifiers, TestAppContext, VisualTestContext, px};
use yapp_client_core::call::{
    AudioDevice, AudioDeviceId, AudioDeviceLists, BoxFuture, CallControls, CallEngine, CallError,
    CallEvents, Connected, DeviceConnection, DeviceSelection, MediaPass, NoiseSuppression,
    PersonVolumes, SharePicking, ShareSupport,
};
use yapp_protocol::http::MediaEngine;

use super::super::tests::{ALL_TABS, everything_on, panel, server_has};
use super::*;
use crate::a11y_tree;
use crate::paged::Paged as _;
use crate::paged::find::testing::{Drawn, unlisted};
use crate::paged::find::{MAX_FOUND, Sought, matching};
use crate::reach_tests::press;
use crate::settings::SettingsPanel;

/// Not settings: what a page says of itself, or what only a developer's build has.
const NOT_SETTINGS: [&str; 3] = ["Crash now (dev)", "On this device", "Video"];

/// This fails when a setting is added to a page without being listed in
/// [`settings_on`], or is listed and not marked with [`Findable::findable`].
#[gpui::test]
fn every_setting_can_be_found(cx: &mut TestAppContext) {
    let (view, cx, rt, client) = panel(cx, SettingsTab::Profile);
    // Whether to stay by the clock and to start with Windows is only offered where YAPP can.
    cx.update(|_, cx| {
        crate::staying::tests::pretend(cx);
        crate::startup::tests::pretend(cx);
    });
    let mut wrong = Vec::new();
    for tab in ALL_TABS {
        cx.update(|_, cx| {
            cx.set_global(Drawn::default());
            view.update(cx, |p, cx| {
                p.select_tab(tab, cx);
                p.voice.show_advanced();
            })
        });
        everything_on(&view, cx, &rt, &client);
        let listed: Vec<&str> = settings_on(tab).iter().map(|s| s.0).collect();
        for node in unlisted(&a11y_tree::tree(cx), &listed, &NOT_SETTINGS) {
            wrong.push(format!("{tab:?}: {node} is not in settings_on"));
        }
        let drawn = cx.update(|_, cx| cx.global::<Drawn>().0.clone());
        for name in listed.into_iter().chain([tab.label()]) {
            if !drawn.contains(name) {
                wrong.push(format!("{tab:?}: {name} is not marked findable"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// An engine that has a camera or not, and can leave YAPP out of a screen or not, as it's
/// told.
#[derive(Debug, Clone, Default)]
struct MaybeEngine {
    camera: Arc<AtomicBool>,
    leaves_app_out: Arc<AtomicBool>,
    chip: Arc<AtomicBool>,
}

impl Global for MaybeEngine {}

impl CallEngine for MaybeEngine {
    fn kind(&self) -> MediaEngine {
        MediaEngine::LiveKit
    }

    fn audio_devices(&self) -> BoxFuture<'_, Result<AudioDeviceLists, CallError>> {
        Box::pin(async { Ok(AudioDeviceLists::default()) })
    }

    fn has_camera(&self) -> bool {
        self.camera.load(Ordering::Relaxed)
    }

    fn share_support(&self) -> ShareSupport {
        ShareSupport {
            picking: SharePicking::List,
            system_audio: false,
            picker_closes: true,
            leaves_app_out: self.leaves_app_out.load(Ordering::Relaxed),
        }
    }

    fn can_share_on_chip(&self) -> bool {
        self.chip.load(Ordering::Relaxed)
    }

    fn connect(
        &self,
        _: MediaPass,
        _: CallControls,
        _: PersonVolumes,
        _: DeviceSelection,
        _: CallEvents,
    ) -> BoxFuture<'_, Result<Connected, CallError>> {
        Box::pin(async { Err(CallError::Camera("no calls here".into())) })
    }
}

/// What a server or this computer may lack, and so its settings.
#[derive(Clone, Copy, Debug)]
pub(in crate::settings) struct Has {
    pub friends: bool,
    pub direct_calls: bool,
    pub asides: bool,
    pub game_programs: bool,
    pub dm_requests: bool,
    pub two_factor: bool,
    pub passkeys: bool,
    pub keys: bool,
    pub profile_extras: bool,
    pub devices: bool,
    pub camera: bool,
    pub capture: bool,
    pub soundboard: bool,
    pub room_bell: bool,
    pub leaves_app_out: bool,
    pub chip: bool,
}

impl Has {
    pub const ALL: Has = Has {
        friends: true,
        direct_calls: true,
        asides: true,
        game_programs: true,
        dm_requests: true,
        two_factor: true,
        passkeys: true,
        keys: true,
        profile_extras: true,
        devices: true,
        camera: true,
        capture: true,
        soundboard: true,
        room_bell: true,
        leaves_app_out: true,
        chip: true,
    };
    const NONE: Has = Has {
        friends: false,
        direct_calls: false,
        asides: false,
        game_programs: false,
        dm_requests: false,
        two_factor: false,
        passkeys: false,
        keys: false,
        profile_extras: false,
        devices: false,
        camera: false,
        capture: false,
        soundboard: false,
        room_bell: false,
        leaves_app_out: false,
        chip: false,
    };

    /// A microphone and speakers, as an engine would list them.
    pub fn devices(self) -> AudioDeviceLists {
        if !self.devices {
            return AudioDeviceLists::default();
        }
        let device = |name: &str| AudioDevice {
            id: AudioDeviceId::new(name),
            name: name.to_owned(),
            is_default: true,
            connection: DeviceConnection::Other,
        };
        AudioDeviceLists {
            inputs: vec![device("Test microphone")],
            outputs: vec![device("Test speakers")],
        }
    }

    /// A camera, or none, and whether YAPP can be left out of a share, as an engine would
    /// say. The engine is set once and asks again.
    pub fn pretend_engine(self, client: &ClientHandle, cx: &mut VisualTestContext) {
        let engine = cx.update(|_, cx| cx.default_global::<MaybeEngine>().clone());
        engine.camera.store(self.camera, Ordering::Relaxed);
        (engine.leaves_app_out).store(self.leaves_app_out, Ordering::Relaxed);
        engine.chip.store(self.chip, Ordering::Relaxed);
        client.pretend_engine(Arc::new(engine));
    }

    /// Each of them missing by itself, then all, then none.
    fn each_way() -> [Has; 17] {
        let all = Has::ALL;
        [
            Has {
                asides: false,
                ..all
            },
            Has {
                game_programs: false,
                ..all
            },
            Has {
                friends: false,
                ..all
            },
            Has {
                direct_calls: false,
                ..all
            },
            Has {
                dm_requests: false,
                ..all
            },
            Has {
                two_factor: false,
                ..all
            },
            Has {
                passkeys: false,
                ..all
            },
            Has {
                profile_extras: false,
                ..all
            },
            Has {
                devices: false,
                ..all
            },
            Has {
                camera: false,
                ..all
            },
            Has {
                capture: false,
                ..all
            },
            Has {
                soundboard: false,
                ..all
            },
            Has {
                room_bell: false,
                ..all
            },
            Has {
                leaves_app_out: false,
                ..all
            },
            Has { chip: false, ..all },
            Has::NONE,
            all,
        ]
    }
}

/// What typing a setting's name offers is what its page draws, whatever the server and
/// this computer have.
#[gpui::test]
fn only_settings_that_are_there_are_offered(cx: &mut TestAppContext) {
    let (view, cx, rt, client) = panel(cx, SettingsTab::About);
    let mut wrong = Vec::new();
    for has in Has::each_way() {
        for tab in ALL_TABS {
            server_has(&view, cx, &rt, &client, has);
            cx.update(|_, cx| {
                cx.set_global(Drawn::default());
                view.update(cx, |p, cx| {
                    p.select_tab(tab, cx);
                    p.voice.show_advanced();
                })
            });
            server_has(&view, cx, &rt, &client, has);
            cx.run_until_parked();
            let drawn = cx.update(|_, cx| cx.global::<Drawn>().0.clone());
            for &(name, _) in settings_on(tab) {
                let offered = cx.update(|_, cx| {
                    view.update(cx, |p, cx| {
                        p.frame
                            .finder
                            .input
                            .update(cx, |i, cx| i.set_text(name, cx));
                        let offered = match p.pages(cx).contains(&tab) {
                            true => crate::paged::matches(p, cx).contains(&Found { tab, name }),
                            // Video isn't in a test's menu: no real camera there.
                            false => offered(&p.client, tab, name, cx),
                        };
                        p.frame.finder.input.update(cx, |i, cx| i.set_text("", cx));
                        offered
                    })
                });
                if offered != drawn.contains(name) {
                    wrong.push(format!("{name}: offered {offered}, with {has:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[gpui::test]
fn a_setting_left_out_of_the_list_is_noticed(cx: &mut TestAppContext) {
    let (_view, cx, _rt, _client) = panel(cx, SettingsTab::Messages);
    let left_out = unlisted(&a11y_tree::tree(cx), &[], &NOT_SETTINGS);
    assert_eq!(left_out, ["RadioGroup Some(\"Undo Send\")"]);
}

fn found(query: &str) -> Vec<Found> {
    matching(query, &ALL_TABS, |_, _| true)
}

#[test]
fn a_setting_is_found_by_the_words_people_use() {
    use SettingsTab::*;
    for (query, tab, name) in [
        ("undo send", Messages, "Undo Send"),
        ("unsend", Messages, "Undo Send"),
        ("dark mode", Appearance, "Theme"),
        ("autoplay", Appearance, "Tone"),
        ("ptt", Voice, "Mode"),
        ("push to talk", Voice, "Mode"),
        ("2fa", Account, "Two-step sign-in"),
        ("mic", Voice, "Microphone"),
        ("leave alone", Voice, LEAVE_WHEN_ALONE),
        ("empty room", Voice, LEAVE_WHEN_ALONE),
        ("hang up", Voice, LEAVE_WHEN_ALONE),
        ("background noise", Voice, "Noise suppression"),
        ("ringtone", Sounds, "Calls"),
        ("turn off memes", Sounds, SOUNDBOARD),
        ("who can dm", Privacy, "Who can message me"),
        ("ip address", Privacy, "Who can connect to me directly"),
        ("forget me", Privacy, "Games that know you"),
        ("log out", Devices, "Signed-in devices"),
        ("nickname", Profile, "Your card"),
        ("blur", Video, "Effect"),
        ("mirror", Video, "Camera"),
        ("screenshot", Sharing, QUICK_CAPTURE),
        ("hide yapp", Sharing, HIDE_YAPP),
        ("confidential", Sharing, HIDE_YAPP),
        ("update", About, "Updates"),
        ("new version", About, "Updates"),
        ("restart", About, "Updates"),
        ("tell me when", Notifications, ROOM_BELLS),
        ("bell", Notifications, ROOM_BELLS),
        ("screen reader", Notifications, SAY_MESSAGES),
        ("narrator", Notifications, SAY_MESSAGES),
        ("read aloud", Notifications, SAY_MESSAGES),
        ("version", About, "Version"),
        ("license", About, "Licences"),
        ("open source", About, "Licences"),
        ("about", About, "About and updates"),
    ] {
        let first = found(query).first().copied();
        assert_eq!(first, Some(Found { tab, name }), "{query}");
    }
}

#[test]
fn a_name_comes_before_other_words_and_nothing_typed_finds_nothing() {
    let names: Vec<_> = found("server").iter().map(|f| f.name).collect();
    assert_eq!(names[..2], ["Server", "Server version"]);
    assert!(found("  ").is_empty());
    assert!(found("server banana").is_empty());
    assert!(found("e").len() <= MAX_FOUND);
}

#[test]
fn only_pages_you_have_are_searched() {
    let tabs = [SettingsTab::Voice, SettingsTab::About];
    assert!(matching("undo", &tabs, |_, _| true).is_empty());
    assert!(!found("undo").is_empty());
}

#[test]
fn a_page_itself_isnt_said_to_be_on_a_page() {
    let page = |query: &str| found(query)[0].page();
    assert_eq!(page("sounds"), None);
    assert_eq!(page("undo"), Some("Messages"));
}

fn type_in(view: &gpui::Entity<SettingsPanel>, cx: &mut VisualTestContext, text: &str) {
    cx.update(|window, cx| {
        let input = view.read(cx).frame.finder.input.clone();
        window.focus(&gpui::Focusable::focus_handle(&input, cx), cx);
    });
    cx.simulate_input(text);
    cx.run_until_parked();
}

fn listed(cx: &mut VisualTestContext) -> Vec<String> {
    let tree = a11y_tree::tree(cx);
    let options = tree.nodes.iter().filter(|n| n.role == "ListBoxOption");
    options.filter_map(|n| n.label.clone()).collect()
}

fn tab_of(view: &gpui::Entity<SettingsPanel>, cx: &mut VisualTestContext) -> SettingsTab {
    cx.update(|_, cx| view.read(cx).frame.tab)
}

fn is_marked(name: &str, cx: &mut VisualTestContext) -> bool {
    cx.update(|_, cx| marked(name, cx))
}

#[gpui::test]
fn typing_lists_what_is_found_and_enter_shows_it_marked_for_a_moment(cx: &mut TestAppContext) {
    let (view, cx, rt, client) = panel(cx, SettingsTab::About);
    everything_on(&view, cx, &rt, &client);
    type_in(&view, cx, "loud");
    assert_eq!(
        listed(cx),
        ["Make everyone equally loud, in Voice", "Volume, in Sounds"]
    );
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert_eq!(tab_of(&view, cx), SettingsTab::Sounds);
    assert!(is_marked("Volume", cx));
    assert!(listed(cx).is_empty(), "the menu is back");
    cx.executor().advance_clock(MARKED_FOR);
    cx.run_until_parked();
    assert!(!is_marked("Volume", cx));
}

#[gpui::test]
fn chosen_again_it_is_marked_as_long_again(cx: &mut TestAppContext) {
    let (view, cx, _rt, _client) = panel(cx, SettingsTab::About);
    for _ in 0..2 {
        type_in(&view, cx, "volume");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.executor().advance_clock(MARKED_FOR * 3 / 4);
        cx.run_until_parked();
        assert!(is_marked("Volume", cx));
    }
    cx.executor().advance_clock(MARKED_FOR);
    cx.run_until_parked();
    assert!(!is_marked("Volume", cx));
}

#[gpui::test]
fn a_setting_further_down_is_brought_into_view(cx: &mut TestAppContext) {
    let (view, cx, rt, client) = panel(cx, SettingsTab::About);
    everything_on(&view, cx, &rt, &client);
    type_in(&view, cx, "delete account");
    let row = cx.debug_bounds("settings-found-0").expect("found").center();
    cx.simulate_click(row, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(tab_of(&view, cx), SettingsTab::Account);
    assert!(is_marked("Delete account", cx));
    let page = cx.update(|_, cx| view.read(cx).frame.scroll.clone());
    assert!(page.offset().y < px(0.0), "it scrolled there");
}

#[gpui::test]
fn a_setting_under_advanced_opens_it(cx: &mut TestAppContext) {
    let (view, cx, _rt, _client) = panel(cx, SettingsTab::About);
    type_in(&view, cx, "sensitivity");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(is_marked(SENSITIVITY, cx));
}

/// What has the keys, as a screen reader says it.
fn keys_on(cx: &mut VisualTestContext) -> Option<String> {
    let tree = a11y_tree::tree(cx);
    let node = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref())?;
    node.label.clone()
}

/// The keys start on the option that's chosen, on a switch, or on a list.
#[gpui::test]
fn what_was_found_has_the_keys(cx: &mut TestAppContext) {
    let (view, cx, rt, client) = panel(cx, SettingsTab::About);
    everything_on(&view, cx, &rt, &client);
    client.set_noise_suppression(NoiseSuppression::Strong);
    for (typed, on) in [
        ("sensitivity", "Automatic"),
        ("noise suppression", "Strong"),
        ("play sounds", "Play sounds: "),
        ("theme", "System"),
        ("microphone", "Microphone"),
    ] {
        type_in(&view, cx, typed);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let keys = keys_on(cx).unwrap_or_default();
        assert!(keys.starts_with(on), "{typed}: the keys are on {keys:?}");
    }
    type_in(&view, cx, "sensitivity");
    let row = cx.debug_bounds("settings-found-0").expect("found").center();
    cx.simulate_click(row, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(keys_on(cx).as_deref(), Some("Automatic"), "by a click too");
}

/// A setting with only a button: Tab goes to it, and Enter at once does nothing.
#[gpui::test]
fn from_a_found_setting_without_a_choice_tab_goes_on(cx: &mut TestAppContext) {
    let (view, cx, rt, client) = panel(cx, SettingsTab::About);
    everything_on(&view, cx, &rt, &client);
    type_in(&view, cx, "delete account");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(!keys_on(cx).unwrap_or_default().starts_with("Delete"));
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    let keys = keys_on(cx).unwrap_or_default();
    assert!(keys.starts_with("Delete"), "the keys are on {keys:?}");
}

/// Whose bell is turned off by what has the keys.
fn bell_with_keys(cx: &mut VisualTestContext) -> Option<String> {
    let label = keys_on(cx)?;
    let room = label.strip_prefix("Turn off the bell on ")?;
    Some(room.to_owned())
}

#[gpui::test]
fn a_found_bell_is_turned_off_by_tab_and_space_and_the_keys_stay(cx: &mut TestAppContext) {
    let (view, cx, rt, client) = panel(cx, SettingsTab::About);
    everything_on(&view, cx, &rt, &client);
    cx.update(|_, cx| crate::staying::tests::pretend(cx));
    let studio = client.workspaces().unwrap()[0].channels[1].id;
    client.set_room_bell(studio, true).unwrap();
    type_in(&view, cx, "bell");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(is_marked(ROOM_BELLS, cx));
    press(cx, "tab");
    assert_eq!(bell_with_keys(cx).as_deref(), Some("hangout, Home"));
    press(cx, "space");
    assert_eq!(client.room_bells(), [studio].into());
    press(cx, "tab");
    assert_eq!(bell_with_keys(cx).as_deref(), Some("studio, Home"));
    press(cx, "space");
    assert!(client.room_bells().is_empty());
    // The card is gone: Tab goes to what comes after it, and back to what came before.
    press(cx, "tab");
    let keys = keys_on(cx).unwrap_or_default();
    assert!(keys.starts_with(STAYS), "the keys are on {keys:?}");
    press(cx, "shift-tab");
    let keys = keys_on(cx).unwrap_or_default();
    assert!(keys.starts_with("Calls"), "the keys are on {keys:?}");
}

#[gpui::test]
fn keys_moved_meanwhile_stay_where_they_were_put(cx: &mut TestAppContext) {
    let (view, cx, _rt, _client) = panel(cx, SettingsTab::About);
    type_in(&view, cx, "");
    let before = keys_on(cx);
    let found = Found::on(SettingsTab::Voice, SENSITIVITY);
    view.update(cx, |p, cx| p.show_found(found, cx));
    cx.run_until_parked();
    assert!(is_marked(SENSITIVITY, cx));
    assert_eq!(keys_on(cx), before);
}

#[gpui::test]
fn escape_drops_whats_typed_and_a_miss_says_so(cx: &mut TestAppContext) {
    let (view, cx, _rt, _client) = panel(cx, SettingsTab::About);
    type_in(&view, cx, "banana");
    let none = a11y_tree::tree(cx)
        .labelled("No setting by that name.")
        .role
        .clone();
    assert_eq!(none, "Status");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    let typed = cx.update(|_, cx| view.read(cx).frame.finder.input.read(cx).text().to_owned());
    assert_eq!(typed, "");
}

#[gpui::test]
fn going_to_another_page_yourself_ends_the_search(cx: &mut TestAppContext) {
    let (view, cx, _rt, _client) = panel(cx, SettingsTab::About);
    type_in(&view, cx, "undo send");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(is_marked("Undo Send", cx));
    cx.update(|_, cx| view.update(cx, |p, cx| p.go_to(SettingsTab::Sounds, cx)));
    cx.run_until_parked();
    assert!(cx.update(|_, cx| cx.try_global::<Sought>().is_none()));
}

#[gpui::test]
fn keeping_the_call_in_view_is_on_and_a_press_turns_it_off(cx: &mut TestAppContext) {
    let (view, cx, _rt, client) = panel(cx, SettingsTab::About);
    assert!(client.keeps_call_in_view(), "nothing kept yet");
    // Found by other words too, and brought into view.
    type_in(&view, cx, "picture corner");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(is_marked(KEEP_CALL_IN_VIEW, cx));
    let row = cx.debug_bounds("voice-keep-call-in-view");
    let row = row.expect("the row").center();
    cx.simulate_click(row, gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(!client.keeps_call_in_view());
}

#[gpui::test]
fn leaving_when_alone_is_on_unless_turned_off(cx: &mut TestAppContext) {
    let (_view, cx, rt, client) = panel(cx, SettingsTab::Voice);
    let shown = |cx: &mut VisualTestContext| {
        let tree = a11y_tree::tree(cx);
        let mut rows = tree.with_role("CheckBox").into_iter();
        let named = |n: &&crate::a11y_tree::A11yNode| {
            (n.label.as_deref()).is_some_and(|l| l.starts_with(LEAVE_WHEN_ALONE))
        };
        rows.find(named).and_then(|n| n.toggled.clone())
    };
    assert_eq!(shown(cx).as_deref(), Some("True"), "nothing kept yet");
    // As kept by a run before this one.
    rt.block_on(client.set_leaves_when_alone(false))
        .expect("kept");
    cx.refresh().expect("drawn again");
    cx.run_until_parked();
    assert_eq!(shown(cx).as_deref(), Some("False"));
}
