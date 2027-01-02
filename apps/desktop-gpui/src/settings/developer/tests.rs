//! The Developer page as assistive technology and the keyboard get it: the list's
//! states, an app's page in named cards, Pause and Resume, Add to a workspace through the
//! scope review, the log's pages, and a new webhook secret offered to copy once and
//! never drawn.
//!
//! The client is offline, on a runtime with no threads of its own: a page's jobs run
//! only when [`run_jobs_until`] runs them, on the test's thread (#332's pattern).

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, TestAppContext, VisualTestContext, Window, div,
};
use serde_json::json;
use time::macros::datetime;
use yapp_client_core::ClientHandle;
use yapp_domain::{AppId, InstallationId, UserId, WorkspaceId};
use yapp_protocol::apps::{
    AppDto, AppLogEntryDto, AppLogKind, AppLogOutcome, AppLogResponse, DeliveryDto,
    DeveloperInstallationDto, WebhookSecretResponse,
};

use super::{DeveloperEvent, DeveloperPage};
use crate::a11y_tree::{self, A11yTree};
use crate::form;
use crate::remote::Remote;
use crate::theme::Theme;

/// A stand-in shaped like the real thing, never a real secret.
pub(super) const SECRET: &str = "yapp_whsec_test-secret-not-real";

/// A client with an empty cache and no network, on a runtime with no threads: its jobs
/// wait for [`run_jobs_until`]. Keep all three for the length of the test.
fn offline_client() -> (tokio::runtime::Runtime, ClientHandle, tempfile::TempDir) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    let dir = tempfile::tempdir().expect("a folder");
    let client = rt
        .block_on(ClientHandle::open_offline(
            &dir.path().join("cache.db"),
            UserId::new(),
        ))
        .expect("an offline client");
    (rt, client, dir)
}

/// Run `rt`'s jobs, then the tasks waiting on them, until `done` says so or about a
/// second has passed; both here, on the test's thread.
fn run_jobs_until(
    rt: &tokio::runtime::Runtime,
    cx: &mut VisualTestContext,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) -> bool {
    for _ in 0..200 {
        cx.run_until_parked();
        if done(cx) {
            return true;
        }
        rt.block_on(async { tokio::time::sleep(std::time::Duration::from_millis(5)).await });
    }
    false
}

pub(super) fn dice(paused: bool, killed: bool, shared: bool) -> AppDto {
    AppDto {
        id: AppId::new(),
        manifest: json!({"manifest": 1, "id": "alice.dice", "name": "Dice",
            "version": "1.2.0", "host_api": "^1", "description": "Rolls dice",
            "scopes": ["messages:write"]}),
        killed,
        paused,
        shared,
        developer: None,
    }
}

fn installed_in(name: Option<&str>) -> DeveloperInstallationDto {
    DeveloperInstallationDto {
        id: InstallationId::new(),
        workspace_id: WorkspaceId::new(),
        workspace_name: name.map(str::to_owned),
        version: "1.2.0".into(),
        enabled: true,
        killed: false,
        paused: false,
        pending_version: None,
        installed_at: datetime!(2026-12-20 09:00:00 UTC),
        last_delivery: Some(DeliveryDto {
            at: datetime!(2026-12-21 10:00:00 UTC),
            error: None,
        }),
    }
}

fn delivered(id: i64) -> AppLogEntryDto {
    AppLogEntryDto {
        id,
        at: datetime!(2026-12-21 10:00:00 UTC),
        kind: AppLogKind::Delivery,
        installation_id: InstallationId::new(),
        workspace_id: WorkspaceId::new(),
        workspace_name: Some("Friends".into()),
        what: "message.created".into(),
        outcome: AppLogOutcome::Delivered,
        status: None,
        error: None,
        detail: None,
        latency_ms: Some(120),
        attempt: Some(1),
    }
}

/// The page inside a focus trap, as Settings holds it.
struct Host {
    page: Entity<DeveloperPage>,
    focus: FocusHandle,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        form::trap_focus(div().id("host"), &self.focus).child(self.page.clone())
    }
}

