//! You at the foot of the sidebar: what's said of you, and what each part of it opens.

use std::time::Duration;

use gpui::{Bounds, Modifiers, MouseButton, Pixels, TestAppContext, point, size};
use yapp_client_core::call::YourCamera;
use yapp_domain::Role as WorkspaceRole;
use yapp_protocol::profile::StatusTextDto;

use super::*;
use crate::a11y_tree;
use crate::shell::ModalKind;
use crate::shell_fixture::{Opened, open, workspace};
use crate::ui::cut::testing::fits;
use crate::updates;

const OWN_PLACE: &str = "cmd-0";
const COMMUNITY: &str = "cmd-1";

/// The app online in a community, on a server with statuses in words.
fn home(cx: &mut TestAppContext) -> Opened<'_> {
    let home = workspace("Home", WorkspaceRole::Member, &["general"]);
    let mut o = open(cx, vec![home], Vec::new());
    o.cx.simulate_resize(size(px(1200.0), px(900.0)));
    o.shell(|s, _, cx| {
        s.client.pretend_online();
        s.client.pretend_server_has_profile_extras(true);
        s.connection = ConnectionState::Online;
        cx.notify();
    });
    o
}

fn status(text: &str, clear_at: Option<OffsetDateTime>) -> StatusTextDto {
    StatusTextDto {
        text: text.into(),
        clear_at,
    }
}

fn shown_as(o: &mut Opened<'_>, presence: Presence, sentence: Option<StatusTextDto>) {
    o.shell(|s, _, cx| {
        s.client.pretend_my_status(presence, sentence);
        cx.notify();
    });
    o.cx.run_until_parked();
}

fn at(o: &mut Opened<'_>, what: &'static str) -> Bounds<Pixels> {
    let at = o.cx.debug_bounds(what);
    at.unwrap_or_else(|| panic!("{what} isn't drawn"))
}

fn click(o: &mut Opened<'_>, what: &'static str) {
    let there = at(o, what).center();
    o.cx.simulate_click(there, Modifiers::none());
    o.cx.run_until_parked();
}

/// What the button of your card says after your name.
fn said(o: &mut Opened<'_>) -> String {
    let name = o.shell(|s, _, _| s.client.user().display_name);
    let tree = a11y_tree::tree(o.cx);
    let labels = tree.with_role("Button").into_iter();
    let says = labels
        .filter_map(|b| b.label.as_deref()?.strip_suffix(". Your profile"))
        .find_map(|label| label.strip_prefix(&format!("{name}, ")));
    says.expect("your bar").to_owned()
}

fn card_is_open(o: &mut Opened<'_>) -> bool {
    o.shell(|s, _, _| s.profile_card.is_open())
}

fn menu_is_open(o: &mut Opened<'_>) -> bool {
    o.shell(|s, _, _| s.status_menu.target().is_some())
}

/// What has the keys, by name.
fn keys_on(o: &mut Opened<'_>) -> Option<String> {
    let tree = a11y_tree::tree(o.cx);
    let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
    on.and_then(|n| n.label.clone())
}

#[test]
fn it_says_what_is_wrong_then_what_youre_up_to_then_how_youre_shown() {
    use {Presence as P, Status as S};
    let t = Theme::load(true);
    let say = |connection: ConnectionState, mine, shown, text: Option<&str>| {
        let sentence = text.map(|text| Sentence {
            text: text.into(),
            end: Some(" until 17:00".into()),
        });
        let says = says(&connection, mine, shown, sentence, &t);
        (says.line(), says.yours)
    };
    let online = ConnectionState::Online;
    for (mine, shown, word) in [
        (P::Online, S::Online, "Online"),
        (P::Online, S::Idle, "Idle"),
        (P::DoNotDisturb, S::DoNotDisturb, "Do not disturb"),
        (P::Invisible, S::Offline, "Invisible"),
    ] {
        assert_eq!(
            say(online.clone(), mine, shown, None),
            (word.to_owned(), false)
        );
    }
    let up_to = Some("Painting");
    assert_eq!(
        say(online.clone(), P::DoNotDisturb, S::DoNotDisturb, up_to),
        ("Painting until 17:00".to_owned(), true)
    );
    assert_eq!(
        say(online, P::Invisible, S::Offline, up_to),
        ("Invisible".to_owned(), false),
        "nobody sees it"
    );
    let gone = ConnectionState::Offline { retry_in_ms: 1500 };
    assert_eq!(
        say(gone, P::Online, S::Offline, up_to),
        ("Offline · retrying in 2 s".to_owned(), false)
    );
}

