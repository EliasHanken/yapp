//! What friends are up for, in the shell: who's in which room, dropping in, and waves.

use std::time::Duration;

use gpui::{Modifiers, TestAppContext};
use yapp_client_core::ClientEvent;
use yapp_domain::{ChannelId, ChannelMedium, Role, UserId};
use yapp_protocol::http::{UserDto, VoiceStateDto, WorkspaceDto};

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
        terminal: None,
        aside: None,
        second_share: None,
    }
}

/// The Friends page with Mira and Tom, in a workspace with a lounge; Ida is in the
/// workspace too, but no friend.
fn open(cx: &mut TestAppContext) -> (Opened<'_>, ChannelId, [UserDto; 3]) {
    let (o, [lounge], people) = open_with(cx, &["lounge"]);
    (o, lounge, people)
}

/// The same with these `rooms`.
fn open_with<'a, const N: usize>(
    cx: &'a mut TestAppContext,
    rooms: &[&str; N],
) -> (Opened<'a>, [ChannelId; N], [UserDto; 3]) {
    let (o, home, people) = open_home(cx, rooms);
    let rooms = std::array::from_fn(|ix| home.channels[ix + 1].id);
    (o, rooms, people)
}

/// The same, with the workspace as the server had it.
fn open_home<'a>(
    cx: &'a mut TestAppContext,
    rooms: &[&str],
) -> (Opened<'a>, WorkspaceDto, [UserDto; 3]) {
    let people = ["Mira", "Tom", "Ida"].map(person);
    let names: Vec<&str> = ["general"].iter().chain(rooms).copied().collect();
    let mut home = workspace("Home", Role::Member, &names);
    for room in &mut home.channels[1..] {
        room.medium = ChannelMedium::Voice;
    }
    let general = home.channels[0].id;
    // Having written something, they're known by name.
    let said = (people.iter().zip(1..))
        .map(|(who, n)| message(general, n, who, "hello"))
        .collect();
    let mut o = shell_fixture::open(cx, vec![home.clone()], said);
    let friends = lists(&[&people[0], &people[1]]);
    o.shell(|s, window, cx| {
        s.client.pretend_online();
        s.client.pretend_friends(friends.clone());
        s.show_friends(true, friends, cx);
        s.open_friends(window, cx);
    });
    (o, home, people)
}

fn in_voice(o: &mut Opened<'_>, seats: Vec<VoiceStateDto>) {
    o.shell(|s, _, cx| {
        // Who is where is only shown while it's fresh.
        s.client.pretend_online();
        s.client.pretend_voice(seats);
        s.on_event(Some(ClientEvent::VoiceChanged), cx);
    });
}

fn click(o: &mut Opened<'_>, what: &'static str) {
    let at = o.cx.debug_bounds(what).expect(what).center();
    o.cx.simulate_click(at, Modifiers::none());
    o.cx.run_until_parked();
}

fn labels(o: &mut Opened<'_>, role: &str) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let nodes = tree.with_role(role);
    nodes.iter().filter_map(|n| n.label.clone()).collect()
}

