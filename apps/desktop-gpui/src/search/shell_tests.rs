//! ⌘K over the whole app: where you were, what fits now, and every action by the words
//! people use for it.

use std::sync::Arc;

use gpui::TestAppContext;
use yapp_client_core::Appearance;
use yapp_client_core::call::{PretendCall, YourCamera};
#[cfg(unix)]
use yapp_client_core::call::{ShareStarted, ShareTarget, YourTerminal};
use yapp_domain::{ChannelId, Role};
use yapp_protocol::http::VoiceStateDto;

use crate::a11y_tree::{self, A11yNode};
#[cfg(unix)]
use crate::call_controls::shell_tests::terminal_is;
use crate::call_controls::shell_tests::{in_call, seated};
use crate::camera_view::shell_tests::OneCamera;
use crate::shell::ModalKind;
use crate::shell_fixture::{Opened, message, open, person, seq, workspace};

/// Your workspace Home, with #general, #plans and #random; "dark mode" was talked about.
fn home(cx: &mut TestAppContext) -> (Opened<'_>, [ChannelId; 3]) {
    let mut home = workspace("Home", Role::Owner, &["general", "plans", "random"]);
    home.channels[0].latest_seq = seq(1);
    let ids = [0, 1, 2].map(|i| home.channels[i].id);
    let said = message(ids[0], 1, &person("Ann"), "The dark theme is nice");
    (open(cx, vec![home], vec![said]), ids)
}

/// The rows of the open list, in order.
fn rows(o: &mut Opened<'_>) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let lists = ["Results", "Actions"].map(|name| {
        let list = |n: &&A11yNode| n.role.starts_with("List") && n.label.as_deref() == Some(name);
        tree.nodes.iter().find(list)
    });
    let rows = lists
        .into_iter()
        .flatten()
        .flat_map(|l| tree.children_of(l));
    rows.filter_map(|n| n.label.clone()).collect()
}

fn find(o: &mut Opened<'_>, words: &str) -> Vec<String> {
    o.cx.simulate_keystrokes("cmd-k");
    o.cx.simulate_input(words);
    let found = rows(o);
    o.cx.simulate_keystrokes("escape");
    found
}

fn at(rows: &[String], what: &str) -> Option<usize> {
    rows.iter().position(|r| r.starts_with(what))
}

#[gpui::test]
fn before_you_type_it_shows_where_you_were_last_first(cx: &mut TestAppContext) {
    let (mut o, [general, plans, random]) = home(cx);
    for channel in [plans, random, general] {
        o.shell(|s, _, cx| s.select_channel(channel, cx));
    }
    o.cx.simulate_keystrokes("cmd-k");
    let shown = rows(&mut o);
    assert!(shown[0].contains("random"), "{shown:?}");
    assert!(shown[1].contains("plans"), "{shown:?}");
    assert!(
        !shown.iter().any(|r| r.contains("general")),
        "you're there: {shown:?}"
    );
    assert!(at(&shown, "New conversation").is_some(), "{shown:?}");
    o.cx.simulate_keystrokes("enter");
    assert_eq!(
        o.shell(|s, _, _| s.channel),
        Some(random),
        "Enter goes back"
    );
}

#[gpui::test]
fn in_a_call_leaving_it_is_at_hand_but_never_the_first_row(cx: &mut TestAppContext) {
    let (mut o, [general, plans, _]) = home(cx);
    o.shell(|s, _, cx| {
        s.select_channel(plans, cx);
        s.select_channel(general, cx);
        let you = VoiceStateDto {
            user_id: s.client.user_id(),
            channel_id: plans,
            self_mute: false,
            self_deaf: false,
            sharing: None,
            camera: false,
            muted_by_staff: false,
            terminal: None,
            aside: None,
            second_share: None,
            asking: None,
        };
        s.client.pretend_in_voice(plans, vec![you]);
    });
    o.cx.simulate_keystrokes("cmd-k");
    let shown = rows(&mut o);
    assert!(
        at(&shown, "Leave voice").is_some_and(|i| i > 0),
        "{shown:?}"
    );
}

#[gpui::test]
fn the_words_people_use_find_what_they_mean(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    o.shell(|s, _, _| s.client.pretend_server_has(true, true));
    for (words, action) in [
        ("dark", "Theme: dark"),
        ("night", "Theme: dark"),
        ("invite", "Invite people"),
        ("status", "Status: online"),
        ("away", "Status: idle"),
        ("busy", "Status: do not disturb"),
        ("friend", "Friends"),
        ("log out", "Sign out"),
        ("poll", "Create poll"),
        ("changelog", "What's new"),
    ] {
        let found = find(&mut o, words);
        assert!(at(&found, action).is_some(), "{words}: {found:?}");
    }
}