#[gpui::test]
fn it_is_at_the_foot_of_both_kinds_of_sidebar_at_the_same_place(cx: &mut TestAppContext) {
    let mut o = home(cx);
    let mut places = Vec::new();
    for there in [COMMUNITY, OWN_PLACE] {
        o.press(there);
        assert_eq!(
            o.shell(|s, _, _| s.in_your_place()),
            there == OWN_PLACE,
            "{there}"
        );
        places.push(["your-profile", "your-status", "open-settings"].map(|part| at(&mut o, part)));
    }
    assert_eq!(places[0], places[1]);
    assert!(places[0][0].bottom() > px(880.0));
}

#[gpui::test]
fn it_follows_your_status_until_that_ends(cx: &mut TestAppContext) {
    let mut o = home(cx);
    assert_eq!(said(&mut o), "Online");
    shown_as(&mut o, Presence::DoNotDisturb, None);
    assert_eq!(said(&mut o), "Do not disturb");
    a11y_tree::tree(o.cx).labelled("Your status: Do not disturb");
    let soon = OffsetDateTime::now_utc() + time::Duration::hours(1);
    let painting = status("Painting", Some(soon));
    shown_as(&mut o, Presence::DoNotDisturb, Some(painting));
    let says = said(&mut o);
    assert!(
        says.starts_with("Do not disturb, Painting until "),
        "{says}"
    );
    shown_as(&mut o, Presence::Invisible, Some(status("Painting", None)));
    assert_eq!(said(&mut o), "Invisible");
}

#[gpui::test]
fn a_connection_lost_only_just_doesnt_show(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.shell(|s, _, _| {
        let gone = ConnectionState::Offline { retry_in_ms: 700 };
        s.client.pretend_connection(gone);
    });
    o.cx.run_until_parked();
    assert_eq!(said(&mut o), "Online");
    o.cx.executor().advance_clock(crate::connection::SHORT_DROP);
    o.cx.run_until_parked();
    // Without the seconds, which would be read out as they go.
    assert_eq!(said(&mut o), "Offline");
}

#[gpui::test]
fn your_picture_and_name_open_your_card_over_the_bar(cx: &mut TestAppContext) {
    let mut o = home(cx);
    for there in [COMMUNITY, OWN_PLACE] {
        o.press(there);
        let you = at(&mut o, "your-profile");
        for from_left in [12.0, 90.0] {
            let on = point(you.left() + px(from_left), you.top() + px(12.0));
            o.cx.simulate_click(on, Modifiers::none());
            o.cx.run_until_parked();
            assert!(card_is_open(&mut o), "{there}, {from_left}");
            let card = at(&mut o, "profile-card");
            assert!(card.bottom() <= you.top(), "{card:?} over {you:?}");
            assert!(card.left() < you.right());
            o.cx.simulate_click(on, Modifiers::none());
            o.cx.run_until_parked();
            assert!(!card_is_open(&mut o), "a second press closes it");
        }
    }
}

#[gpui::test]
fn the_badge_and_a_right_click_change_how_youre_shown(cx: &mut TestAppContext) {
    let mut o = home(cx);
    let name = at(&mut o, "your-profile").center();
    let badge = at(&mut o, "your-status").center();
    for (on, button) in [
        (badge, MouseButton::Left),
        (badge, MouseButton::Right),
        (name, MouseButton::Right),
    ] {
        shown_as(&mut o, Presence::Online, None);
        o.cx.simulate_mouse_down(on, button, Modifiers::none());
        o.cx.simulate_mouse_up(on, button, Modifiers::none());
        o.cx.run_until_parked();
        assert!(menu_is_open(&mut o) && !card_is_open(&mut o));
        let tree = a11y_tree::tree(o.cx);
        for words in ["Online", "Idle", "Do not disturb", "Invisible"] {
            let told = |n: &a11y_tree::A11yNode| n.label.as_deref() == Some(words);
            assert!(tree.nodes.iter().any(told), "{words}");
        }
        for key in ["home", "down", "down", "enter"] {
            o.press(key);
        }
        assert!(!menu_is_open(&mut o));
        assert_eq!(
            o.shell(|s, _, _| s.chosen_presence()),
            Presence::DoNotDisturb
        );
        // It's answered, whatever it is, before the next.
        assert!(o.until(|s| s.chosen_presence() == s.client.my_presence()));
    }
}

#[gpui::test]
fn the_menu_leads_to_writing_what_youre_up_to(cx: &mut TestAppContext) {
    let mut o = home(cx);
    click(&mut o, "your-status");
    o.press("end");
    o.press("enter");
    assert!(!menu_is_open(&mut o) && card_is_open(&mut o));
    assert_eq!(keys_on(&mut o).as_deref(), Some("What you're up to"));
}

