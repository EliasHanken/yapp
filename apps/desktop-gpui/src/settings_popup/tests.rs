//! Your settings over the app: every way out leads to where you were, what leads elsewhere puts
//! them away, and your call goes on in them.

use gpui::{Bounds, Focusable as _, Modifiers, Pixels, TestAppContext, point, px, size};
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

fn wide(o: &mut Opened<'_>, width: f32) {
    in_a_window(o, width, 700.0);
}

fn in_a_window(o: &mut Opened<'_>, width: f32, height: f32) {
    o.cx.simulate_resize(size(px(width), px(height)));
    o.cx.run_until_parked();
}

fn at(o: &mut Opened<'_>, what: &'static str) -> Bounds<Pixels> {
    o.cx.debug_bounds(what)
        .unwrap_or_else(|| panic!("{what} isn't drawn"))
}

fn drawn(o: &mut Opened<'_>, what: &'static str) -> bool {
    o.cx.debug_bounds(what).is_some()
}

fn click(o: &mut Opened<'_>, what: &'static str) {
    let there = at(o, what).center();
    o.cx.simulate_click(there, Modifiers::none());
    o.cx.run_until_parked();
}

fn are_open(o: &mut Opened<'_>) -> bool {
    let open = o.shell(|s, _, _| s.settings_popup().is_some());
    assert_eq!(open, drawn(o, "settings"), "drawn as they're kept");
    open
}

fn writing(o: &mut Opened<'_>) -> bool {
    o.shell(|s, window, cx| s.composer.input.focus_handle(cx).is_focused(window))
}

fn open_channel(o: &mut Opened<'_>) -> String {
    o.shell(|s, _, _| s.place_name(s.channel.expect("one open")))
}

fn said_with_keys(tree: &A11yTree) -> Option<String> {
    let mut nodes = tree.nodes.iter();
    let on = nodes.find(|n| Some(&n.key) == tree.focus.as_ref());
    on.and_then(|n| n.label.clone())
}

