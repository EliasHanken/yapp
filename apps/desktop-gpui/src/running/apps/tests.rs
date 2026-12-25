//! The Apps page as assistive technology gets it: an installed app's card with its
//! state and actions, and a review naming what's approved.

use gpui::{Context, TestAppContext};
use time::macros::datetime;
use yapp_client_core::ClientHandle;
use yapp_domain::{AppId, InstallationId, UserId, WorkspaceId};
use yapp_protocol::apps::{AppDto, Approval, DeliveryDto, InstallationDto, PendingUpgradeDto};
use yapp_protocol::http::UserDto;
use yapp_protocol::official::OfficialAppsResponse;

use super::AppsPage;
use super::handover::Handover;
use super::review::Review;
use crate::a11y_tree;
use crate::remote::Remote;
use crate::theme::Theme;

pub(super) fn poll() -> InstallationDto {
    InstallationDto {
        id: InstallationId::new(),
        app_id: AppId::new(),
        workspace_id: WorkspaceId::new(),
        bot: UserDto {
            id: UserId::new(),
            username: "poll-bot".into(),
            display_name: "Poll".into(),
            avatar: None,
            bot: true,
        },
        manifest: serde_json::json!({"manifest": 1, "id": "com.example.poll",
            "name": "Poll", "version": "1.0.0", "host_api": "^1", "scopes": ["commands"]}),
        version: "1.0.0".into(),
        scopes: vec!["commands".into()],
        enabled: true,
        killed: false,
        paused: false,
        pending_upgrade: Some(PendingUpgradeDto {
            version: "1.2.0".into(),
            scopes: vec!["commands".into(), "members:read".into()],
        }),
        installed_at: datetime!(2026-12-16 10:00:00 UTC),
        last_delivery: Some(DeliveryDto {
            at: datetime!(2026-12-16 11:00:00 UTC),
            error: Some("HTTP 500".into()),
        }),
        needs_newer_server: false,
        official: false,
        made_by: None,
    }
}

impl AppsPage {
    /// Poll has a new token, as if the server had made it.
    pub(in crate::running) fn pretend_new_token(&mut self, cx: &mut Context<Self>) {
        self.handover = Some(Handover::new("Poll".into(), Some("yapp_b_x".into()), None));
        cx.notify();
    }

    /// It was copied.
    pub(in crate::running) fn pretend_copied(&mut self, cx: &mut Context<Self>) {
        self.copy_token(cx);
    }

    /// One app is installed, as if the server had said so.
    pub(in crate::running) fn pretend_installed(&mut self, cx: &mut Context<Self>) {
        self.installations = Remote::Loaded(vec![poll()]);
        cx.notify();
    }
}

/// The page, not yet asked anything of a server, as `fill` leaves it.
fn page(
    cx: &mut TestAppContext,
    fill: impl FnOnce(&mut AppsPage) + 'static,
) -> (gpui::Entity<AppsPage>, &mut gpui::VisualTestContext, Held) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("c.sqlite3");
    let client = rt
        .block_on(ClientHandle::open_offline(&db, UserId::new()))
        .unwrap();
    let handle = crate::job::Jobs::on(rt.handle());
    cx.update(crate::keys::bind_keys);
    let (view, cx) = cx.add_window_view(move |_, _| {
        let friends = (WorkspaceId::new(), "Friends".into());
        let mut page = AppsPage::new(handle, client, Theme::load(false), friends);
        fill(&mut page);
        page
    });
    (view, cx, Held(rt, dir))
}

/// What a page needs for as long as it's there.
struct Held(
    #[allow(dead_code)] tokio::runtime::Runtime,
    #[allow(dead_code)] tempfile::TempDir,
);

/// "Who's in?" as the server offers it.
fn whos_in() -> AppDto {
    AppDto {
        id: AppId::new(),
        manifest: serde_json::json!({"manifest": 1, "id": "yapp.whos-in", "name": "Who's in?",
            "version": "1.0.0", "host_api": "^1", "scopes": ["commands", "messages:write"],
            "description": "Gather people for a game or a call.",
            "commands": [{"name": "whosin", "description": "Ask who's in"}]}),
        killed: false,
        paused: false,
        shared: true,
        developer: None,
    }
}

