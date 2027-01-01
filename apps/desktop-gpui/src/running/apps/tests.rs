//! The Apps page as assistive technology gets it: an installed app's card with its
//! state and actions, and a review naming what's approved.

use gpui::{Context, TestAppContext};
use time::macros::datetime;
use yapp_client_core::ClientHandle;
use yapp_domain::{AppId, InstallationId, UserId, WorkspaceId};
use yapp_protocol::apps::{
    AppActionDto, AppDto, Approval, DeliveryDto, InstallationDto, PendingUpgradeDto,
};
use yapp_protocol::http::UserDto;
use yapp_protocol::official::OfficialAppsResponse;

use super::AppsPage;
use super::handover::Handover;
use super::review::Review;
use crate::a11y_tree;
use crate::form::testing::ClosesWindow;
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
            actions: Vec::new(),
            needs_newer_server: false,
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
    let (view, cx) = cx.add_window_view(move |_, cx| {
        let friends = (WorkspaceId::new(), "Friends".into());
        let mut page = AppsPage::new(handle, client, Theme::load(false), friends, cx);
        fill(&mut page);
        page
    });
    let held = Held(ClosesWindow::of(cx), rt, dir);
    (view, cx, held)
}

/// What a page needs for as long as it's there.
struct Held(
    #[allow(dead_code)] ClosesWindow,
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
            scopes: vec!["commands".into(), "messages:write".into()],
            actions: Vec::new(),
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
    let there = "Who's in? (Official bot), version 1.0.0, On";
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
        move |_: &mut gpui::Window, cx: &mut gpui::Context<AppsPage>| {
            let mut p = AppsPage::new(
                rt,
                client,
                Theme::load(false),
                (WorkspaceId::new(), "Friends".into()),
                cx,
            );
            p.installations = Remote::Loaded(vec![installed]);
            p
        }
    };
    let (view, cx) = cx.add_window_view(page);

    let tree = a11y_tree::tree(cx);
    tree.labelled("Poll (bot), version 1.0.0, On");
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

/// The approval is for what's on this card, so all of it is there, by sight and by ear.
#[gpui::test]
fn a_review_names_what_the_app_asks_a_yes_for(cx: &mut TestAppContext) {
    let action = |id: &str, title: &str| AppActionDto {
        id: id.into(),
        title: title.into(),
    };
    let mut waits = poll();
    waits.manifest["actions"] = serde_json::json!([{"id": "greet", "title": "Say hello"},
        {"id": "stop", "title": "Stop it"}]);
    let pending = waits.pending_upgrade.as_mut().unwrap();
    pending.actions = vec![
        action("greet", "Delete it all"),
        action("restart", "Restart it"),
    ];
    let review = Review::upgrade(&waits);
    let (view, cx, _held) = page(cx, move |p| {
        p.installations = Remote::Loaded(vec![waits]);
        p.review = review;
    });
    let tree = a11y_tree::tree(cx);
    assert!(tree.has("List", "It will ask for a yes to"));
    for line in [
        "Delete it all, greet, changed, before: Say hello",
        "Restart it, restart, new",
    ] {
        assert!(tree.has("ListItem", line), "{line}");
    }
    assert!(tree.has("Note", "No longer asks for a yes to: Stop it"));
    assert_eq!(tree.labelled("Approve upgrade").role, "Button");

    // One the server can't read in full isn't all there, so there's nothing to press.
    view.update(cx, |p, cx| {
        p.review.as_mut().unwrap().needs_newer_server = true;
        cx.notify();
    });
    let tree = a11y_tree::tree(cx);
    assert!(says(&tree, "Whoever runs the server has to update it"));
    assert!(!says(&tree, "Approve upgrade"));
    tree.labelled("Cancel");
}

