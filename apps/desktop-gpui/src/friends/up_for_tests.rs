//! What friends are up for, in the shell: who's in which room, dropping in, and waves.

use std::time::Duration;

use gpui::{Modifiers, TestAppContext};
use yapp_client_core::ClientEvent;
use yapp_domain::{ChannelId, ChannelMedium, Role, UserId};
use yapp_protocol::http::UserDto;
use yapp_protocol::http::VoiceStateDto;

use super::tests::{lists, person};
use crate::a11y_tree;
use crate::room_row::tests::asked;
use crate::shell_fixture::{self, Opened, message, workspace};

fn seat(user: &UserDto, room: ChannelId) -> VoiceStateDto {
    VoiceStateDto {
        user_id: user.id,
        channel_id: room,
        self_mute: false,
        self_deaf: false,
        sharing: None,
        camera: false,
        muted_by_staff: false,
    }
}

/// The Friends page with Mira and Tom, in a workspace with a lounge; Ida is in the
/// workspace too, but no friend.
fn open(cx: &mut TestAppContext) -> (Opened<'_>, ChannelId, [UserDto; 3]) {
    let people = ["Mira", "Tom", "Ida"].map(person);
    let mut home = workspace("Home", Role::Member, &["general", "lounge"]);
    home.channels[1].medium = ChannelMedium::Voice;
    let (general, lounge) = (home.channels[0].id, home.channels[1].id);
    // Having written something, they're known by name.
    let said = (people.iter().zip(1..))
        .map(|(who, n)| message(general, n, who, "hello"))
        .collect();
    let mut o = shell_fixture::open(cx, vec![home], said);
    let friends = lists(&[&people[0], &people[1]]);
    o.shell(|s, window, cx| {
        s.client.pretend_friends(friends.clone());
        s.show_friends(true, friends, cx);
        s.open_friends(window, cx);
    });
    (o, lounge, people)
}

fn in_voice(o: &mut Opened<'_>, seats: Vec<VoiceStateDto>) {
    o.shell(|s, _, cx| {
        // Who is where is only shown while it's fresh.
        s.client.pretend_online();
        s.client.pretend_voice(seats);
        s.on_event(Some(ClientEvent::VoiceChanged), cx);
    });
}

fn labels(o: &mut Opened<'_>, role: &str) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let nodes = tree.with_role(role);
    nodes.iter().filter_map(|n| n.label.clone()).collect()
}

fn waves(o: &mut Opened<'_>, from: UserId) {
    o.shell(|s, _, _| s.client.pretend_wave(from));
    let came = |s: &mut crate::shell::Shell| s.toasts.showing().is_some();
    assert!(o.until(came), "it's said");
    o.cx.run_until_parked();
}

fn toast(o: &mut Opened<'_>) -> Option<String> {
    o.shell(|s, _, _| s.toasts.showing().map(|(text, _)| text.to_string()))
}

#[gpui::test]
fn a_friend_in_a_room_comes_first_with_who_is_there(cx: &mut TestAppContext) {
    let (mut o, lounge, [_, tom, ida]) = open(cx);
    assert!(labels(&mut o, "List").contains(&"Away · 2".to_owned()));
    in_voice(&mut o, vec![seat(&tom, lounge), seat(&ida, lounge)]);
    let sections = labels(&mut o, "List");
    let at = |name: &str| sections.iter().position(|s| s == name);
    assert!(at("In a room · 1").expect("Tom") < at("Away · 1").expect("Mira"));
    let people = labels(&mut o, "ListItem");
    assert!(
        people.contains(&"Tom (@tom), In lounge with Ida".to_owned()),
        "{people:?}"
    );
    in_voice(&mut o, vec![]);
    assert!(labels(&mut o, "List").contains(&"Away · 2".to_owned()));
}

/// Where someone is stays theirs when it's no room you have.
#[gpui::test]
fn a_room_you_dont_have_isnt_shown(cx: &mut TestAppContext) {
    let (mut o, _, [_, tom, _]) = open(cx);
    in_voice(&mut o, vec![seat(&tom, ChannelId::new())]);
    assert!(labels(&mut o, "List").contains(&"Away · 2".to_owned()));
}

#[gpui::test]
fn dropping_in_is_never_an_accident(cx: &mut TestAppContext) {
    let (mut o, lounge, [_, tom, _]) = open(cx);
    in_voice(&mut o, vec![seat(&tom, lounge)]);
    let button = o.cx.debug_bounds("friend-drop-in-0").expect("Drop in");
    o.cx.simulate_click(button.center(), Modifiers::none());
    assert_eq!(asked(&mut o), [], "it just turned up there");
    o.cx.executor().advance_clock(Duration::from_secs(1));
    o.cx.run_until_parked();
    o.cx.simulate_click(button.center(), Modifiers::none());
    assert_eq!(asked(&mut o), [(lounge, false)]);
    assert!(
        o.shell(|s, _, _| s.friends_open()),
        "not a click on the row"
    );
}

#[gpui::test]
fn a_wave_waits_in_the_sidebar_and_is_answered_with_one_press(cx: &mut TestAppContext) {
    let (mut o, _, [mira, ..]) = open(cx);
    waves(&mut o, mira.id);
    assert_eq!(toast(&mut o).as_deref(), Some("Mira waves at you"));
    o.shell(|s, _, _| s.close_pages());
    let back = o.cx.debug_bounds("wave-back-0").expect("beside Mira");
    o.shell(|s, _, cx| s.show_toast("Something else", None, cx));
    o.cx.simulate_click(back.center(), Modifiers::none());
    // Nothing is connected here, so it says why not, and she still waits.
    let said = |s: &mut crate::shell::Shell| {
        (s.toasts.showing()).is_some_and(|(t, _)| t.starts_with("Couldn't wave at Mira: "))
    };
    assert!(o.until(said), "{:?}", toast(&mut o));
    o.cx.run_until_parked();
    assert!(o.cx.debug_bounds("wave-back-0").is_some());
}

#[gpui::test]
fn a_wave_never_takes_an_undo_away(cx: &mut TestAppContext) {
    let (mut o, _, [mira, ..]) = open(cx);
    o.shell(|s, _, cx| {
        s.show_toast("Muted", Some(std::rc::Rc::new(|_, _, _| ())), cx);
        s.waved(mira.id, false, cx);
    });
    assert_eq!(toast(&mut o).as_deref(), Some("Muted"));
}

#[gpui::test]
fn remove_friend_is_in_the_menu_and_the_keys_stay_on_the_page(cx: &mut TestAppContext) {
    let (mut o, _, [_, tom, _]) = open(cx);
    o.tab_to("More for Mira");
    o.press("enter");
    let menu = labels(&mut o, "MenuItem");
    assert!(menu.contains(&"Remove friend".to_owned()), "{menu:?}");
    assert!(!menu.contains(&"Call".to_owned()), "nothing is connected");
    o.cx.simulate_keystrokes("escape");
    assert!(o.shell(|s, _, _| s.friends_open()), "only the menu closed");
    // She's gone, and with her the button that had the keys.
    o.shell(|s, _, cx| {
        s.client.pretend_friends(lists(&[&tom]));
        s.show_friends(true, lists(&[&tom]), cx)
    });
    o.tab_to("Message Tom");
}