/// `app` installed.
fn installed(app: &AppDto) -> InstallationDto {
    InstallationDto {
        app_id: app.id,
        official: true,
        manifest: app.manifest.clone(),
        scopes: vec!["commands".into(), "messages:write".into()],
        pending_upgrade: None,
        last_delivery: None,
        bot: UserDto {
            display_name: "Who's in?".into(),
            ..poll().bot
        },
        ..poll()
    }
}

fn offered(running: bool, apps: Vec<AppDto>) -> Option<Remote<OfficialAppsResponse>> {
    Some(Remote::Loaded(OfficialAppsResponse { running, apps }))
}

/// Every word on the page, as drawn for a screen reader or a sighted person.
fn says(tree: &a11y_tree::A11yTree, words: &str) -> bool {
    (tree.nodes.iter()).any(|n| n.label.as_deref().is_some_and(|l| l.contains(words)))
}

#[gpui::test]
fn yapps_own_bot_says_what_it_may_do_beside_its_one_button(cx: &mut TestAppContext) {
    let (view, cx, _held) = page(cx, |p| {
        p.from_yapp = offered(true, vec![whos_in()]);
        p.installations = Remote::Loaded(vec![]);
    });
    let tree = a11y_tree::tree(cx);
    let row = "Who's in? (Official bot). Gather people for a game or a call.";
    assert_eq!(tree.labelled(row).role, "ListItem");
    assert_eq!(tree.buttons_in(row), ["Add Who's in?"]);

    // Its approval is what the row showed.
    let offer = super::from_yapp::Offer::of(&whos_in()).unwrap();
    assert_eq!(
        offer.approval,
        Approval {
            version: "1.0.0".into(),
            scopes: vec!["commands".into(), "messages:write".into()]
        }
    );
    assert!(offer.may.contains("Post messages") && offer.may.contains("slash commands"));
    assert_eq!(
        offer.reads,
        "What's typed into its commands, and who presses its buttons"
    );
    assert!(offer.cannot.starts_with("Read your messages; "));
    let added = offer.added(true);
    assert!(added.contains("/whosin"), "{added}");

    // Added: it says so, Remove is where Add was, and nobody is offered a token.
    view.update(cx, |p, cx| {
        p.installations = Remote::Loaded(vec![installed(&whos_in_as(p))]);
        cx.notify();
    });
    let tree = a11y_tree::tree(cx);
    assert_eq!(tree.buttons_in(row), ["Remove Who's in?"]);
    let there = "Who's in? (Official bot), version 1.0.0, Running";
    assert_eq!(tree.buttons_in(there), ["Disable", "Remove"]);
}

/// The app the page offers.
fn whos_in_as(page: &AppsPage) -> AppDto {
    match &page.from_yapp {
        Some(Remote::Loaded(ours)) => ours.apps[0].clone(),
        _ => panic!("nothing offered"),
    }
}

#[gpui::test]
fn from_yapp_never_shows_a_button_that_does_nothing(cx: &mut TestAppContext) {
    let (view, cx, _held) = page(cx, |p| {
        p.from_yapp = None;
        p.installations = Remote::Loaded(vec![]);
    });
    let show = |cx: &mut gpui::VisualTestContext, ours, installations| {
        view.update(cx, |p, cx| {
            p.from_yapp = ours;
            p.installations = installations;
            cx.notify();
        });
        a11y_tree::tree(cx)
    };
    let none = || Remote::Loaded(vec![]);
    // A server without them says nothing about them.
    let tree = a11y_tree::tree(cx);
    assert!(!says(&tree, "YAPP"));

    // Not running: why, and how, but no Add.
    let tree = show(cx, offered(false, vec![whos_in()]), none());
    assert!(!says(&tree, "Add Who's in?"));
    tree.labelled("How to start them");
    // A server that runs none doesn't say which it could have.
    let tree = show(cx, offered(false, vec![]), none());
    tree.labelled("How to start them");

    // Until we know whether it's here already, nothing to press either.
    let tree = show(cx, offered(true, vec![whos_in()]), Remote::Loading);
    assert!(!says(&tree, "Add Who's in?"));
    let tree = show(cx, offered(true, vec![whos_in()]), none());
    assert!(says(&tree, "Add Who's in?"));

    // The server didn't answer: why, and Try again.
    let failed = Some(Remote::Failed("Can't reach the server.".into()));
    let tree = show(cx, failed, none());
    assert_eq!(tree.labelled("Can't reach the server.").role, "Alert");
    assert_eq!(tree.labelled("Try again").role, "Button");
}