/// What's listed on the page, and not in the sidebar beside it: from its tabs on.
fn on_page(o: &mut Opened<'_>, role: &str) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let page = tree.nodes.iter().skip_while(|n| n.role != "TabList");
    let nodes = page.filter(|n| n.role == role);
    nodes.filter_map(|n| n.label.clone()).collect()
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
fn a_room_friends_are_in_is_a_card_that_names_only_them(cx: &mut TestAppContext) {
    let (mut o, lounge, [mira, tom, ida]) = open(cx);
    assert_eq!(on_page(&mut o, "List"), ["Offline · 2"]);
    in_voice(&mut o, vec![seat(&tom, lounge), seat(&ida, lounge)]);
    assert_eq!(on_page(&mut o, "List"), ["Together now · 1", "Offline · 1"]);
    let people = on_page(&mut o, "ListItem");
    assert_eq!(people[0], "lounge, Home: Tom and 1 other");
    assert!(people.iter().all(|label| !label.contains("Ida")));
    let me = o.shell(|s, _, _| s.client.user());
    in_voice(
        &mut o,
        vec![seat(&tom, lounge), seat(&mira, lounge), seat(&me, lounge)],
    );
    let people = on_page(&mut o, "ListItem");
    assert_eq!(people, ["lounge, Home: You, Mira and Tom"]);
    in_voice(&mut o, vec![]);
    assert_eq!(on_page(&mut o, "List"), ["Offline · 2"]);
}

/// Where someone is stays theirs when it's no room you have, and a room without friends is
/// nothing to show here.
#[gpui::test]
fn a_room_you_dont_have_or_without_friends_isnt_shown(cx: &mut TestAppContext) {
    let (mut o, lounge, [_, tom, ida]) = open(cx);
    in_voice(
        &mut o,
        vec![seat(&tom, ChannelId::new()), seat(&ida, lounge)],
    );
    assert_eq!(on_page(&mut o, "List"), ["Offline · 2"]);
}

#[gpui::test]
fn joining_is_never_an_accident(cx: &mut TestAppContext) {
    let (mut o, lounge, [_, tom, _]) = open(cx);
    in_voice(&mut o, vec![seat(&tom, lounge)]);
    let button = o.cx.debug_bounds("friends-join-0").expect("Join");
    o.cx.simulate_click(button.center(), Modifiers::none());
    assert_eq!(asked(&mut o), [], "it just turned up there");
    o.cx.executor().advance_clock(Duration::from_secs(1));
    o.cx.run_until_parked();
    o.cx.simulate_click(button.center(), Modifiers::none());
    assert_eq!(asked(&mut o), [(lounge, false)]);
}

/// A search, All or your settings had the cards' place: back again, Join is new there.
#[gpui::test]
fn join_is_new_again_after_something_else_had_its_place(cx: &mut TestAppContext) {
    type Do = fn(&mut Opened<'_>);
    let covers: [(&str, Do, Do); 3] = [
        (
            "a search",
            |o| {
                o.tab_to("Find a friend by name");
                o.cx.simulate_input("m");
                o.cx.run_until_parked();
            },
            |o| o.press("escape"),
        ),
        (
            "All",
            |o| click(o, "friends-tab-all"),
            |o| click(o, "friends-tab-online"),
        ),
        (
            "the settings",
            |o| o.shell(|s, window, cx| s.toggle_settings(window, cx)),
            |o| o.press("escape"),
        ),
    ];
    let (mut o, lounge, [_, tom, _]) = open(cx);
    in_voice(&mut o, vec![seat(&tom, lounge)]);
    for (what, cover, uncover) in covers {
        o.cx.executor().advance_clock(Duration::from_secs(1));
        o.cx.run_until_parked();
        let button = o.cx.debug_bounds("friends-join-0").expect("Join");
        cover(&mut o);
        assert!(o.cx.debug_bounds("friends-join-0").is_none(), "{what}");
        uncover(&mut o);
        let back = o.cx.debug_bounds("friends-join-0");
        assert_eq!(back, Some(button), "back after {what}");
        o.cx.simulate_click(button.center(), Modifiers::none());
        assert_eq!(asked(&mut o), [], "just after {what}");
    }
}

/// Taken out of a private room, you don't go on seeing who's in it; nor is it called what it
/// was, or left out once you may see it.
#[gpui::test]
fn a_rooms_card_follows_what_you_see_of_it(cx: &mut TestAppContext) {
    let (mut o, mut home, [mira, tom, _]) = open_home(cx, &["lounge", "secret"]);
    let [lounge, secret] = [1, 2].map(|n| home.channels[n].id);
    in_voice(&mut o, vec![seat(&tom, secret), seat(&mira, lounge)]);
    let cards = |o: &mut Opened<'_>| -> Vec<String> {
        let mut said = on_page(o, "ListItem");
        said.retain(|label| label.contains("Home: "));
        said
    };
    let now = |o: &mut Opened<'_>, home: &WorkspaceDto| {
        let kept = o.cache.upsert_directory(vec![home.clone()], Vec::new());
        o.rt.block_on(kept).expect("kept");
        o.shell(|s, _, cx| s.on_event(Some(ClientEvent::ChannelsChanged), cx));
        o.cx.run_until_parked();
    };
    assert_eq!(cards(&mut o), ["lounge, Home: Mira", "secret, Home: Tom"]);
    let gone = home.channels.remove(2);
    now(&mut o, &home);
    assert_eq!(cards(&mut o), ["lounge, Home: Mira"]);
    home.channels[1].name = "sofa".into();
    now(&mut o, &home);
    assert_eq!(cards(&mut o), ["sofa, Home: Mira"]);
    home.channels.push(gone);
    now(&mut o, &home);
    assert_eq!(cards(&mut o), ["sofa, Home: Mira", "secret, Home: Tom"]);
}

