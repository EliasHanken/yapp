//! The page that runs a community, in the place the settings have too: the same ways back, one
//! of the two at a time, and nothing left of it once it isn't yours to run.

mod places;

use gpui::{TestAppContext, px, size};
use yapp_client_core::IncomingCall;
use yapp_client_core::call::YourCamera;
use yapp_domain::{ChannelId, Role, Standing, UserId};
use yapp_protocol::http::{ListWorkspacesResponse, WorkspaceDto};

use super::tests::{
    Way, at, click, drawn, mouse_back, open_channel, said_with_keys, wide, writing,
};
use crate::a11y_tree;
use crate::call_controls::shell_tests::in_call;
use crate::escape::Layer;
use crate::keeping_out::known::Term;
use crate::palette::Command;
use crate::report_sheet::ReportSubject;
use crate::running::{RunEvent, RunPage};
use crate::shell::ModalKind;
use crate::shell_fixture::{Opened, message, open, person, workspace};
use crate::workspace_menu::Action;

const SETTINGS: &str = "cmd-,";
const SECRET: &str = "You haven't copied this";

/// Yours are Home and Work, on a server that has all there is; you write in Home.
fn home(cx: &mut TestAppContext) -> (Opened<'_>, Vec<WorkspaceDto>) {
    home_as(cx, Role::Owner)
}

fn home_as(cx: &mut TestAppContext, role: Role) -> (Opened<'_>, Vec<WorkspaceDto>) {
    let both = vec![
        workspace("Home", role, &["general", "plans"]),
        workspace("Work", Role::Owner, &["desk"]),
    ];
    let mut o = open(cx, both.clone(), Vec::new());
    has_everything(&mut o);
    wide(&mut o, 1200.0);
    o.shell(|s, window, cx| s.focus_composer(window, cx));
    (o, both)
}

fn has_everything(o: &mut Opened<'_>) {
    o.shell(|s, _, cx| {
        for w in &s.workspaces {
            s.client.pretend_all_to_run(w.id, w.standing);
        }
        cx.notify();
    });
}

fn run(o: &mut Opened<'_>, page: RunPage) {
    o.shell(|s, window, cx| s.show_run(0, page, window, cx));
}

/// Which page of them is on screen, if any.
fn on(o: &mut Opened<'_>) -> Option<RunPage> {
    let on = o.shell(|s, _, cx| s.run_panel().map(|run| run.read(cx).on_page()));
    let on_top = o.shell(|s, _, _| s.full_page_is_on_top() && s.settings_page().is_none());
    if on_top {
        assert!(on.is_some() && drawn(o, "run"), "drawn as it's kept");
    }
    on
}

fn in_settings(o: &mut Opened<'_>) -> bool {
    o.shell(|s, _, _| s.settings_page().is_some())
}

fn page_has_keys(o: &mut Opened<'_>) -> bool {
    o.shell(|s, window, cx| {
        let run = s.run_panel().expect("open");
        run.read(cx).has_the_keys(window, cx)
    })
}

/// The lists as the server says them now.
fn now_in(o: &mut Opened<'_>, workspaces: Vec<WorkspaceDto>) {
    let client = o.shell(|s, _, _| s.client.clone());
    let list = ListWorkspacesResponse {
        workspaces,
        direct: Vec::new(),
    };
    o.rt.block_on(client.list_for_tests(list)).unwrap();
    o.shell(|s, _, cx| s.channels_changed(cx));
    o.cx.run_until_parked();
}

fn emit(o: &mut Opened<'_>, event: RunEvent) {
    o.shell(|s, _, cx| {
        let run = s.run_panel().expect("open");
        run.update(cx, |_, cx| cx.emit(event));
    });
    o.cx.run_until_parked();
}

fn toast(o: &mut Opened<'_>) -> Option<String> {
    o.shell(|s, _, _| s.toasts.showing().map(|(text, _)| text.to_string()))
}

#[gpui::test]
fn it_has_the_place_of_the_sidebar_and_the_page(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    let sidebar = at(&mut o, "channels");
    run(&mut o, RunPage::Roles);
    for gone in ["channels", "channel-title", "modal-scrim", "run-community"] {
        assert!(!drawn(&mut o, gone), "{gone}");
    }
    let page = at(&mut o, "run");
    assert_eq!((page.left(), page.right()), (sidebar.left(), px(1200.0)));
    assert_eq!((page.top(), page.bottom()), (px(0.0), px(700.0)));
    assert!(drawn(&mut o, "ws-1"), "the rail stays");
    let tree = a11y_tree::tree(o.cx);
    assert_eq!(
        said_with_keys(&tree).as_deref(),
        Some("Run Home, Roles"),
        "what's said as it opens"
    );
    assert_eq!(tree.labelled("Back to #general").role, "Button");
    assert!(tree.has("Heading", "Roles"));
}

