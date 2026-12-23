//! ⌘K over the whole app: where you were, what fits now, and every action by the words
//! people use for it.

use gpui::TestAppContext;
use yapp_client_core::Appearance;
use yapp_domain::{ChannelId, Role};
use yapp_protocol::http::VoiceStateDto;

use crate::a11y_tree::{self, A11yNode};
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
    o.cx.simulate_keystrokes("cmd-j");
    o.cx.simulate_input("light");
    assert!(at(&rows(&mut o), "Theme: light").is_some());
    o.cx.simulate_keystrokes("enter");
    assert_eq!(chosen(&mut o), Appearance::Light);
}

/// ⌘J is the same list, starting at the composer's part.
#[gpui::test]
fn the_composers_list_goes_on_with_the_rest_of_the_app(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    o.cx.simulate_keystrokes("cmd-j");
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
