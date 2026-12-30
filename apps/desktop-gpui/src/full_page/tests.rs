//! Your settings in the place of the sidebar and the page: every way back leads to where you
//! were, everything that leads elsewhere puts them away, and the rail and your call stay.

use gpui::{
    Bounds, Focusable as _, Modifiers, MouseButton, NavigationDirection, Pixels, TestAppContext,
    px, size,
};
use yapp_client_core::call::YourCamera;
use yapp_domain::Role;

use crate::a11y_tree::{self, A11yTree};
use crate::call_controls::shell_tests::in_call;
use crate::escape::Layer;
use crate::settings::{SettingsTab, show_a_secret};
use crate::shell::ModalKind;
use crate::shell_fixture::{Opened, message, open, person, workspace};

const SETTINGS: &str = "cmd-,";
const SECRET: &str = "You haven't copied this";

fn home(cx: &mut TestAppContext) -> Opened<'_> {
    let both = [
        workspace("Home", Role::Owner, &["general", "plans"]),
        workspace("Work", Role::Member, &["desk"]),
    ];
    let mut o = open(cx, both.into(), Vec::new());
    wide(&mut o, 1200.0);
    o.shell(|s, window, cx| s.focus_composer(window, cx));
    o
}

pub(super) fn wide(o: &mut Opened<'_>, width: f32) {
    o.cx.simulate_resize(size(px(width), px(700.0)));
    o.cx.run_until_parked();
}

pub(super) fn at(o: &mut Opened<'_>, what: &'static str) -> Bounds<Pixels> {
    o.cx.debug_bounds(what)
        .unwrap_or_else(|| panic!("{what} isn't drawn"))
}

pub(super) fn drawn(o: &mut Opened<'_>, what: &'static str) -> bool {
    o.cx.debug_bounds(what).is_some()
}

pub(super) fn click(o: &mut Opened<'_>, what: &'static str) {
    let there = at(o, what).center();
    o.cx.simulate_click(there, Modifiers::none());
    o.cx.run_until_parked();
}

fn are_open(o: &mut Opened<'_>) -> bool {
    let open = o.shell(|s, _, _| s.settings_page().is_some());
    assert_eq!(open, drawn(o, "settings"), "drawn as they're kept");
    open
}

pub(super) fn writing(o: &mut Opened<'_>) -> bool {
    o.shell(|s, window, cx| s.composer.input.focus_handle(cx).is_focused(window))
}

pub(super) fn open_channel(o: &mut Opened<'_>) -> String {
    o.shell(|s, _, _| s.place_name(s.channel.expect("one open")))
}

pub(super) fn said_with_keys(tree: &A11yTree) -> Option<String> {
    let mut nodes = tree.nodes.iter();
    let on = nodes.find(|n| Some(&n.key) == tree.focus.as_ref());
    on.and_then(|n| n.label.clone())
}

/// One of the ways out of the settings.
pub(super) type Way = fn(&mut Opened<'_>);

pub(super) fn mouse_back(o: &mut Opened<'_>, over: &'static str) {
    let there = at(o, over).center();
    let back = MouseButton::Navigate(NavigationDirection::Back);
    o.cx.simulate_mouse_down(there, back, Modifiers::none());
    o.cx.simulate_mouse_up(there, back, Modifiers::none());
    o.cx.run_until_parked();
}

#[gpui::test]
fn they_have_the_place_of_the_sidebar_and_the_page(cx: &mut TestAppContext) {
    let mut o = home(cx);
    let sidebar = at(&mut o, "channels");
    o.press(SETTINGS);
    assert!(are_open(&mut o));
    for gone in ["channels", "channel-title", "modal-scrim"] {
        assert!(!drawn(&mut o, gone), "{gone}");
    }
    let settings = at(&mut o, "settings");
    assert_eq!(settings.left(), sidebar.left());
    assert_eq!(settings.right(), px(1200.0));
    assert_eq!((settings.top(), settings.bottom()), (px(0.0), px(700.0)));
    assert!(at(&mut o, "ws-1").size.width > px(0.0), "the rail stays");
    let tree = a11y_tree::tree(o.cx);
    assert_eq!(
        said_with_keys(&tree).as_deref(),
        Some("Settings, Profile"),
        "what's said as they open"
    );
    assert_eq!(tree.labelled("Back to #general").role, "Button");
    let says = SettingsTab::Profile.description();
    assert!(
        tree.has("Note", says),
        "what the page is for isn't only drawn"
    );
}

#[gpui::test]
fn every_way_back_leads_to_where_you_were_with_what_youd_written(cx: &mut TestAppContext) {
    let mut o = home(cx);
    let ways: [(&str, Way); 6] = [
        ("Escape", |o| o.press("escape")),
        ("the keys back", |o| o.press("cmd-[")),
        ("their own keys", |o| o.press(SETTINGS)),
        ("the button", |o| click(o, "settings-leave")),
        ("the mouse", |o| mouse_back(o, "settings")),
        ("the button by the keys", |o| {
            o.tab_to("Back to #plans");
            o.press("enter");
        }),
    ];
    o.shell(|s, window, cx| {
        let plans = s.workspaces[0].channels[1].id;
        s.select_channel(plans, cx);
        s.focus_composer(window, cx);
    });
    o.cx.simulate_input("half a sent");
    for (way, back) in ways {
        o.press(SETTINGS);
        assert!(are_open(&mut o), "{way}");
        back(&mut o);
        assert!(!are_open(&mut o), "{way}");
        assert_eq!(open_channel(&mut o), "#plans", "{way}");
        assert!(writing(&mut o), "{way}: the keys");
        let written = o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
        assert_eq!(written, "half a sent", "{way}");
    }
}

#[gpui::test]
fn a_thread_and_a_page_are_there_again(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Owner, &["general"]);
    let general = home.channels[0].id;
    let first = message(general, 1, &person("Ada"), "hello");
    let root = first.id;
    let mut o = open(cx, vec![home], vec![first]);
    wide(&mut o, 1200.0);
    o.shell(|s, window, cx| {
        s.client.pretend_server_has_threads(true);
        let root = s.client.message(root).unwrap().expect("held");
        s.open_thread(&root, window, cx);
    });
    assert!(o.shell(|s, _, _| s.thread.is_some()));
    o.press(SETTINGS);
    o.press("escape");
    assert!(o.shell(|s, _, _| s.thread.is_some()), "the thread");
    o.shell(|s, window, cx| {
        s.show_friends(true, s.client.friend_lists(), cx);
        s.open_friends(window, cx);
    });
    o.press(SETTINGS);
    a11y_tree::tree(o.cx).labelled("Back to Friends");
    mouse_back(&mut o, "settings");
    assert!(!are_open(&mut o));
    assert!(o.shell(|s, _, _| s.friends_open()), "only one back");
}