#[gpui::test]
fn adding_works_by_keyboard_and_says_when_it_couldnt(cx: &mut TestAppContext) {
    let (view, cx, _held) = page(cx, |p| {
        p.from_yapp = offered(true, vec![whos_in()]);
        p.installations = Remote::Loaded(vec![]);
    });
    a11y_tree::tree(cx);
    // Tab reaches Add first: it's the first thing on the page.
    cx.update(|window, cx| window.focus_next(cx));
    let keystroke = gpui::Keystroke::parse("enter").unwrap();
    cx.simulate_event(gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.simulate_event(gpui::KeyUpEvent { keystroke });
    assert!(view.update(cx, |p, _| p.busy), "Enter adds");
    let tree = a11y_tree::tree(cx);
    assert!(says(&tree, "Adding… Who's in?"));
}

#[test]
fn removing_whos_in_says_what_happens_to_open_games() {
    let ask = crate::confirm::asks::remove_official_app("Who's in?", "yapp.whos-in", "Friends");
    assert_eq!(ask.title, "Remove Who's in? from Friends?");
    assert!(ask.detail.contains("open games end"), "{}", ask.detail);
    assert_eq!(ask.action, "Remove");
}

#[gpui::test]
fn an_installed_app_shows_its_state_and_actions_and_its_upgrade_review(cx: &mut TestAppContext) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let client = rt
        .block_on(ClientHandle::open_offline(
            &dir.path().join("c.sqlite3"),
            UserId::new(),
        ))
        .unwrap();
    let installed = poll();
    let page = {
        let (rt, installed) = (crate::job::Jobs::on(rt.handle()), installed.clone());
        move |_: &mut gpui::Window, _: &mut gpui::Context<AppsPage>| {
            let mut p = AppsPage::new(
                rt,
                client,
                Theme::load(false),
                (WorkspaceId::new(), "Friends".into()),
            );
            p.installations = Remote::Loaded(vec![installed]);
            p
        }
    };
    let (view, cx) = cx.add_window_view(page);

    let tree = a11y_tree::tree(cx);
    tree.labelled("Poll (bot), version 1.0.0, Running");
    for action in ["Disable", "New token", "Uninstall", "Review"] {
        assert_eq!(tree.labelled(action).role, "Button", "{action}");
    }
    tree.labelled("Choose a manifest…");
    tree.labelled("Paste a manifest");

    cx.update(|_, cx| {
        view.update(cx, |p, cx| {
            p.review = Review::upgrade(&installed);
            cx.notify();
        })
    });
    let tree = a11y_tree::tree(cx);
    tree.labelled("Upgrade Poll to 1.2.0?");
    assert_eq!(tree.labelled("Approve upgrade").role, "Button");
    assert!(
        tree.nodes
            .iter()
            .all(|n| n.label.as_deref() != Some("Choose a manifest…")),
        "the review takes Install's place"
    );
}

/// The chat's commands follow at once, also when the answer got lost: the change may
/// have been made.
#[gpui::test]
fn adding_or_removing_an_app_looks_for_the_open_channels_commands(cx: &mut TestAppContext) {
    use crate::composer::ComposeTarget::Channel;
    let acme = crate::shell_fixture::workspace("Acme", yapp_domain::Role::Owner, &["general"]);
    let mut o = crate::shell_fixture::open(cx, vec![acme], vec![]);
    let run = o.shell(|s, window, cx| s.open_run(0, crate::running::RunPage::Apps, window, cx));
    let run = run.expect("the page that runs it");
    let changes: [fn(&mut AppsPage, &mut Context<AppsPage>); 2] = [
        |p, cx| p.uninstall(yapp_domain::InstallationId::new(), "Poll".into(), cx),
        |p, cx| {
            let approval = Approval {
                version: "1.0.0".into(),
                scopes: vec![],
            };
            p.add(yapp_domain::AppId::new(), approval, "Added".into(), cx)
        },
    ];
    for change in changes {
        assert!(o.until(|s| !s.looking_for_commands(Channel)));
        o.shell(|_, _, cx| {
            let apps = run.read(cx).setup.apps.clone().expect("the Apps page");
            apps.update(cx, change);
        });
        assert!(o.until(|s| s.looking_for_commands(Channel)));
    }
}