/// An action's list doesn't wait under twenty messages, nor move as the server's come in.
#[gpui::test]
fn what_you_can_do_comes_before_what_was_said(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    let found = find(&mut o, "dark");
    let (action, said) = (at(&found, "Theme: dark"), at(&found, "Ann"));
    assert!(action.is_some() && said.is_some(), "{found:?}");
    assert!(action < said, "{found:?}");
}

#[gpui::test]
fn the_theme_changes_from_either_list(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    let chosen = |o: &mut Opened<'_>| o.cx.update(|_, cx| crate::appearance::chosen(cx));
    o.cx.simulate_keystrokes("cmd-k");
    o.cx.simulate_input("theme dark");
    o.cx.simulate_keystrokes("enter");
    assert_eq!(chosen(&mut o), Appearance::Dark);
    o.cx.simulate_keystrokes("cmd-shift-j");
    o.cx.simulate_input("light");
    assert!(at(&rows(&mut o), "Theme: light").is_some());
    o.cx.simulate_keystrokes("enter");
    assert_eq!(chosen(&mut o), Appearance::Light);
}

/// ⇧⌘J is the same list, starting at the composer's part.
#[gpui::test]
fn the_composers_list_goes_on_with_the_rest_of_the_app(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    o.cx.simulate_keystrokes("cmd-shift-j");
    let shown = rows(&mut o);
    let (own, rest) = (at(&shown, "Create poll"), at(&shown, "Open settings"));
    assert!(own.is_some() && rest.is_some(), "{shown:?}");
    assert!(own < rest, "{shown:?}");
}

#[gpui::test]
fn a_composers_action_runs_from_the_app_wide_list(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    o.cx.simulate_keystrokes("cmd-k");
    o.cx.simulate_input("create poll");
    o.cx.simulate_keystrokes("enter");
    assert!(!o.shell(|s, _, _| s.modal_is(ModalKind::Search)));
    let form = o.shell(|s, _, _| s.composer.model().form().is_some());
    assert!(form, "the poll's form is open");
}

/// You in a call with your camera on, and what stands in for the call.
fn on_camera(cx: &mut TestAppContext) -> (Opened<'_>, PretendCall) {
    let mut o = in_call(cx, YourCamera::On);
    let call =
        (o.shell(|s, _, _| s.client.clone())).pretend_engine(Arc::new(OneCamera::that_shares()));
    (o, call)
}

/// Do what the call was asked, until your camera is off.
fn camera_goes_off(o: &mut Opened<'_>, call: &mut PretendCall) -> bool {
    let off = o.until(|s| {
        call.catch_up();
        s.client.camera() != YourCamera::On
    });
    o.shell(|_, _, cx| cx.notify());
    o.cx.run_until_parked();
    off
}

#[gpui::test]
fn stop_typed_in_a_call_stops_your_camera_and_nothing_else(cx: &mut TestAppContext) {
    let (mut o, mut call) = on_camera(cx);
    seated(&mut o, true, false);
    let client = o.shell(|s, _, _| s.client.clone());
    let before = (client.voice_choice(), client.my_voice_channel());
    o.cx.simulate_keystrokes("cmd-k");
    o.cx.simulate_input("stop");
    let shown = rows(&mut o);
    assert!(
        at(&shown, "Turn off your camera, On").is_some(),
        "{shown:?}"
    );
    assert_eq!(at(&shown, "Stop everything"), Some(0), "{shown:?}");
    o.cx.simulate_keystrokes("enter");
    assert!(camera_goes_off(&mut o, &mut call));
    assert_eq!((client.voice_choice(), client.my_voice_channel()), before);
}

#[gpui::test]
fn the_call_folds_from_the_search(cx: &mut TestAppContext) {
    let (mut o, _call) = on_camera(cx);
    o.cx.simulate_keystrokes("cmd-k");
    o.cx.simulate_input("fold the call");
    let shown = rows(&mut o);
    assert_eq!(at(&shown, "Fold the call away"), Some(0), "{shown:?}");
    o.cx.simulate_keystrokes("enter");
    assert!(o.shell(|s, _, _| s.stage_folded.is_some() && s.stage_folded == s.channel));
}

#[cfg(unix)]
#[gpui::test]
fn a_terminal_is_stopped_from_the_search(cx: &mut TestAppContext) {
    let (mut o, _call) = on_camera(cx);
    let mut answers = o.shell(|s, _, _| s.client.pretend_answers());
    terminal_is(&mut o, YourTerminal::On { watchers: vec![] });
    o.cx.simulate_keystrokes("cmd-k");
    o.cx.simulate_input("stop sharing");
    let shown = rows(&mut o);
    assert_eq!(
        at(&shown, "Stop sharing your terminal, On"),
        Some(0),
        "{shown:?}"
    );
    o.cx.simulate_keystrokes("enter");
    assert_eq!(answers.next_answer(), Some(false), "it's told to stop");
}