#[gpui::test]
fn the_rail_and_its_keys_lead_out_of_them(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.press(SETTINGS);
    click(&mut o, "ws-1");
    assert!(!are_open(&mut o));
    assert_eq!(open_channel(&mut o), "#desk");
    assert!(writing(&mut o));
    // Also to the one that's open.
    o.press(SETTINGS);
    click(&mut o, "ws-1");
    assert!(!are_open(&mut o));
    assert!(writing(&mut o));
    o.press(SETTINGS);
    o.press("cmd-1");
    assert!(!are_open(&mut o));
    assert_eq!(open_channel(&mut o), "#general");
}

#[gpui::test]
fn search_goes_over_them_and_back_or_leads_out(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.press(SETTINGS);
    o.press("cmd-k");
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Search)));
    assert!(are_open(&mut o), "under it");
    o.press("escape");
    assert!(are_open(&mut o));
    assert!(o.shell(|s, _, cx| s.is_open(Layer::FullPage, cx)));
    o.press("cmd-k");
    o.cx.simulate_input("plans");
    o.press("enter");
    assert!(!are_open(&mut o));
    assert_eq!(open_channel(&mut o), "#plans");
    assert!(writing(&mut o));
    // A setting picked there is shown in the ones that are open.
    o.press(SETTINGS);
    let before = o.shell(|s, _, _| s.settings_page().map(|p| p.entity_id()));
    o.press("cmd-k");
    o.cx.simulate_input("undo send");
    o.press("enter");
    let after = o.shell(|s, _, _| s.settings_page().map(|p| p.entity_id()));
    assert_eq!(before, after);
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Settings)));
}

/// The Voice page may have the microphone open.
#[gpui::test]
fn they_go_from_under_a_dialog_as_you_sign_out(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.press(SETTINGS);
    o.press("cmd-k");
    o.shell(|s, _, cx| {
        assert!(s.settings_page().is_some(), "under it");
        s.end_session(None, cx);
        assert!(s.settings_page().is_none(), "before the server answers");
    });
}

#[gpui::test]
fn a_secret_you_havent_copied_is_asked_about_wherever_you_go(cx: &mut TestAppContext) {
    let mut o = home(cx);
    let ways: [(&str, Way); 4] = [
        ("the rail", |o| click(o, "ws-1")),
        ("a workspace's keys", |o| o.press("cmd-2")),
        ("the next channel", |o| {
            o.shell(|s, window, cx| s.go_and_write(window, cx, |s, cx| s.switch_workspace(1, cx)))
        }),
        ("search", |o| {
            o.press("cmd-k");
            o.cx.simulate_input("desk");
            o.press("enter");
        }),
    ];
    for (way, go) in ways {
        o.shell(|s, _, cx| s.switch_workspace(0, cx));
        o.press(SETTINGS);
        o.shell(|s, _, cx| {
            let settings = s.settings_page().expect("open");
            settings.update(cx, show_a_secret);
        });
        go(&mut o);
        let asks = a11y_tree::tree(o.cx).one("AlertDialog").label.clone();
        assert_eq!(asks.as_deref(), Some(SECRET), "{way}");
        o.press("escape");
        assert!(are_open(&mut o), "{way}: stayed");
        assert_eq!(open_channel(&mut o), "#general", "{way}: stayed");
        go(&mut o);
        o.shell(|s, window, cx| s.answered(crate::confirm::Answer::Yes, window, cx));
        assert!(!are_open(&mut o), "{way}: left");
        assert_eq!(open_channel(&mut o), "#desk", "{way}: left");
    }
    // What nobody pressed for doesn't take it away.
    o.press(SETTINGS);
    o.shell(|s, _, cx| {
        let settings = s.settings_page().expect("open");
        settings.update(cx, show_a_secret);
        s.switch_workspace(0, cx);
    });
    assert!(are_open(&mut o));
}

