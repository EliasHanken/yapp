//! The page that runs a community beside your own place: the ways to it from a community's
//! sidebar and from yours, where Back leads then, and your call and little room meanwhile.

use gpui::{TestAppContext, px, size};
use yapp_client_core::call::YourCamera;
use yapp_domain::Role;

use super::{SECRET, emit, has_everything, now_in, on, page_has_keys, run, toast};
use crate::a11y_tree;
use crate::call_controls::shell_tests::in_call;
use crate::full_page::tests::{Way, at, click, drawn, open_channel, said_with_keys, wide, writing};
use crate::palette::Command;
use crate::running::{RunEvent, RunPage};
use crate::shell::ModalKind;
use crate::shell_fixture::{Opened, workspace};
use crate::sidebar::Sits;
use crate::theme::Theme;
use crate::workspace_menu::Action;
use crate::your_place::tests::{apart::as_in_the_app, home, in_your_place, names};

const YOUR_PLACE: &str = "cmd-0";

fn keys(o: &mut Opened<'_>) -> Option<String> {
    said_with_keys(&a11y_tree::tree(o.cx))
}

fn low(o: &mut Opened<'_>, height: f32) {
    o.cx.simulate_resize(size(px(1200.0), px(height)));
    o.cx.run_until_parked();
}

/// The menu of Home's icon in the rail, which is there in your place too.
fn run_from_the_rail(o: &mut Opened<'_>) {
    o.shell(|s, window, cx| s.do_in_workspace(0, Action::Run, window, cx));
}

#[gpui::test]
fn the_row_under_the_channels_and_the_menu_lead_to_the_same_page(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx, &[]);
    has_everything(&mut o);
    let ways: [(&str, Way); 2] = [
        ("the row", |o| click(o, "run-community")),
        ("the menu", run_from_the_rail),
    ];
    for (way, go) in ways {
        go(&mut o);
        assert_eq!(on(&mut o), Some(RunPage::Reports), "{way}");
        assert_eq!(keys(&mut o).as_deref(), Some("Run Home, Reports"), "{way}");
        assert!(!drawn(&mut o, "run-community"), "{way}: not twice");
        o.press("escape");
        assert!(drawn(&mut o, "run-community"), "{way}");
        assert!(writing(&mut o), "{way}");
    }
    // With the keys, Back is on the row again.
    o.tab_to("Run Home");
    o.press("enter");
    assert_eq!(on(&mut o), Some(RunPage::Reports));
    o.press("escape");
    assert_eq!(keys(&mut o).as_deref(), Some("Run Home"));
}

#[gpui::test]
fn from_your_place_back_leads_to_what_was_open_there(cx: &mut TestAppContext) {
    let (mut o, directs) = home(cx, &names(["Mira"]));
    has_everything(&mut o);
    let mira = directs[0];
    type Is = fn(&mut Opened<'_>) -> bool;
    let friends: Way = |o| o.shell(|s, window, cx| s.open_friends(window, cx));
    let places: [(&str, Way, Is); 2] = [
        (
            "Back to For you",
            |_| {},
            |o| o.shell(|s, _, _| s.activity_open()),
        ),
        ("Back to Friends", friends, |o| {
            o.shell(|s, _, _| s.friends_open())
        }),
    ];
    for (back, there, is_there) in places {
        o.press(YOUR_PLACE);
        there(&mut o);
        run_from_the_rail(&mut o);
        assert_eq!(on(&mut o), Some(RunPage::Reports), "{back}");
        assert!(!drawn(&mut o, "your-place"), "{back}: its list is there");
        a11y_tree::tree(o.cx).labelled(back);
        o.press("escape");
        assert!(in_your_place(&mut o) && is_there(&mut o), "{back}");
    }
    o.shell(|s, _, cx| s.select_channel(mira, cx));
    run_from_the_rail(&mut o);
    a11y_tree::tree(o.cx).labelled("Back to Mira");
    o.press("cmd-[");
    assert!(in_your_place(&mut o));
    assert_eq!(o.shell(|s, _, _| s.channel), Some(mira));
}

/// Also to the community that's run, which you weren't in.
#[gpui::test]
fn the_rail_leads_from_it_to_your_place_and_to_a_community(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx, &[]);
    has_everything(&mut o);
    let ways: [(&str, Way); 3] = [
        ("your picture", |o| click(o, "your-picture")),
        ("its key", |o| o.press(YOUR_PLACE)),
        ("⌘K", |o| {
            o.shell(|s, window, cx| s.run_command(Command::YourPlace, window, cx))
        }),
    ];
    for (way, go) in ways {
        o.press("cmd-1");
        run(&mut o, RunPage::Webhooks);
        o.shell(|s, _, cx| {
            let run = s.run_panel().expect("open");
            run.update(cx, |run, cx| run.pretend_new_url(cx));
        });
        go(&mut o);
        let asks = a11y_tree::tree(o.cx).one("AlertDialog").label.clone();
        assert_eq!(asks.as_deref(), Some(SECRET), "{way}");
        assert_eq!(on(&mut o), Some(RunPage::Webhooks), "{way}: not yet");
        assert!(!o.shell(|s, _, _| s.in_your_place()), "{way}: not yet");
        o.shell(|s, window, cx| s.answered(crate::confirm::Answer::Yes, window, cx));
        o.cx.run_until_parked();
        assert_eq!(on(&mut o), None, "{way}");
        assert!(in_your_place(&mut o), "{way}");
        assert!(o.shell(|s, _, _| s.activity_open()), "{way}");
    }
    run_from_the_rail(&mut o);
    click(&mut o, "ws-0");
    assert_eq!(on(&mut o), None);
    assert!(!in_your_place(&mut o));
    assert_eq!(open_channel(&mut o), "#general");
    assert!(writing(&mut o));
}