/// They have the people here and nothing to run, as before.
#[gpui::test]
fn a_member_gets_the_people_there(cx: &mut TestAppContext) {
    let theirs = vec![workspace("Home", Role::Member, &["general"])];
    let mut o = open(cx, theirs, Vec::new());
    has_everything(&mut o);
    wide(&mut o, 1200.0);
    o.shell(|s, window, cx| s.do_in_workspace(0, Action::Members, window, cx));
    let tree = a11y_tree::tree(o.cx);
    assert_eq!(said_with_keys(&tree).as_deref(), Some("Home, People"));
    let pages = tree.with_role("Tab").into_iter();
    let pages: Vec<_> = pages.filter_map(|n| n.label.clone()).collect();
    assert_eq!(pages, ["People"]);
}

#[gpui::test]
fn every_way_back_leads_to_where_you_were_with_what_youd_written(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    let ways: [(&str, Way); 5] = [
        ("Escape", |o| o.press("escape")),
        ("the keys back", |o| o.press("cmd-[")),
        ("the button", |o| click(o, "run-leave")),
        ("the mouse", |o| mouse_back(o, "run")),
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
        run(&mut o, RunPage::People);
        assert_eq!(on(&mut o), Some(RunPage::People), "{way}");
        back(&mut o);
        assert_eq!(on(&mut o), None, "{way}");
        assert!(drawn(&mut o, "channels"), "{way}: the sidebar");
        assert_eq!(open_channel(&mut o), "#plans", "{way}");
        assert!(writing(&mut o), "{way}: the keys");
        let written = o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
        assert_eq!(written, "half a sent", "{way}");
    }
}

#[gpui::test]
fn a_thread_and_a_page_are_there_again(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Owner, &["general"]);
    let first = message(home.channels[0].id, 1, &person("Ada"), "hello");
    let root = first.id;
    let mut o = open(cx, vec![home], vec![first]);
    wide(&mut o, 1200.0);
    o.shell(|s, window, cx| {
        s.client.pretend_server_has_threads(true);
        let root = s.client.message(root).unwrap().expect("held");
        s.open_thread(&root, window, cx);
    });
    run(&mut o, RunPage::People);
    o.press("escape");
    assert!(o.shell(|s, _, _| s.thread.is_some()), "the thread");
    o.shell(|s, window, cx| {
        s.show_friends(true, s.client.friend_lists(), cx);
        s.open_friends(window, cx);
    });
    run(&mut o, RunPage::People);
    a11y_tree::tree(o.cx).labelled("Back to Friends");
    mouse_back(&mut o, "run");
    assert_eq!(on(&mut o), None);
    assert!(o.shell(|s, _, _| s.friends_open()), "only one back");
}

#[gpui::test]
fn the_rail_and_its_keys_lead_out_of_it(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    let ways: [(&str, Way, &str); 3] = [
        ("another community", |o| click(o, "ws-1"), "#desk"),
        ("its keys", |o| o.press("cmd-1"), "#general"),
        ("the one that's run", |o| click(o, "ws-0"), "#general"),
    ];
    for (way, go, there) in ways {
        run(&mut o, RunPage::People);
        go(&mut o);
        assert_eq!(on(&mut o), None, "{way}");
        assert_eq!(open_channel(&mut o), there, "{way}");
        assert!(writing(&mut o), "{way}");
    }
}

#[gpui::test]
fn search_goes_over_it_and_back_or_leads_out(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    run(&mut o, RunPage::People);
    o.press("cmd-k");
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Search)));
    assert!(drawn(&mut o, "run"), "under it");
    o.press("escape");
    assert!(o.shell(|s, _, cx| s.is_open(Layer::FullPage, cx)));
    assert!(page_has_keys(&mut o));
    // A page picked there is shown in the one that's open.
    let before = o.shell(|s, _, _| s.run_panel().map(|run| run.entity_id()));
    o.press("cmd-k");
    o.cx.simulate_input("webhooks");
    o.press("enter");
    assert_eq!(on(&mut o), Some(RunPage::Webhooks));
    let after = o.shell(|s, _, _| s.run_panel().map(|run| run.entity_id()));
    assert_eq!(before, after);
    o.press("cmd-k");
    o.cx.simulate_input("plans");
    o.press("enter");
    assert_eq!(on(&mut o), None);
    assert_eq!(open_channel(&mut o), "#plans");
    assert!(writing(&mut o));
}

