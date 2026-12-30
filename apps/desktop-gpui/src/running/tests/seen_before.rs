//! The People and the Roles page as they were last seen, until the server says who and what
//! is here now (#835): to look at, and nothing to do to anyone from it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{TestAppContext, VisualTestContext};
use yapp_domain::Switch;
use yapp_protocol::roles::RoleDto;

use super::*;
use crate::a11y_tree;
use crate::form::testing::{client_served, run_jobs_until};
use crate::role_look::tests::{a_member, a_role, built_ins};

type Held = Arc<Mutex<(Vec<MemberDto>, Vec<RoleDto>)>>;

struct Served {
    rt: tokio::runtime::Runtime,
    client: ClientHandle,
    workspace: WorkspaceId,
    held: Held,
    /// The server answers nothing more.
    broken: Arc<AtomicBool>,
    _dir: tempfile::TempDir,
}

/// A client that saw Kim, who has the role Helper, and Tom; the server takes a moment.
fn seen() -> Served {
    let helper = a_role("Helper", &[Switch::TimeOut]);
    let people = vec![
        a_member("Kim", Role::Member, &[helper.id]),
        a_member("Tom", Role::Member, &[]),
    ];
    let mut roles = built_ins();
    roles.push(helper);
    let held: Held = Arc::new(Mutex::new((people, roles)));
    let at = held.clone();
    let broken = Arc::new(AtomicBool::new(false));
    let down = broken.clone();
    let (rt, client, _dir) = client_served(move |asked| {
        let held = at.lock().unwrap();
        let answer = match asked.path.split('?').next().unwrap().rsplit('/').next() {
            _ if down.load(Ordering::Relaxed) => (500, "{}".to_owned()),
            Some("members") => (200, serde_json::json!({ "members": held.0 }).to_string()),
            Some("roles") => (200, serde_json::json!({ "roles": held.1 }).to_string()),
            _ => (500, "{}".to_owned()),
        };
        async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            answer
        }
    });
    client.pretend_roles();
    let here = crate::shell_fixture::workspace("Gamers", Role::Owner, &["general"]);
    let workspace = here.id;
    rt.block_on(async {
        let cache = client.cache_for_tests();
        (cache.upsert_directory(vec![here], Vec::new()).await).expect("kept");
        client.members(workspace).await.expect("people");
        client.roles(workspace).await.expect("roles");
    });
    Served {
        rt,
        client,
        workspace,
        held,
        broken,
        _dir,
    }
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    from: &Served,
    page: RunPage,
) -> (gpui::Entity<RunPanel>, &'a mut VisualTestContext) {
    cx.update(crate::keys::bind_keys);
    let target = RunTarget {
        workspace: from.workspace,
        workspace_name: "Gamers".into(),
        standing: Standing::before_roles(Role::Owner),
        private_channel: None,
        open_channel: None,
        landing: None,
        page,
    };
    let (rt, client) = (crate::job::Jobs::on(from.rt.handle()), from.client.clone());
    cx.add_window_view(|window, cx| {
        RunPanel::new(rt, client, Theme::load(true), target, window, cx)
    })
}

/// Everything the page says, in one line.
fn said(cx: &mut VisualTestContext) -> String {
    let tree = a11y_tree::tree(cx);
    let labels = tree.nodes.iter().filter_map(|n| n.label.clone());
    labels.collect::<Vec<_>>().join(" | ")
}

#[gpui::test]
fn people_seen_before_are_listed_at_once_with_nothing_to_do_to_them(cx: &mut TestAppContext) {
    let from = seen();
    from.held.lock().unwrap().0.remove(1);
    let (_view, cx) = open(cx, &from, RunPage::People);
    assert!(said(cx).contains("Helper"), "{}", said(cx));
    assert!(!said(cx).contains("Actions"), "{}", said(cx));
    assert!(run_jobs_until(&from.rt, cx, |cx| said(cx).contains("Actions for Kim")));
    assert!(!said(cx).contains("Tom"), "he left");
}

#[gpui::test]
fn roles_seen_before_are_listed_at_once_and_open_once_theyre_here(cx: &mut TestAppContext) {
    let from = seen();
    let (_view, cx) = open(cx, &from, RunPage::Roles);
    assert!(said(cx).contains("Helper, 1 person"), "{}", said(cx));
    let row = |cx: &mut VisualTestContext| {
        let tree = a11y_tree::tree(cx);
        let row = tree
            .nodes
            .iter()
            .find(|n| (n.label.as_deref()).is_some_and(|l| l.starts_with("Helper, 1 person")));
        row.map(|n| n.accepts("Click"))
    };
    assert_eq!(row(cx), Some(true));
    assert!(run_jobs_until(&from.rt, cx, |cx| {
        let tree = a11y_tree::tree(cx);
        tree.has("Button", "New role") && tree.labelled("New role").accepts("Click")
    }));
}

/// Someone was removed and asking for the list again failed: it's an old one, and says so.
#[gpui::test]
fn people_who_couldnt_be_asked_for_again_are_said_to_be_from_before(cx: &mut TestAppContext) {
    let from = seen();
    let (view, cx) = open(cx, &from, RunPage::People);
    assert!(run_jobs_until(&from.rt, cx, |cx| said(cx).contains("Actions for Kim")));
    from.broken.store(true, Ordering::Relaxed);
    view.update(cx, |page, cx| page.load(cx));
    assert!(run_jobs_until(&from.rt, cx, |cx| {
        said(cx).contains("This list may be old. ")
    }));
    assert!(said(cx).contains("Actions for Tom"), "{}", said(cx));
    from.broken.store(false, Ordering::Relaxed);
    from.held.lock().unwrap().0.remove(1);
    view.update(cx, |page, cx| page.load(cx));
    assert!(run_jobs_until(&from.rt, cx, |cx| !said(cx).contains("Tom")));
    assert!(!said(cx).contains("may be old"), "{}", said(cx));
}

#[gpui::test]
fn roles_that_couldnt_be_asked_for_again_are_said_to_be_from_before(cx: &mut TestAppContext) {
    let from = seen();
    let (view, cx) = open(cx, &from, RunPage::Roles);
    let new = |cx: &mut VisualTestContext| {
        let tree = a11y_tree::tree(cx);
        tree.has("Button", "New role") && tree.labelled("New role").accepts("Click")
    };
    assert!(run_jobs_until(&from.rt, cx, new));
    from.broken.store(true, Ordering::Relaxed);
    let roles = view.read_with(cx, |page, _| page.setup.roles.clone());
    roles
        .expect("the owner's")
        .update(cx, |roles, cx| roles.reload(cx));
    assert!(run_jobs_until(&from.rt, cx, |cx| {
        said(cx).contains("These roles may be old. ")
    }));
    assert!(said(cx).contains("Helper, 1 person"), "{}", said(cx));
}