/// A conversation opened from it is in your place, and one you stop running leaves you there.
#[gpui::test]
fn it_leaves_you_in_your_place(cx: &mut TestAppContext) {
    let (mut o, directs) = home(cx, &names(["Mira"]));
    has_everything(&mut o);
    run(&mut o, RunPage::People);
    emit(&mut o, RunEvent::OpenDirect(directs[0]));
    assert_eq!(on(&mut o), None);
    assert!(in_your_place(&mut o));

    o.press(YOUR_PLACE);
    run_from_the_rail(&mut o);
    let now = vec![
        workspace("Home", Role::Member, &["general"]),
        workspace("Work", Role::Member, &["desk"]),
    ];
    now_in(&mut o, now);
    assert_eq!(on(&mut o), None);
    assert_eq!(toast(&mut o).as_deref(), Some("You're no longer in Home"));
    assert!(in_your_place(&mut o));
    assert!(o.shell(|s, _, _| s.activity_open()));
}

/// The sidebar lies over the page there, and is away once you're back.
#[gpui::test]
fn in_a_narrow_window_the_row_leads_there_too(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx, &[]);
    has_everything(&mut o);
    wide(&mut o, 640.0);
    let ways: [(&str, Way); 2] = [
        ("a click", |o| click(o, "run-community")),
        ("the keys", |o| {
            o.tab_to("Run Home");
            o.press("enter");
        }),
    ];
    for (way, go) in ways {
        o.shell(|s, window, cx| s.focus_composer(window, cx));
        assert!(!drawn(&mut o, "run-community"), "{way}");
        o.lay_sidebar_over();
        go(&mut o);
        assert_eq!(on(&mut o), Some(RunPage::Reports), "{way}");
        assert!(!drawn(&mut o, "sidebar-over"), "{way}");
        assert!(page_has_keys(&mut o), "{way}");
        assert!(at(&mut o, "run-leave").size.width > px(100.0), "{way}");
        o.press("escape");
        assert_eq!(o.shell(|s, _, _| s.sidebar_is()), Sits::Away, "{way}");
        assert!(writing(&mut o), "{way}: {:?}", keys(&mut o));
    }
}

#[gpui::test]
fn in_a_low_window_your_call_is_in_the_rail_and_the_pages_have_the_room(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    has_everything(&mut o);
    run(&mut o, RunPage::People);
    let (list, call) = (at(&mut o, "run-tabs"), at(&mut o, "call-under-list"));
    assert_eq!(call.top() - list.bottom(), Theme::space(2), "between them");
    low(&mut o, 479.0);
    assert!(drawn(&mut o, "rail-call"));
    assert!(!drawn(&mut o, "voice-bar-buttons"), "not twice");
    low(&mut o, 480.0);
    assert!(drawn(&mut o, "voice-bar-buttons"), "room for it again");
    assert!(!drawn(&mut o, "rail-call"), "not twice");
    low(&mut o, 360.0);
    let list = at(&mut o, "run-tabs");
    assert!(list.size.height > px(180.0), "{list:?}");
    assert!(at(&mut o, "rail-call").bottom() < px(360.0), "all of it");
    click(&mut o, "rail-call-room");
    assert_eq!(on(&mut o), None, "back at the call");
}

/// From your place the call isn't on screen: its box has more there, which isn't on this page.
#[gpui::test]
fn your_call_is_there_once_from_your_place_too(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    has_everything(&mut o);
    let client = o.shell(|s, _, _| s.client.clone());
    o.rt.block_on(client.pretend_inbox(Some(Vec::new())))
        .expect("kept");
    o.shell(|s, _, cx| {
        s.on_event(Some(yapp_client_core::ClientEvent::InboxChanged), cx);
    });
    o.press(YOUR_PLACE);
    assert!(drawn(&mut o, "live-call"));
    run_from_the_rail(&mut o);
    assert!(drawn(&mut o, "call-under-list"));
    for gone in ["live-call", "your-call", "rail-call"] {
        assert!(!drawn(&mut o, gone), "{gone}");
    }
    let tree = a11y_tree::tree(o.cx);
    let leave = tree.with_role("Button").into_iter();
    let leave = leave.filter(|n| n.label.as_deref() == Some("Leave voice"));
    assert_eq!(leave.count(), 1);
    // The camera's window is the call's, and leads back here.
    o.shell(|s, window, cx| s.open_camera_dialog(window, cx));
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Camera)));
    o.press("escape");
    assert_eq!(on(&mut o), Some(RunPage::Reports));
    assert!(page_has_keys(&mut o));
}

#[gpui::test]
fn the_note_beside_your_picture_waits_behind_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("a folder");
    let (mut o, _) = home(cx, &[]);
    has_everything(&mut o);
    run(&mut o, RunPage::People);
    as_in_the_app(&mut o, &dir);
    assert!(!drawn(&mut o, "your-place-hint"));
    o.press("escape");
    assert!(drawn(&mut o, "your-place-hint"));
    run(&mut o, RunPage::People);
    assert!(!drawn(&mut o, "your-place-hint"));
}