/// One of the two at a time: each leads back to where you were before both.
#[gpui::test]
fn the_settings_and_it_have_each_others_place_and_never_loop(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    run(&mut o, RunPage::Roles);
    o.press(SETTINGS);
    assert!(in_settings(&mut o) && on(&mut o).is_none());
    a11y_tree::tree(o.cx).labelled("Back to #general");
    o.press("escape");
    assert!(!o.shell(|s, _, _| s.has_modal()), "back, not to the other");
    assert!(writing(&mut o));

    o.press(SETTINGS);
    o.press("cmd-k");
    o.cx.simulate_input("webhooks");
    o.press("enter");
    assert_eq!(on(&mut o), Some(RunPage::Webhooks));
    assert!(!in_settings(&mut o));
    a11y_tree::tree(o.cx).labelled("Back to #general");
    // There and back again.
    o.press(SETTINGS);
    run(&mut o, RunPage::People);
    o.press("cmd-[");
    assert!(!o.shell(|s, _, _| s.has_modal()));
    assert!(writing(&mut o));
}

/// Another community's has its place too, and leads back to where you are.
#[gpui::test]
fn another_communitys_leads_back_to_where_you_were(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    run(&mut o, RunPage::Roles);
    o.shell(|s, window, cx| s.do_in_workspace(1, Action::Members, window, cx));
    let tree = a11y_tree::tree(o.cx);
    assert!(tree.has("Region", "Run Work, People"));
    o.press("escape");
    assert!(!o.shell(|s, _, _| s.has_modal()));
    assert_eq!(open_channel(&mut o), "#general");
}

#[gpui::test]
fn a_secret_you_havent_copied_is_asked_about_wherever_you_go(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    type Led = fn(&mut Opened<'_>) -> bool;
    let ways: [(&str, Way, Led); 5] = [
        (
            "the rail",
            |o| click(o, "ws-1"),
            |o| open_channel(o) == "#desk",
        ),
        ("the settings", |o| o.press(SETTINGS), in_settings),
        (
            "a setting",
            |o| {
                o.press("cmd-k");
                o.cx.simulate_input("undo send");
                o.press("enter");
            },
            in_settings,
        ),
        (
            "another community's",
            |o| o.shell(|s, window, cx| s.do_in_workspace(1, Action::Members, window, cx)),
            |o| a11y_tree::tree(o.cx).has("Region", "Run Work, People"),
        ),
        (
            "another page of it",
            |o| o.shell(|s, window, cx| s.run_command(Command::Members, window, cx)),
            |o| on(o) == Some(RunPage::People),
        ),
    ];
    for (way, go, led) in ways {
        o.shell(|s, _, cx| s.switch_workspace(0, cx));
        run(&mut o, RunPage::Webhooks);
        o.shell(|s, _, cx| {
            let run = s.run_panel().expect("open");
            run.update(cx, |run, cx| run.pretend_new_url(cx));
        });
        go(&mut o);
        let asks = a11y_tree::tree(o.cx).one("AlertDialog").label.clone();
        assert_eq!(asks.as_deref(), Some(SECRET), "{way}");
        o.press("escape");
        assert_eq!(on(&mut o), Some(RunPage::Webhooks), "{way}: stayed");
        go(&mut o);
        o.shell(|s, window, cx| s.answered(crate::confirm::Answer::Yes, window, cx));
        o.cx.run_until_parked();
        assert!(led(&mut o), "{way}: went on");
    }
    // The other way: what's in the settings.
    o.shell(|s, window, cx| {
        s.leave_full_page_then(window, cx, |s, window, cx| s.toggle_settings(window, cx))
    });
    o.shell(|s, _, cx| {
        let settings = s.settings_page().expect("open");
        settings.update(cx, crate::settings::show_a_secret);
    });
    run(&mut o, RunPage::People);
    assert_eq!(on(&mut o), None, "asked first");
    o.shell(|s, window, cx| s.answered(crate::confirm::Answer::Yes, window, cx));
    o.cx.run_until_parked();
    assert_eq!(on(&mut o), Some(RunPage::People));
}

#[gpui::test]
fn its_dialogs_are_over_it_and_lead_back_to_it(cx: &mut TestAppContext) {
    let (mut o, both) = home_as(cx, Role::Admin);
    let (home, general) = (both[0].id, both[0].channels[0].id);
    let zed = person("Zed");
    let here = (general, "#general".to_owned());
    let term = Term {
        until: None,
        reason: String::new(),
    };
    let opened = [
        (RunEvent::NewChannel(home), ModalKind::NewItem),
        (RunEvent::EditChannel(general), ModalKind::ChannelEditor),
        (RunEvent::OpenWelcome(home), ModalKind::Welcome),
        (
            RunEvent::Report(ReportSubject::Person {
                workspace: home,
                user: zed.id,
                name: zed.display_name.clone(),
            }),
            ModalKind::Report,
        ),
        (RunEvent::KeepOutFor(zed, here, term), ModalKind::KeepOut),
    ];
    run(&mut o, RunPage::Channels);
    for (what, (event, dialog)) in opened.into_iter().enumerate() {
        emit(&mut o, event);
        assert!(o.shell(|s, _, _| s.modal_is(dialog)), "{what}");
        assert!(drawn(&mut o, "modal-scrim") && drawn(&mut o, "run"));
        o.press("escape");
        assert!(!drawn(&mut o, "modal-scrim"));
        assert_eq!(on(&mut o), Some(RunPage::Channels), "{what}");
        assert!(page_has_keys(&mut o), "{what}");
    }
    // The button that led there has the keys again.
    o.tab_to("New channel…");
    o.press("enter");
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::NewItem)));
    o.press("escape");
    let tree = a11y_tree::tree(o.cx);
    assert_eq!(said_with_keys(&tree).as_deref(), Some("New channel…"));
    // A question too.
    run(&mut o, RunPage::People);
    o.tab_to("Leave workspace");
    o.press("enter");
    a11y_tree::tree(o.cx).one("AlertDialog");
    o.press("escape");
    assert_eq!(on(&mut o), Some(RunPage::People));
    let tree = a11y_tree::tree(o.cx);
    assert_eq!(said_with_keys(&tree).as_deref(), Some("Leave workspace"));
}