#[cfg(unix)]
#[gpui::test]
fn everything_you_send_can_be_stopped_from_the_search(cx: &mut TestAppContext) {
    let (mut o, _call) = on_camera(cx);
    terminal_is(&mut o, YourTerminal::On { watchers: vec![] });
    let client = o.shell(|s, _, _| s.client.clone());
    client.pretend_sharing(ShareTarget::Screen(1), ShareStarted::default());
    let shown = find(&mut o, "your");
    for stops in [
        "Turn off your camera",
        "Stop sharing your screen",
        "Stop sharing your terminal",
    ] {
        assert!(at(&shown, stops).is_some(), "{stops}: {shown:?}");
    }
    let shown = find(&mut o, "you");
    assert!(at(&shown, "Stop everything").is_some(), "{shown:?}");
}

#[cfg(unix)]
#[gpui::test]
fn what_ends_while_the_search_is_open_leaves_it_and_the_choice_stays(cx: &mut TestAppContext) {
    let (mut o, mut call) = on_camera(cx);
    let client = o.shell(|s, _, _| s.client.clone());
    let mut answers = client.pretend_answers();
    terminal_is(&mut o, YourTerminal::On { watchers: vec![] });
    o.cx.simulate_keystrokes("cmd-k");
    o.cx.simulate_input("stop");
    let terminal = at(&rows(&mut o), "Stop sharing your terminal").expect("is offered");
    for _ in 0..terminal {
        o.cx.simulate_keystrokes("down");
    }
    o.shell(|s, _, cx| s.stop_camera(cx));
    assert!(camera_goes_off(&mut o, &mut call));
    let shown = rows(&mut o);
    assert!(at(&shown, "Turn off your camera").is_none(), "{shown:?}");
    assert!(
        at(&shown, "Stop everything").is_some(),
        "the terminal is left"
    );
    o.cx.simulate_keystrokes("enter");
    assert_eq!(answers.next_answer(), Some(false), "still what was chosen");
}

/// "Turn on your camera" comes where "Turn off" was, just as you press Enter.
#[gpui::test]
fn enter_never_runs_what_took_the_place_of_your_choice(cx: &mut TestAppContext) {
    let _offered = crate::camera::testing::offered();
    let (mut o, mut call) = on_camera(cx);
    o.cx.simulate_keystrokes("cmd-k");
    o.cx.simulate_input("your camera");
    assert_eq!(at(&rows(&mut o), "Turn off your camera"), Some(0));
    o.shell(|s, _, cx| s.stop_camera(cx));
    assert!(camera_goes_off(&mut o, &mut call));
    let shown = rows(&mut o);
    assert!(at(&shown, "Turn off your camera").is_none(), "{shown:?}");
    assert_eq!(at(&shown, "Turn on your camera"), Some(0), "{shown:?}");
    o.cx.simulate_keystrokes("enter");
    assert!(
        o.shell(|s, _, _| s.modal_is(ModalKind::Search)),
        "nothing ran"
    );
    // Chosen anew, it does what it says: shows you to yourself first.
    o.cx.simulate_keystrokes("down enter");
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Camera)));
}

/// It may fail after each pause in your typing.
#[gpui::test]
fn that_the_server_couldnt_search_is_said_when_theres_time(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    o.cx.simulate_keystrokes("cmd-k");
    o.cx.simulate_input("dark");
    o.shell(|s, _, cx| {
        let overlay = s.search_overlay().expect("open");
        overlay.update(cx, |search, cx| {
            search.server = super::ServerSearch::Failed("too slow".into());
            cx.notify();
        });
    });
    let tree = a11y_tree::tree(o.cx);
    let why = "Server search failed: too slow";
    assert!(tree.said().contains(&("Polite", why)), "{:?}", tree.said());
}

/// The menu of a community's name had rows of their own for these. Who types what stood there
/// still finds them.
#[gpui::test]
fn what_the_menu_of_its_name_had_is_found_by_its_old_name(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    o.shell(|s, _, _| {
        let home = &s.workspaces[0];
        s.client.pretend_all_to_run(home.id, home.standing);
    });
    for (typed, found) in [
        ("Members", "Show members"),
        ("Change the look", "Look"),
        (
            "Welcome page and rules",
            "Show the welcome page: help to begin, and the rules",
        ),
        ("New channel", "New channel"),
    ] {
        let rows = find(&mut o, typed);
        assert!(at(&rows, found).is_some(), "{typed}: {rows:?}");
    }
}