/// One of the ways out of the settings.
type Way = fn(&mut Opened<'_>);

#[gpui::test]
fn they_lie_over_the_app_in_the_middle_and_leave_it_as_it_is(cx: &mut TestAppContext) {
    let mut o = home(cx);
    let behind = ["ws-1", "channels", "channel-title"];
    // How large the window is, and what's free beside them, and over and under them.
    for (window, beside, over) in [
        ((1600.0, 1000.0), 320.0, 150.0),
        ((1200.0, 800.0), 120.0, 50.0),
        ((1000.0, 700.0), 20.0, 16.0),
        ((760.0, 600.0), 16.0, 16.0),
        ((crate::NARROWEST_WINDOW, 360.0), 16.0, 16.0),
    ] {
        in_a_window(&mut o, window.0, window.1);
        let was = behind.map(|what| o.cx.debug_bounds(what));
        o.press(SETTINGS);
        assert!(are_open(&mut o));
        let there = at(&mut o, "settings");
        let around = [
            there.left(),
            px(window.0) - there.right(),
            there.top(),
            px(window.1) - there.bottom(),
        ];
        assert_eq!(around, [beside, beside, over, over].map(px), "{window:?}");
        assert_eq!(
            behind.map(|what| o.cx.debug_bounds(what)),
            was,
            "{window:?}"
        );
        o.press("escape");
    }
}

#[gpui::test]
fn a_screen_reader_hears_whats_open_as_a_dialog(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.press(SETTINGS);
    let tree = a11y_tree::tree(o.cx);
    assert_eq!(said_with_keys(&tree).as_deref(), Some("Settings, Profile"));
    assert_eq!(
        tree.one("Dialog").label.as_deref(),
        Some("Settings, Profile")
    );
    assert!(tree.has("Heading", "Profile"));
    let says = SettingsTab::Profile.description();
    assert!(
        tree.has("Note", says),
        "what the page is for isn't only drawn"
    );
}

#[gpui::test]
fn every_way_back_leads_to_where_you_were_with_what_youd_written(cx: &mut TestAppContext) {
    let mut o = home(cx);
    let ways: [(&str, Way); 5] = [
        ("Escape", |o| o.press("escape")),
        ("their own keys", |o| o.press(SETTINGS)),
        ("the button", |o| click(o, "settings-close")),
        ("beside them", |o| {
            o.cx.simulate_click(point(px(8.0), px(300.0)), Modifiers::none());
            o.cx.run_until_parked();
        }),
        ("the button by the keys", |o| {
            o.tab_to("Close (Esc)");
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
    o.press("escape");
    assert!(!are_open(&mut o));
    assert!(o.shell(|s, _, _| s.friends_open()), "only one at a time");
}

#[gpui::test]
fn a_workspaces_keys_lead_out_of_them(cx: &mut TestAppContext) {
    let mut o = home(cx);
    for (keys, there) in [
        ("cmd-2", "#desk"),
        ("cmd-2", "#desk"),
        ("cmd-1", "#general"),
    ] {
        o.press(SETTINGS);
        o.press(keys);
        assert!(!are_open(&mut o), "{keys}");
        assert_eq!(open_channel(&mut o), there);
        assert!(writing(&mut o), "{keys}");
    }
}

/// Nothing of the app under them has a use then, and a press on it only closes them.
#[gpui::test]
fn a_press_on_the_app_under_them_only_closes_them(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.press(SETTINGS);
    click(&mut o, "ws-1");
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
    assert!(o.shell(|s, _, cx| s.is_open(Layer::Settings, cx)));
    o.press("cmd-k");
    o.cx.simulate_input("plans");
    o.press("enter");
    assert!(!are_open(&mut o));
    assert_eq!(open_channel(&mut o), "#plans");
    assert!(writing(&mut o));
    // A setting picked there is shown in the ones that are open.
    o.press(SETTINGS);
    let before = o.shell(|s, _, _| s.settings_popup().map(|p| p.entity_id()));
    o.press("cmd-k");
    o.cx.simulate_input("undo send");
    o.press("enter");
    let after = o.shell(|s, _, _| s.settings_popup().map(|p| p.entity_id()));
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
        assert!(s.settings_popup().is_some(), "under it");
        s.end_session(None, cx);
        assert!(s.settings_popup().is_none(), "before the server answers");
    });
}

#[gpui::test]
fn a_secret_you_havent_copied_is_asked_about_wherever_you_go(cx: &mut TestAppContext) {
    let mut o = home(cx);
    let ways: [(&str, Way); 3] = [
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
            let settings = s.settings_popup().expect("open");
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
        let settings = s.settings_popup().expect("open");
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
fn tab_goes_round_in_them_and_your_call_is_on_the_way(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    o.press(SETTINGS);
    let settings = o.shell(|s, _, cx| s.settings_popup().expect("open").focus_handle(cx));
    let mut heard = Vec::new();
    for _ in 0..80 {
        o.cx.simulate_keystrokes("tab");
        let inside = (o.cx).update(|window, cx| settings.contains_focused(window, cx));
        assert!(inside, "after {heard:?}");
        heard.extend(said_with_keys(&a11y_tree::tree(o.cx)));
    }
    for stop in ["Mute", "Leave voice", "Sign out", "Close (Esc)"] {
        assert!(heard.iter().any(|h| h == stop), "{stop}: {heard:?}");
    }
}

#[gpui::test]
fn a_hidden_sidebar_stays_hidden(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.press("cmd-shift-b");
    assert!(!drawn(&mut o, "channels"));
    o.press(SETTINGS);
    o.press("cmd-shift-b");
    assert!(are_open(&mut o));
    assert!(!drawn(&mut o, "channels"), "the keys do nothing under them");
    o.press("escape");
    assert!(!drawn(&mut o, "channels"));
}

/// What the call's box in the settings has to press, by name.
fn in_the_box(o: &mut Opened<'_>) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let settings = tree.one("Dialog");
    let boxes = tree.with_role("Region").into_iter();
    let within = |n: &a11y_tree::A11yNode| {
        let mut open = vec![settings];
        while let Some(node) = open.pop() {
            if node.key == n.key {
                return true;
            }
            open.extend(tree.children_of(node));
        }
        false
    };
    let mut found = Vec::new();
    let mut open: Vec<_> = boxes.filter(|n| within(n)).collect();
    while let Some(node) = open.pop() {
        if node.role == "Button" {
            found.extend(node.label.clone());
        }
        open.extend(tree.children_of(node));
    }
    found
}

#[gpui::test]
fn your_call_is_at_the_foot_of_the_list_and_in_a_small_window_in_short(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    // The sidebar's own box is under them, as it was.
    wide(&mut o, 1200.0);
    let behind = at(&mut o, "your-call");
    // A small window, a low one, and one with room for all of it.
    for (width, height, short) in [
        (1200.0, 700.0, false),
        (crate::NARROWEST_WINDOW, 700.0, true),
        (1200.0, 360.0, true),
    ] {
        in_a_window(&mut o, width, height);
        o.press(SETTINGS);
        let (list, call) = (at(&mut o, "settings-tabs"), at(&mut o, "call-under-list"));
        let settings = at(&mut o, "settings");
        assert_eq!(call.top() - list.bottom(), crate::theme::Theme::space(2));
        assert!(call.bottom() < settings.bottom() && call.right() <= list.right());
        assert!(list.size.height > px(105.0), "{width} x {height}: {list:?}");
        let buttons = in_the_box(&mut o);
        for button in ["Mute", "Deafen", "Leave voice"] {
            let there = buttons.iter().filter(|b| *b == button).count();
            assert_eq!(there, 1, "{button} at {width} x {height}: {buttons:?}");
        }
        let details = buttons.iter().any(|b| b.contains("call details"));
        assert!(!(short && details), "{buttons:?}");
        o.press("escape");
    }
    wide(&mut o, 1200.0);
    assert_eq!(at(&mut o, "your-call"), behind);
}

/// The button had the keys, and goes with the call.
#[gpui::test]
fn leaving_the_call_there_leaves_you_in_them_with_the_keys(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    o.press(SETTINGS);
    o.tab_to("Leave voice");
    o.press("enter");
    o.shell(|s, _, cx| {
        s.client.pretend_left_call();
        cx.notify();
    });
    o.cx.run_until_parked();
    assert!(!drawn(&mut o, "call-under-list"));
    assert!(are_open(&mut o));
    let settings = o.shell(|s, _, cx| s.settings_popup().expect("open").focus_handle(cx));
    assert!((o.cx).update(|window, cx| settings.contains_focused(window, cx)));
    o.press("escape");
    assert!(!are_open(&mut o));
}

/// Settings opened over a picture go first, and the picture is there again.
#[gpui::test]
fn escape_closes_them_before_the_picture_under_them(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.shell(|s, window, cx| {
        let picture = crate::gallery::testing::image("cat.png");
        s.open_image_viewer(picture, window, cx);
        s.toggle_settings(window, cx);
    });
    o.cx.run_until_parked();
    assert!(are_open(&mut o));
    o.press("escape");
    assert!(!are_open(&mut o));
    assert!(o.shell(|s, _, cx| s.is_open(Layer::ImageViewer, cx)));
}

#[gpui::test]
fn a_picture_that_was_alone_is_so_again(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.shell(|s, _, _| s.only_picture = true);
    let before = o.shell(|s, _, _| s.only_picture);
    o.press(SETTINGS);
    assert_eq!(o.shell(|s, _, _| s.only_picture), before);
}