/// What's said while it's open is about it, and not what leads elsewhere.
#[gpui::test]
fn what_leads_elsewhere_leaves_it(cx: &mut TestAppContext) {
    let (mut o, both) = home(cx);
    let plans = both[0].channels[1].id;
    run(&mut o, RunPage::People);
    emit(&mut o, RunEvent::OpenDirect(plans));
    assert_eq!(on(&mut o), None);
    assert_eq!(open_channel(&mut o), "#plans");
    // Also from under what's open over it by then.
    run(&mut o, RunPage::People);
    o.press("cmd-k");
    emit(&mut o, RunEvent::OpenDirect(both[0].channels[0].id));
    assert_eq!(on(&mut o), None);
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Search)));
    o.press("escape");
    assert!(!o.shell(|s, _, _| s.has_modal()));
    assert_eq!(open_channel(&mut o), "#general");
}

/// Nothing is left of it on screen: not the page, nor what was asked on it.
#[gpui::test]
fn it_goes_once_you_dont_help_run_the_place(cx: &mut TestAppContext) {
    let (mut o, both) = home_as(cx, Role::Admin);
    let demoted = || {
        let mut now = both.clone();
        now[0].role = Role::Member;
        now
    };
    let over: [(&str, Way); 3] = [
        ("by itself", |_| {}),
        ("asking", |o| {
            o.tab_to("Leave workspace");
            o.press("enter");
        }),
        ("under ⌘K", |o| o.press("cmd-k")),
    ];
    for (how, over) in over {
        now_in(&mut o, both.clone());
        run(&mut o, RunPage::People);
        over(&mut o);
        now_in(&mut o, demoted());
        assert_eq!(on(&mut o), None, "{how}");
        assert!(!drawn(&mut o, "run"), "{how}");
        assert!(o.shell(|s, _, _| s.confirming.is_none()), "{how}");
        let said = toast(&mut o);
        assert_eq!(
            said.as_deref(),
            Some("You no longer help run Home"),
            "{how}"
        );
        o.shell(|s, window, cx| {
            if s.has_modal() {
                s.close_modal(window, cx);
            }
        });
        assert_eq!(open_channel(&mut o), "#general", "{how}");
        o.press("tab");
    }
    // Those who only see the people keep them.
    run(&mut o, RunPage::People);
    now_in(&mut o, demoted());
    assert_eq!(on(&mut o), Some(RunPage::People));
}