#[gpui::test]
fn an_upgrade_is_approved_by_keyboard(cx: &mut TestAppContext) {
    let review = Review::upgrade(&poll());
    let (view, cx, _held) = page(cx, |p| {
        p.installations = Remote::Loaded(vec![]);
        p.review = review;
    });
    a11y_tree::tree(cx);
    // The review stands in Install's place, and Approve is its first button.
    cx.update(|window, cx| window.focus_next(cx));
    let keystroke = gpui::Keystroke::parse("enter").unwrap();
    cx.simulate_event(gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.simulate_event(gpui::KeyUpEvent { keystroke });
    assert!(view.update(cx, |p, _| p.busy), "Enter approves");
}

/// A bot of YAPP's own is added with one press, so its row says it all.
#[test]
fn an_offer_names_what_it_asks_a_yes_for() {
    let mut app = whos_in();
    app.manifest["scopes"] = serde_json::json!(["asks", "commands", "messages:write"]);
    app.manifest["actions"] = serde_json::json!([{"id": "start", "title": "Start the game"}]);
    let offer = super::from_yapp::Offer::of(&app).unwrap();
    assert_eq!(
        offer.asks.as_deref(),
        Some("For a yes to: Start the game (start)")
    );
    assert_eq!(offer.approval.actions[0].title, "Start the game");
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
                actions: Vec::new(),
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

/// Whoever had the server make an app starts it; whoever manages apps lets it write.
#[gpui::test]
fn an_app_made_here_is_started_by_its_maker_and_let_write_by_any_admin(cx: &mut TestAppContext) {
    let (view, cx, _held) = page(cx, |p| {
        p.client.pretend_server_makes_apps(true);
        p.installations = Remote::Loaded(vec![poll()]);
    });
    let card = "Poll (bot), version 1.0.0, On";
    let made_by = |cx: &mut gpui::VisualTestContext, maker: Option<UserId>, scopes: &[&str]| {
        view.update(cx, |p, cx| {
            let made = InstallationDto {
                made_by: maker,
                pending_upgrade: None,
                scopes: scopes.iter().map(|s| s.to_string()).collect(),
                ..poll()
            };
            p.installations = Remote::Loaded(vec![made]);
            cx.notify();
        });
        let tree = a11y_tree::tree(cx);
        let box_ = tree.nodes.iter().find(|n| n.role == "CheckBox");
        let ticked = box_.map(|n| (n.label.clone().unwrap(), n.toggled.clone().unwrap()));
        (tree.buttons_in(card).join(", "), ticked)
    };
    let me = view.read_with(cx, |p, _| p.client.user_id());
    let ticked = |on: &str| Some((super::making::WRITES.to_owned(), on.to_owned()));
    let theirs = "Disable, New token, Uninstall".to_owned();
    let yours = "Disable, How to start it: Poll, Uninstall".to_owned();
    assert_eq!(made_by(cx, None, &["widgets"]), (theirs.clone(), None));
    let other = Some(UserId::new());
    assert_eq!(made_by(cx, other, &["widgets"]), (theirs, ticked("False")));
    let both = ["messages:write", "widgets"];
    assert_eq!(made_by(cx, Some(me), &both), (yours, ticked("True")));

    // Where the way to make one isn't shown, neither is the box.
    view.update(cx, |p, _| p.client.pretend_server_makes_apps(false));
    assert_eq!(made_by(cx, other, &["widgets"]).1, None);
}

#[test]
fn uninstalling_one_made_here_says_it_may_be_gone_for_good() {
    let made = crate::confirm::asks::uninstall_app("Thursday", "Friends", true);
    assert!(made.detail.contains("gone for good"), "{}", made.detail);
    let brought = crate::confirm::asks::uninstall_app("Poll", "Friends", false);
    assert!(brought.detail.contains("Installing it again"));
}

#[gpui::test]
fn making_your_own_is_for_who_may_and_the_way_back_has_the_keys(cx: &mut TestAppContext) {
    let (view, cx, _held) = page(cx, |p| p.installations = Remote::Loaded(vec![]));
    let offered = |cx: &mut gpui::VisualTestContext, server, channels, registers| {
        view.update(cx, |p, cx| {
            p.client.pretend_server_makes_apps(server);
            (p.manages_channels, p.registers) = (channels, registers);
            cx.notify();
        });
        says(&a11y_tree::tree(cx), "Make your own")
    };
    assert!(!offered(cx, false, true, true));
    assert!(!offered(cx, true, false, true));
    assert!(!offered(cx, true, true, false));
    assert!(offered(cx, true, true, true));

    view.update(cx, |p, cx| p.make(None, cx));
    let tree = a11y_tree::tree(cx);
    assert!(says(&tree, "What's it called?") && !says(&tree, "Choose a manifest"));
    let on_name = tree
        .nodes
        .iter()
        .find(|n| Some(&n.key) == tree.focus.as_ref());
    let on_name = on_name.and_then(|n| n.label.as_deref());
    assert_eq!(on_name, Some("What's it called?"));
    assert_eq!(
        view.read_with(cx, |p, cx| p.inner_page(cx)).as_deref(),
        Some("Make your own")
    );
    view.update(cx, |p, cx| p.go_back(cx));
    a11y_tree::tree(cx);
    let back = cx.update(|window, cx| view.read(cx).make_button.is_focused(window));
    assert!(back);
}

/// A bot that answers has a page of its own, with how it is on it.
#[gpui::test]
fn a_bot_you_made_is_opened_from_its_card_and_goes_with_its_page(cx: &mut TestAppContext) {
    let (view, cx, _held) = page(cx, |p| {
        p.client.pretend_server_makes_apps(true);
        p.client.pretend_server_makes_bots(true);
        (p.manages_channels, p.registers) = (true, true);
        let mut made = poll();
        made.made_by = Some(p.client.user_id());
        // The server leaves its command out while it's tried.
        made.manifest.as_object_mut().unwrap().remove("commands");
        made.scopes = vec!["commands".into()];
        p.installations = Remote::Loaded(vec![made]);
    });
    let tree = a11y_tree::tree(cx);
    let buttons = tree.buttons_in("Poll (bot), version 1.0.0, On").join(", ");
    assert!(buttons.contains("Open its page"), "{buttons}");

    let id = view.update(cx, |p, cx| {
        let made = p.installations.loaded().unwrap()[0].clone();
        p.start(made.id, "Poll".into(), super::kind_of(&made), cx);
        made.id
    });
    assert!(says(&a11y_tree::tree(cx), "Uninstall Poll"));
    // A no is said where they are, and once it's gone so is its page.
    let refused = Err("Can't reach the server.".to_owned());
    view.update(cx, |p, cx| p.its_page_hears(id, &refused, cx));
    assert!(says(&a11y_tree::tree(cx), "Can't reach the server."));
    view.update(cx, |p, cx| p.its_page_hears(id, &Ok("Gone.".into()), cx));
    assert!(view.read_with(cx, |p, cx| p.inner_page(cx)).is_none());
}

/// The server may have made it all the same.
#[gpui::test]
fn going_back_while_its_being_made_looks_again(cx: &mut TestAppContext) {
    let (view, cx, _held) = page(cx, |p| p.client.pretend_server_makes_apps(true));
    let mut reloads_after = |asking: bool| {
        view.update(cx, |p, cx| {
            p.make(None, cx);
            let (making, _) = p.making.as_ref().unwrap();
            if asking {
                making.update(cx, |making, cx| making.pretend_asking(cx));
            }
            let before = p.reloads;
            p.go_back(cx);
            p.reloads - before
        })
    };
    assert_eq!(reloads_after(false), 0);
    assert_eq!(reloads_after(true), 1);
}