#[gpui::test]
fn nothing_under_them_is_read(cx: &mut TestAppContext) {
    let mut o = home(cx);
    assert!(!o.shell(|s, _, _| s.channel_covered()));
    o.press(SETTINGS);
    assert!(o.shell(|s, _, _| s.channel_covered()));
}

#[gpui::test]
fn tab_goes_round_the_rail_too(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.press(SETTINGS);
    o.tab_to("Sign out");
    o.tab_to("Workspace Work");
    o.tab_to("Back to #general");
}

#[gpui::test]
fn the_list_is_there_with_the_sidebar_hidden_and_it_stays_hidden(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.press("cmd-shift-b");
    assert!(!drawn(&mut o, "channels"));
    o.press(SETTINGS);
    assert!(at(&mut o, "settings-leave").size.width > px(100.0));
    o.press("cmd-shift-b");
    assert!(are_open(&mut o), "the keys hide nothing here");
    o.press("escape");
    assert!(!drawn(&mut o, "channels"));
}

#[gpui::test]
fn your_call_is_at_the_foot_of_the_list_and_in_a_small_window_in_the_rail(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    o.press(SETTINGS);
    let bar = at(&mut o, "voice-bar-buttons");
    assert!(
        bar.right() < px(56.0 + 236.0) && bar.top() > px(600.0),
        "{bar:?}"
    );
    assert!(!drawn(&mut o, "rail-call"), "not twice");
    let (list, call) = (at(&mut o, "settings-tabs"), at(&mut o, "call-under-list"));
    let gap = crate::theme::Theme::space(2);
    assert_eq!(call.top() - list.bottom(), gap, "between them");
    let tree = a11y_tree::tree(o.cx);
    let mute = tree
        .nodes
        .iter()
        .any(|n| n.role == "Button" && n.label.as_deref() == Some("Mute"));
    assert!(mute, "its buttons");
    wide(&mut o, crate::NARROWEST_WINDOW);
    assert!(drawn(&mut o, "rail-call"));
    assert!(!drawn(&mut o, "voice-bar-buttons"), "not twice");
    let list = at(&mut o, "settings-leave");
    assert!(list.size.width > px(100.0), "{list:?}");
    click(&mut o, "rail-call-room");
    assert!(!are_open(&mut o), "back at the call");
}

fn low(o: &mut Opened<'_>) {
    o.cx.simulate_resize(size(px(1200.0), px(360.0)));
    o.cx.run_until_parked();
}

#[gpui::test]
fn in_a_low_window_your_call_is_in_the_rail_and_the_pages_have_the_room(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    o.press(SETTINGS);
    low(&mut o);
    assert!(drawn(&mut o, "rail-call"));
    assert!(!drawn(&mut o, "voice-bar-buttons"), "not twice");
    let pages = at(&mut o, "settings-tabs");
    assert!(pages.size.height > px(180.0), "{pages:?}");
    assert!(at(&mut o, "rail-call").bottom() < px(360.0), "all of it");
    wide(&mut o, 1200.0);
    assert!(drawn(&mut o, "voice-bar-buttons"), "room for it again");
    assert!(!drawn(&mut o, "rail-call"), "not twice");
}

/// The sidebar is beside the page there, so it needn't come over it.
#[gpui::test]
fn from_a_low_window_the_rail_leads_to_the_call_in_the_sidebar(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    low(&mut o);
    o.shell(|s, _, cx| {
        s.client.pretend_mute_not_told();
        cx.notify();
    });
    o.press(SETTINGS);
    o.press("escape");
    let keys = said_with_keys(&a11y_tree::tree(o.cx));
    o.press(SETTINGS);
    click(&mut o, "rail-call-room");
    assert!(!are_open(&mut o));
    let tree = a11y_tree::tree(o.cx);
    assert!(tree.has("Button", "Try again"), "the call's box");
    assert!(!drawn(&mut o, "sidebar-over"));
    assert_eq!(said_with_keys(&tree), keys, "the keys");
}

#[gpui::test]
fn a_picture_that_was_alone_is_so_again(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.shell(|s, _, _| s.only_picture = true);
    let before = o.shell(|s, _, _| s.only_picture);
    o.press(SETTINGS);
    assert_eq!(o.shell(|s, _, _| s.only_picture), before);
}