struct Page<'a> {
    view: Entity<DeveloperPage>,
    host: Entity<Host>,
    cx: &'a mut VisualTestContext,
    rt: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

/// The page, set up by `setup` (nothing fetched: the runtime isn't driven).
fn page(
    cx: &mut TestAppContext,
    setup: impl FnOnce(&mut DeveloperPage, &mut Context<DeveloperPage>) + 'static,
) -> Page<'_> {
    cx.update(crate::keys::bind_keys);
    let (rt, client, dir) = offline_client();
    let handle = crate::job::Jobs::on(rt.handle());
    let (host, cx) = cx.add_window_view(move |_, cx| {
        let page = cx.new(|cx| {
            let mut p = DeveloperPage::new(handle, client, Theme::load(false), cx);
            setup(&mut p, cx);
            p
        });
        Host {
            page,
            focus: cx.focus_handle(),
        }
    });
    let view = host.read_with(cx, |h, _| h.page.clone());
    Page {
        view,
        host,
        cx,
        rt,
        _dir: dir,
    }
}

/// Dice's page, with two workspaces it's in, a page of its log with more to come, and
/// one workspace you run to add it to.
fn dice_page(app: AppDto) -> impl FnOnce(&mut DeveloperPage, &mut Context<DeveloperPage>) {
    move |p, cx| {
        let id = app.id;
        p.apps = Remote::Loaded(vec![app]);
        p.open = Some(id);
        p.installations = Remote::Loaded(vec![installed_in(Some("Friends")), installed_in(None)]);
        p.log.rows = Remote::Loaded(vec![delivered(9), delivered(8)]);
        p.log.next_before = Some(8);
        p.set_workspaces(vec![(WorkspaceId::new(), "Dice test".into())], cx);
    }
}

fn labels(tree: &A11yTree, role: &str) -> Vec<String> {
    tree.with_role(role)
        .iter()
        .filter_map(|n| n.label.clone())
        .collect()
}