#[gpui::test]
fn it_goes_with_its_community(cx: &mut TestAppContext) {
    let (mut o, both) = home(cx);
    let work = vec![both[1].clone()];
    // The one you look at: its page says that it went.
    run(&mut o, RunPage::Channels);
    emit(&mut o, RunEvent::NewChannel(both[0].id));
    now_in(&mut o, work.clone());
    assert!(
        !o.shell(|s, _, _| s.has_modal()),
        "nor the dialog it opened"
    );
    assert!(o.shell(|s, _, _| s.gone.is_some()));

    // Another one: you stay where you are.
    now_in(&mut o, both.clone());
    let desk = both[1].channels[0].id;
    o.shell(|s, _, cx| s.select_channel(desk, cx));
    run(&mut o, RunPage::Roles);
    now_in(&mut o, work);
    assert_eq!(on(&mut o), None);
    assert_eq!(open_channel(&mut o), "#desk");
    assert_eq!(toast(&mut o).as_deref(), Some("You're no longer in Home"));
}

#[gpui::test]
fn it_goes_as_you_sign_out(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    run(&mut o, RunPage::Webhooks);
    o.press("cmd-k");
    o.shell(|s, _, cx| {
        assert!(s.run_panel().is_some(), "under it");
        s.end_session(None, cx);
        assert!(s.run_panel().is_none(), "before the server answers");
    });
    assert!(!drawn(&mut o, "run"));
}

/// Tried out from it, a role leads back to it only while it's yours to run.
#[gpui::test]
fn it_isnt_back_after_a_trial_if_it_isnt_yours_any_more(cx: &mut TestAppContext) {
    for still in [true, false] {
        let (mut o, both) = home(cx);
        run(&mut o, RunPage::Roles);
        let trial = crate::trying_out::Trial {
            workspace: both[0].id,
            standing: Standing::built_in(Role::Member),
            roles: Vec::new(),
            who: "a member".into(),
        };
        emit(&mut o, RunEvent::TryOut(trial));
        assert_eq!(on(&mut o), None, "put aside");
        if !still {
            let mut now = both.clone();
            now[0].role = Role::Member;
            now_in(&mut o, now);
        }
        o.shell(|s, window, cx| s.stop_trying_out(window, cx));
        assert_eq!(on(&mut o), still.then_some(RunPage::Roles));
    }
}

#[gpui::test]
fn its_list_is_there_with_the_sidebar_hidden_and_it_stays_hidden(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    o.press("cmd-shift-b");
    run(&mut o, RunPage::People);
    assert!(at(&mut o, "run-leave").size.width > px(100.0));
    o.press("escape");
    assert!(!drawn(&mut o, "channels"));
}

#[gpui::test]
fn tab_goes_round_the_rail_too(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    run(&mut o, RunPage::People);
    o.tab_to("Workspace Work");
    o.tab_to("Back to #general");
}

#[gpui::test]
fn your_call_is_at_the_foot_of_the_list_and_in_a_small_window_in_the_rail(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    run(&mut o, RunPage::People);
    let bar = at(&mut o, "voice-bar-buttons");
    assert!(
        bar.right() < px(56.0 + 236.0) && bar.top() > px(600.0),
        "{bar:?}"
    );
    assert!(!drawn(&mut o, "rail-call"), "not twice");
    for button in ["Mute", "Leave voice"] {
        assert!(a11y_tree::tree(o.cx).has("Button", button), "{button}");
    }
    // As low and as narrow as it gets.
    o.cx.simulate_resize(size(px(crate::NARROWEST_WINDOW), px(400.0)));
    o.cx.run_until_parked();
    assert!(!drawn(&mut o, "voice-bar-buttons"), "not twice");
    let call = at(&mut o, "rail-call");
    assert!(call.bottom() <= px(400.0), "{call:?}");
    let back = at(&mut o, "run-leave");
    assert!(back.size.width > px(100.0), "{back:?}");
    click(&mut o, "rail-call-room");
    assert_eq!(on(&mut o), None, "back at the call");
}

/// Its card is over the page, and leaves the keys there.
#[gpui::test]
fn a_call_ringing_you_shows_over_it(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    run(&mut o, RunPage::People);
    let ring = IncomingCall {
        channel: ChannelId::new(),
        from: UserId::new(),
        since: time::OffsetDateTime::now_utc(),
    };
    o.shell(|s, _, cx| {
        s.client.pretend_rings(vec![ring]);
        cx.notify();
    });
    let accept = format!("ring-accept-{}", ring.channel);
    assert!(o.cx.debug_bounds(accept.leak()).is_some());
    assert_eq!(on(&mut o), Some(RunPage::People));
    assert!(page_has_keys(&mut o));
}