/// Tab goes from your picture to the badge and to the gear, and each does its thing.
#[gpui::test]
fn all_of_it_goes_by_keyboard(cx: &mut TestAppContext) {
    let mut o = home(cx);
    let name = o.shell(|s, _, _| s.client.user().display_name);
    let you = format!("{name}, Online. Your profile");
    o.tab_to(&you);
    o.press("enter");
    assert!(card_is_open(&mut o));
    o.press("escape");
    assert_eq!(keys_on(&mut o), Some(you.clone()));
    // As a right-click does.
    o.press("shift-f10");
    assert!(menu_is_open(&mut o));
    o.press("escape");
    assert_eq!(keys_on(&mut o), Some(you));

    o.press("tab");
    assert_eq!(keys_on(&mut o).as_deref(), Some("Your status: Online"));
    o.press("enter");
    assert!(menu_is_open(&mut o));
    o.press("escape");
    assert_eq!(keys_on(&mut o).as_deref(), Some("Your status: Online"));

    o.press("tab");
    assert_eq!(keys_on(&mut o).as_deref(), Some("Settings"));
    o.press("enter");
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Settings)));
}

#[gpui::test]
fn the_gear_opens_settings_and_says_when_an_update_waits(cx: &mut TestAppContext) {
    cx.update(updates::testing::start);
    let mut o = home(cx);
    assert!(o.cx.debug_bounds("settings-dot").is_none());
    let ready = updates::testing::ready("1.4.0");
    o.cx.update(|_, cx| updates::testing::say(ready, cx));
    o.cx.run_until_parked();
    assert!(o.cx.debug_bounds("settings-dot").is_some());
    a11y_tree::tree(o.cx).labelled("Settings, an update is waiting");
    click(&mut o, "open-settings");
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Settings)));
}

/// However long what you're up to is, the gear stays.
#[gpui::test]
fn long_words_are_cut_before_the_gear(cx: &mut TestAppContext) {
    let mut o = home(cx);
    let [you, gear] = ["your-profile", "open-settings"].map(|what| at(&mut o, what));
    let long = status(&"Painting the boat house ".repeat(3), None);
    shown_as(&mut o, Presence::Online, Some(long));
    let now = ["your-profile", "open-settings"].map(|what| at(&mut o, what));
    assert_eq!(now, [you, gear]);
    assert!(you.right() <= gear.left());
}

#[gpui::test]
fn your_call_stands_over_you(cx: &mut TestAppContext) {
    let mut o = crate::call_controls::shell_tests::in_call(cx, YourCamera::Off);
    o.cx.simulate_resize(size(px(1200.0), px(900.0)));
    o.cx.run_until_parked();
    let call = at(&mut o, "your-call");
    assert!(call.bottom() <= at(&mut o, "your-profile").top());
    // Your card doesn't lie over the buttons of the call.
    click(&mut o, "open-settings");
    o.press("escape");
    o.cx.executor().advance_clock(Duration::from_secs(1));
    click(&mut o, "your-profile");
    assert!(at(&mut o, "profile-card").bottom() <= call.top());
}

/// In a small window the sidebar is away, and lies over the page with all of it.
#[gpui::test]
fn it_comes_with_the_sidebar_over_a_small_window(cx: &mut TestAppContext) {
    let mut o = home(cx);
    let small = size(px(crate::NARROWEST_WINDOW), px(400.0));
    o.cx.simulate_resize(small);
    o.cx.run_until_parked();
    assert!(o.cx.debug_bounds("your-profile").is_none());
    o.lay_sidebar_over();
    o.cx.run_until_parked();
    assert!(at(&mut o, "open-settings").bottom() <= small.height);
    click(&mut o, "your-status");
    let first = a11y_tree::tree(o.cx);
    assert!(
        first
            .nodes
            .iter()
            .any(|n| n.label.as_deref() == Some("Invisible"))
    );
}

#[gpui::test]
fn the_statuses_make_way_for_the_search(cx: &mut TestAppContext) {
    let mut o = home(cx);
    click(&mut o, "your-status");
    assert!(menu_is_open(&mut o));
    o.press("cmd-k");
    assert!(o.shell(|s, _, _| s.has_modal()));
    assert!(!menu_is_open(&mut o));
}

/// Your mark on your picture, the marks in the menu, and those on your card.
#[gpui::test]
fn every_mark_is_cut_out_of_what_it_lies_on(cx: &mut TestAppContext) {
    let mut o = home(cx);
    shown_as(&mut o, Presence::Idle, None);
    fits(&mut o, "your-profile", 2);
    click(&mut o, "your-status");
    for presence in [Presence::Idle, Presence::DoNotDisturb, Presence::Invisible] {
        let row = format!("menu: {}", status::choice_label(presence));
        fits(&mut o, row.leak(), 1);
    }
    o.press("escape");
    for presence in [Presence::Idle, Presence::DoNotDisturb, Presence::Invisible] {
        shown_as(&mut o, presence, None);
        click(&mut o, "your-profile");
        fits(&mut o, "profile-card", 3);
        o.press("escape");
    }
}