/// The room is read off the card, so it's that room or none.
#[gpui::test]
fn joining_is_only_to_the_room_the_button_showed(cx: &mut TestAppContext) {
    let (mut o, [lounge, studio], [mira, tom, _]) = open_with(cx, &["lounge", "studio"]);
    in_voice(&mut o, vec![seat(&tom, lounge)]);
    o.cx.executor().advance_clock(Duration::from_secs(1));
    o.cx.run_until_parked();
    let button = o.cx.debug_bounds("friends-join-0").expect("Join");
    // Tom moves just before the press, and then while the button is held.
    in_voice(&mut o, vec![seat(&tom, studio)]);
    o.cx.simulate_click(button.center(), Modifiers::none());
    assert_eq!(asked(&mut o), [], "it says studio only since now");
    o.cx.executor().advance_clock(Duration::from_secs(1));
    o.cx.run_until_parked();
    let left = gpui::MouseButton::Left;
    o.cx.simulate_mouse_down(button.center(), left, Modifiers::none());
    in_voice(&mut o, vec![seat(&tom, lounge)]);
    o.cx.simulate_mouse_up(button.center(), left, Modifiers::none());
    assert_eq!(asked(&mut o), [], "pressed for studio, let go over lounge");

    // By keyboard: the keys are on Tom's room, and it empties.
    o.tab_to("Join: lounge, Home");
    in_voice(&mut o, vec![seat(&tom, studio)]);
    o.press("enter");
    assert_eq!(asked(&mut o), []);
    // Or Mira goes to one that's listed before it.
    o.tab_to("Join: studio, Home");
    in_voice(&mut o, vec![seat(&tom, studio), seat(&mira, lounge)]);
    o.press("enter");
    assert_eq!(asked(&mut o), [(studio, false)], "still Tom's room");
}

/// Someone in a room is on their card, and by name under All.
#[gpui::test]
fn under_all_a_friend_in_a_room_says_which(cx: &mut TestAppContext) {
    let (mut o, lounge, [_, tom, ida]) = open(cx);
    in_voice(&mut o, vec![seat(&tom, lounge), seat(&ida, lounge)]);
    let all = o.cx.debug_bounds("friends-tab-all").expect("All");
    o.cx.simulate_click(all.center(), Modifiers::none());
    let people = on_page(&mut o, "ListItem");
    assert_eq!(people, ["Mira (@mira), Offline", "Tom (@tom), In lounge"]);
}

/// On your picture, on the Friends row, and on her row of the page.
#[gpui::test]
fn a_wave_waits_until_its_answered(cx: &mut TestAppContext) {
    let (mut o, _, [mira, ..]) = open(cx);
    o.shell(|s, _, cx| s.close_pages(cx));
    waves(&mut o, mira.id);
    assert_eq!(toast(&mut o).as_deref(), Some("Mira waves at you"));
    assert!(o.cx.debug_bounds("your-dot").is_some());
    o.shell(|s, window, cx| s.toggle_search(window, cx));
    o.shell(|s, window, cx| s.toggle_search(window, cx));
    // From her menu, wherever that opens. Nothing is connected here, so it says why not, and
    // she still waits.
    o.shell(|s, window, cx| s.open_person_menu_at(mira, Default::default(), window, cx));
    o.cx.run_until_parked();
    let tree = crate::a11y_tree::tree(o.cx);
    let rows = tree.with_role("MenuItem").into_iter();
    let rows: Vec<_> = rows.filter_map(|r| r.label.clone()).collect();
    assert_eq!(rows[..2], ["Message", "Wave back"]);
    o.cx.simulate_keystrokes("home down enter");
    let said = |s: &mut crate::shell::Shell| {
        (s.toasts.showing()).is_some_and(|(t, _)| t.starts_with("Couldn't wave at Mira: "))
    };
    assert!(o.until(said), "{:?}", toast(&mut o));
    o.cx.run_until_parked();
    assert!(o.cx.debug_bounds("your-dot").is_some());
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
    o.shell(|s, _, cx| {
        let state = yapp_client_core::ConnectionState::Connecting;
        s.client.pretend_connection(state);
        cx.notify();
    });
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