fn has_label(tree: &A11yTree, label: &str) -> bool {
    tree.nodes.iter().any(|n| n.label.as_deref() == Some(label))
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let at = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} drawn"));
    cx.simulate_click(at.center(), gpui::Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn the_list_says_it_is_loading_then_offers_each_app(cx: &mut TestAppContext) {
    let p = page(cx, |_, _| {});
    a11y_tree::tree(p.cx);
    p.cx.executor().advance_clock(crate::ui::waiting::SLOW);
    p.cx.run_until_parked();
    let tree = a11y_tree::tree(p.cx);
    assert_eq!(tree.labelled("Loading your apps…").role, "Status");

    let (working, paused) = (dice(false, false, false), dice(true, false, true));
    let open = working.id;
    p.view.update(p.cx, |pg, cx| {
        pg.apps = Remote::Loaded(vec![working, paused]);
        cx.notify();
    });
    let tree = a11y_tree::tree(p.cx);
    assert_eq!(
        labels(&tree, "Button")[..2],
        [
            "Dice, alice.dice, version 1.2.0, Working, private",
            "Dice, alice.dice, version 1.2.0, Paused, shared"
        ]
    );
    assert_eq!(tree.labelled("Your apps").role, "List");

    click(p.cx, "developer-app-0");
    assert_eq!(p.view.read_with(p.cx, |pg, _| pg.open), Some(open));
    let tree = a11y_tree::tree(p.cx);
    assert_eq!(
        tree.labelled("Dice, alice.dice, version 1.2.0, Working")
            .role,
        "Group"
    );
}

#[gpui::test]
fn no_apps_yet_points_to_the_cli_or_says_only_admins_may(cx: &mut TestAppContext) {
    let p = page(cx, |pg, _| pg.apps = Remote::Loaded(Vec::new()));
    let tree = a11y_tree::tree(p.cx);
    let empty = tree.one("Group");
    let said = empty.label.clone().unwrap_or_default();
    assert!(
        said.starts_with("No apps yet. ") && said.contains("yapp-cli app new"),
        "{said}"
    );

    p.view.update(p.cx, |pg, cx| {
        pg.may_register = Some(false);
        cx.notify();
    });
    let tree = a11y_tree::tree(p.cx);
    assert!(has_label(
        &tree,
        "No apps yet. This server lets only its admins make apps."
    ));
}

#[gpui::test]
fn a_list_that_failed_says_why_and_offers_try_again(cx: &mut TestAppContext) {
    let p = page(cx, |pg, _| {
        pg.apps = Remote::Failed("Can't reach the server.".into())
    });
    let tree = a11y_tree::tree(p.cx);
    assert_eq!(
        tree.one("Alert").label.as_deref(),
        Some("Can't reach the server.")
    );
    assert_eq!(tree.labelled("Try again").role, "Button");
}

#[gpui::test]
fn an_apps_page_comes_in_named_cards_with_its_controls(cx: &mut TestAppContext) {
    let p = page(cx, dice_page(dice(false, false, false)));
    let tree = a11y_tree::tree(p.cx);
    for card in [
        "Status",
        "What it may do",
        "Workspaces",
        "Deliveries",
        "Webhook secret",
    ] {
        assert_eq!(tree.labelled(card).role, "Group", "{card}");
    }
    for button in [
        "Pause",
        "Review",
        "Refresh",
        "Show older",
        "New webhook secret",
    ] {
        assert_eq!(tree.labelled(button).role, "Button", "{button}");
    }
    assert_eq!(tree.labelled("Who can add it").role, "RadioGroup");
    assert_eq!(tree.labelled("Show").role, "RadioGroup");
    assert_eq!(
        tree.labelled("Workspace").value.as_deref(),
        Some("Dice test")
    );

    let mut places = labels(&tree, "ListItem");
    let may = places.remove(0);
    assert_eq!(may, "Post messages, and edit and delete its own");
    assert!(
        places[0].starts_with("Friends, Working, version 1.2.0, Last delivery "),
        "{places:?}"
    );
    assert!(
        places[1].starts_with("Another workspace, Working"),
        "a stranger's workspace stays unnamed: {places:?}"
    );
    assert!(
        places[2].ends_with(", Friends, message.created delivered in 120 ms"),
        "{places:?}"
    );
    let tests: Vec<_> = labels(&tree, "Button")
        .into_iter()
        .filter(|l| l.starts_with("Send test event"))
        .collect();
    assert_eq!(
        tests,
        [
            "Send test event to Friends",
            "Send test event to Another workspace"
        ],
        "one per workspace it's in, named by it"
    );
}

#[gpui::test]
fn a_paused_or_switched_off_app_says_so_and_offers_resume(cx: &mut TestAppContext) {
    {
        let p = page(cx, dice_page(dice(true, false, false)));
        let tree = a11y_tree::tree(p.cx);
        tree.labelled("Dice, alice.dice, version 1.2.0, Paused");
        assert_eq!(tree.labelled("Resume").role, "Button");
        assert!(!has_label(&tree, "Review"), "can't be added while paused");
    }
    let p = page(cx, dice_page(dice(true, true, false)));
    let tree = a11y_tree::tree(p.cx);
    tree.labelled("Dice, alice.dice, version 1.2.0, Switched off by this server's admin");
    tree.explains(&[
        "This server's admin switched it off everywhere. Only they can switch it back on.",
        "Rolls dice",
    ]);
    assert!(!has_label(&tree, "Review"));
}

#[gpui::test]
fn pause_toggles_and_a_refusal_leaves_it_as_it_was(cx: &mut TestAppContext) {
    let app = dice(false, false, false);
    let p = page(cx, dice_page(app.clone()));

    // Offline, the client refuses: the page says why and Pause stays Pause.
    click(p.cx, "developer-pause");
    let view = p.view.clone();
    assert!(run_jobs_until(&p.rt, p.cx, |cx| {
        view.read_with(cx, |pg, _| pg.notice.is_some() && !pg.busy)
    }));
    let tree = a11y_tree::tree(p.cx);
    assert_eq!(
        tree.one("Alert").label.as_deref(),
        Some("The server doesn't support this yet. Is it running the latest version?")
    );
    assert!(has_label(&tree, "Pause"));

    // The server's answer: paused, then resumed.
    let paused = AppDto {
        paused: true,
        ..app.clone()
    };
    p.view.update(p.cx, |pg, cx| pg.changed(paused, cx));
    let tree = a11y_tree::tree(p.cx);
    assert_eq!(tree.labelled("Resume").role, "Button");
    let said = labels(&tree, "Status");
    assert!(
        said.iter().any(|l| l.starts_with("Dice is paused: ")),
        "{said:?}"
    );

    p.view.update(p.cx, |pg, cx| pg.changed(app, cx));
    let tree = a11y_tree::tree(p.cx);
    assert!(has_label(&tree, "Pause"));
    assert!(has_label(&tree, "Dice is working again."));
}

#[gpui::test]
fn adding_to_a_workspace_shows_the_scope_review(cx: &mut TestAppContext) {
    let p = page(cx, dice_page(dice(false, false, false)));
    click(p.cx, "developer-review");
    let tree = a11y_tree::tree(p.cx);
    assert_eq!(tree.labelled("Install Dice 1.2.0?").role, "Group");
    assert_eq!(tree.labelled("Approve and install").role, "Button");
    assert_eq!(tree.labelled("Cancel").role, "Button");
}

#[gpui::test]
fn a_new_secret_is_offered_to_copy_once_and_never_drawn(cx: &mut TestAppContext) {
    let app = dice(false, false, false);
    let id = app.id;
    let p = page(cx, dice_page(app));
    let fresh = || WebhookSecretResponse {
        webhook_secret: SECRET.into(),
        previous_until: datetime!(2026-12-22 10:00:00 UTC),
    };
    p.view
        .update(p.cx, |pg, cx| pg.rotated(id, "Dice".into(), fresh(), cx));

    let tree = a11y_tree::tree(p.cx);
    assert_eq!(tree.labelled("Webhook secret for Dice").role, "Group");
    for action in ["Copy webhook secret", "Done", "End overlap now"] {
        assert_eq!(tree.labelled(action).role, "Button", "{action}");
    }
    let leaks = tree
        .nodes
        .iter()
        .flat_map(|n| [&n.label, &n.value])
        .flatten()
        .filter(|text| text.contains("yapp_whsec_"))
        .count();
    assert_eq!(leaks, 0, "the secret is never on the page");

    // Copy puts it on the clipboard, and only there.
    p.view.update(p.cx, |pg, cx| pg.copy_webhook_secret(cx));
    let copied =
        p.cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
    assert!(copied.as_deref() == Some(SECRET));

    // Done forgets it: never shown again, though the overlap can still be ended.
    p.view.update(p.cx, |pg, cx| pg.forget_handover(cx));
    p.view.update(p.cx, |_, cx| cx.notify());
    let tree = a11y_tree::tree(p.cx);
    assert!(!has_label(&tree, "Webhook secret for Dice"));
    assert!(!has_label(&tree, "Copy webhook secret"));
    assert!(has_label(&tree, "End overlap now"));
    assert!(p.view.read_with(p.cx, |pg, _| pg.handover.is_none()));

    // Leaving the app's page forgets a secret still on screen.
    p.view
        .update(p.cx, |pg, cx| pg.rotated(id, "Dice".into(), fresh(), cx));
    p.view.update(p.cx, |pg, cx| pg.go_back(cx));
    p.view.update(p.cx, |pg, cx| pg.open_app(id, cx));
    let tree = a11y_tree::tree(p.cx);
    assert!(!has_label(&tree, "Copy webhook secret"));
    assert!(p.view.read_with(p.cx, |pg, _| pg.handover.is_none()));
}

#[gpui::test]
fn older_pages_add_on_and_the_errors_filter_starts_over(cx: &mut TestAppContext) {
    let p = page(cx, dice_page(dice(false, false, false)));
    p.view.update(p.cx, |pg, cx| {
        let page = AppLogResponse {
            entries: vec![delivered(7)],
            next_before: None,
        };
        pg.log_page(true, Remote::Loaded(page), cx)
    });
    let tree = a11y_tree::tree(p.cx);
    let rows = labels(&tree, "ListItem").len();
    assert_eq!(rows, 1 + 2 + 3, "what it may do, two workspaces, the log");
    assert!(!has_label(&tree, "Show older"), "no more pages");

    p.view.update(p.cx, |pg, cx| pg.show_errors_only(true, cx));
    let (errors_only, loading) = p.view.read_with(p.cx, |pg, _| {
        (pg.log.errors_only, matches!(pg.log.rows, Remote::Loading))
    });
    assert!(errors_only && loading, "fetched again from the newest");
}

#[gpui::test]
fn tab_walks_through_an_apps_page(cx: &mut TestAppContext) {
    let p = page(cx, dice_page(dice(false, false, false)));
    let focus = p.host.read_with(p.cx, |h, _| h.focus.clone());
    p.cx.update(|window, cx| window.focus(&focus, cx));
    let mut reached = Vec::new();
    for _ in 0..16 {
        p.cx.simulate_keystrokes("tab");
        let tree = a11y_tree::tree(p.cx);
        let label = tree
            .focus
            .as_ref()
            .and_then(|key| tree.nodes.iter().find(|n| &n.key == key))
            .and_then(|n| n.label.clone())
            .unwrap_or_default();
        reached.push(label);
    }
    let order = [
        "Pause",
        "Private",
        "Shared",
        "Send test event to Friends",
        "Workspace",
        "Review",
        "All",
        "Errors only",
        "Refresh",
        "Show older",
        "New webhook secret",
    ];
    let mut at = 0;
    for want in order {
        let found = reached[at..].iter().position(|l| l == want);
        let Some(found) = found else {
            panic!(
                "Tab reaches {want:?} after {:?}: {reached:?}",
                &order[..at.min(order.len())]
            );
        };
        at += found + 1;
    }
}

/// The keys are on the app's page once it's open, and back on its row after.
#[gpui::test]
fn back_from_an_app_the_keys_are_on_its_row(cx: &mut TestAppContext) {
    let (p, a, b, _) = two_apps(cx);
    let label = |cx: &mut VisualTestContext| {
        let tree = a11y_tree::tree(cx);
        let key = tree.focus?;
        tree.nodes.into_iter().find(|n| n.key == key)?.label
    };
    let page = p.view.read_with(p.cx, |pg, _| pg.focus.clone());
    for (app, name) in [(a, "Dice, alice.dice"), (b, "Poll, alice.poll")] {
        p.view.update(p.cx, |pg, cx| pg.open_app(app, cx));
        p.cx.run_until_parked();
        assert!(p.cx.update(|window, _| page.is_focused(window)), "{name}");
        p.view.update(p.cx, |pg, cx| pg.go_back(cx));
        p.cx.run_until_parked();
        let on = label(p.cx).unwrap_or_default();
        assert!(on.starts_with(name), "{name}: {on}");
    }
}

/// Two apps, A (Dice) and B (Poll), with A's page open on the visit returned.
fn two_apps(cx: &mut TestAppContext) -> (Page<'_>, AppId, AppId, u64) {
    let a = dice(false, false, false);
    let mut b = dice(false, false, false);
    b.manifest["id"] = json!("alice.poll");
    b.manifest["name"] = json!("Poll");
    let (a_id, b_id) = (a.id, b.id);
    let p = page(cx, move |pg, cx| {
        pg.apps = Remote::Loaded(vec![a, b]);
        pg.open_app(a_id, cx);
    });
    let visit = p.view.read_with(p.cx, |pg, _| pg.visit);
    (p, a_id, b_id, visit)
}

/// B's page, as loaded.
fn on_b(p: &mut Page<'_>, b: AppId) {
    p.view.update(p.cx, |pg, cx| {
        pg.open_app(b, cx);
        pg.installations = Remote::Loaded(Vec::new());
        pg.log.rows = Remote::Loaded(Vec::new());
        cx.notify();
    });
}

#[gpui::test]
fn a_late_pause_answer_for_one_app_shows_nothing_on_another(cx: &mut TestAppContext) {
    let (mut p, a, b, visit) = two_apps(cx);
    on_b(&mut p, b);
    let paused_a = p.view.read_with(p.cx, |pg, _| match &pg.apps {
        Remote::Loaded(list) => AppDto {
            paused: true,
            ..list.iter().find(|x| x.id == a).cloned().unwrap()
        },
        _ => unreachable!("listed"),
    });
    p.view.update(p.cx, |pg, cx| {
        pg.change_answered(a, visit, Ok(paused_a), cx)
    });
    let tree = a11y_tree::tree(p.cx);
    assert!(
        tree.with_role("Status")
            .iter()
            .all(|n| { !n.label.as_deref().unwrap_or_default().contains("paused") })
    );
    assert!(has_label(&tree, "Pause"), "B is as it was");
    assert!(tree.with_role("Alert").is_empty());
    let listed = p.view.read_with(p.cx, |pg, _| match &pg.apps {
        Remote::Loaded(list) => list.iter().find(|x| x.id == a).map(|x| x.paused),
        _ => None,
    });
    assert_eq!(listed, Some(true), "the list still learns A is paused");
}

#[gpui::test]
fn a_late_token_for_one_app_is_never_shown_on_another(cx: &mut TestAppContext) {
    let (mut p, a, b, visit) = two_apps(cx);
    on_b(&mut p, b);
    p.view.update(p.cx, |pg, cx| {
        let token = ("Dice".to_owned(), "yapp_b_test-token-not-real".to_owned());
        pg.install_answered(a, visit, "Dice test".into(), Ok(token), cx)
    });
    let tree = a11y_tree::tree(p.cx);
    assert!(!has_label(&tree, "Copy token"));
    assert!(p.view.read_with(p.cx, |pg, _| pg.handover.is_none()));
    let alert = tree.one("Alert").label.clone().unwrap_or_default();
    assert!(
        alert.starts_with("Dice was added to Dice test after you left its page"),
        "{alert}"
    );
}

#[gpui::test]
fn a_late_secret_for_one_app_is_never_shown_but_is_mentioned(cx: &mut TestAppContext) {
    let (mut p, a, b, visit) = two_apps(cx);
    on_b(&mut p, b);
    p.view.update(p.cx, |pg, cx| {
        let fresh = WebhookSecretResponse {
            webhook_secret: SECRET.into(),
            previous_until: datetime!(2026-12-22 10:00:00 UTC),
        };
        pg.rotate_answered(a, visit, "Dice".into(), Ok(fresh), cx)
    });
    let tree = a11y_tree::tree(p.cx);
    assert!(!has_label(&tree, "Copy webhook secret"));
    assert!(!has_label(&tree, "End overlap now"), "not B's overlap");
    assert!(p.view.read_with(p.cx, |pg, _| pg.handover.is_none()));
    let alert = tree.one("Alert").label.clone().unwrap_or_default();
    assert!(
        alert.starts_with("A new webhook secret was made for Dice after you left its page"),
        "{alert}"
    );
}

#[gpui::test]
fn add_to_a_workspace_waits_for_the_workspaces_it_is_in(cx: &mut TestAppContext) {
    let p = page(cx, dice_page(dice(false, false, false)));
    p.view.update(p.cx, |pg, cx| {
        pg.installations = Remote::Loading;
        cx.notify();
    });
    let tree = a11y_tree::tree(p.cx);
    assert!(!has_label(&tree, "Review"));
    assert!(!has_label(&tree, "Workspace"));
}

#[gpui::test]
fn an_outcome_is_said_in_the_card_it_came_from(cx: &mut TestAppContext) {
    let app = dice(false, false, false);
    let id = app.id;
    let p = page(cx, dice_page(app));
    let said_in = |tree: &A11yTree, card: &str| -> Vec<String> {
        tree.children_of(tree.labelled(card))
            .iter()
            .filter(|n| n.role == "Status" || n.role == "Alert")
            .filter_map(|n| n.label.clone())
            .collect()
    };

    // A new secret: said beside the button that made it, not back at the top of the page.
    let fresh = WebhookSecretResponse {
        webhook_secret: SECRET.into(),
        previous_until: datetime!(2026-12-22 10:00:00 UTC),
    };
    p.view
        .update(p.cx, |pg, cx| pg.rotated(id, "Dice".into(), fresh, cx));
    let tree = a11y_tree::tree(p.cx);
    let said = "Dice has a new webhook secret. Copy it now: it's shown only once.";
    assert_eq!(said_in(&tree, "Webhook secret"), [said]);
    let times = tree
        .nodes
        .iter()
        .filter(|n| n.label.as_deref() == Some(said))
        .count();
    assert_eq!(times, 1, "said once, in its card");

    // A refused install: an alert in the Workspaces card.
    p.view.update(p.cx, |pg, cx| {
        let visit = pg.visit;
        pg.install_answered(
            id,
            visit,
            "Dice test".into(),
            Err("Not allowed.".into()),
            cx,
        )
    });
    let tree = a11y_tree::tree(p.cx);
    assert_eq!(said_in(&tree, "Workspaces"), ["Not allowed."]);
    assert!(said_in(&tree, "Webhook secret").is_empty());
}

#[gpui::test]
fn a_password_does_only_what_its_sheet_named(cx: &mut TestAppContext) {
    let p = page(cx, dice_page(dice(false, false, false)));
    let asked: Rc<RefCell<Vec<crate::confirm::Confirmation>>> = Rc::default();
    let (log, view) = (asked.clone(), p.view.clone());
    p.cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &DeveloperEvent, _| {
            if let DeveloperEvent::Confirm(question) = event {
                log.borrow_mut().push(question.clone());
            }
        })
        .detach();
    });
    view.update(p.cx, |p, cx| {
        p.client.pretend_server_has_keys(true);
        p.review_add(cx);
        p.approve(cx);
        // Another review comes up under the sheet.
        p.adding.review.as_mut().unwrap().0.version = "2.0.0".into();
    });
    p.cx.run_until_parked();
    let does = asked.borrow()[0].on_password.clone().expect("a password");
    p.cx.update(|window, cx| does(crate::password_sheet::Given::nothing(), window, cx));
    view.read_with(p.cx, |p, _| {
        assert!(!p.busy, "nothing is asked of the server");
        let (_, said) = p.notice.clone().expect("it says so");
        assert!(said.unwrap_err().contains("Dice wasn't installed"));
    });
}

#[gpui::test]
fn installing_asks_for_your_password_where_the_server_does(cx: &mut TestAppContext) {
    let p = page(cx, dice_page(dice(false, false, false)));
    let asked: Rc<RefCell<Vec<String>>> = Rc::default();
    let log = asked.clone();
    let view = p.view.clone();
    p.cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &DeveloperEvent, _| {
            if let DeveloperEvent::Confirm(question) = event {
                assert!(question.on_password.is_some());
                log.borrow_mut().push(question.ask.title.clone());
            }
        })
        .detach();
    });
    let approve = |cx: &mut VisualTestContext, keys| {
        view.update(cx, |p, cx| {
            p.client.pretend_server_has_keys(keys);
            p.review_add(cx);
            p.approve(cx);
            p.busy
        })
    };
    assert!(!approve(p.cx, true), "nothing is asked of the server yet");
    p.cx.run_until_parked();
    assert_eq!(*asked.borrow(), ["Install Dice in Dice test?"]);
    assert!(
        approve(p.cx, false),
        "one that doesn't ask is asked at once"
    );
    p.cx.run_until_parked();
    assert_eq!(asked.borrow().len(), 1);
}
