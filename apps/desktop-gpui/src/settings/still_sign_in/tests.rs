//! The section as a screen reader gets it, and what each End asks the server for.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui::{Entity, TestAppContext, VisualTestContext};
use time::macros::datetime;
use yapp_domain::WorkspaceId;
use yapp_protocol::keys::{BotKeyDto, WebhookKeyDto};

use super::super::tests::{everything_on, panel};
use super::super::{SettingsPanel, SettingsTab};
use super::*;
use crate::a11y_tree::{self, A11yTree};
use crate::form::testing::{ClosesWindow, client_served, press, run_jobs_until};

fn poll() -> BotKeyDto {
    BotKeyDto {
        installation_id: InstallationId::new(),
        workspace_id: WorkspaceId::new(),
        workspace: Some("Friends".into()),
        name: "Poll".into(),
        agent: false,
        made_at: datetime!(2026-12-01 09:00:00 UTC),
        heard_at: Some(datetime!(2026-12-22 09:00:00 UTC)),
        computer: None,
    }
}

fn scout() -> BotKeyDto {
    BotKeyDto {
        name: "Scout".into(),
        agent: true,
        heard_at: None,
        computer: Some("ada-mini".into()),
        ..poll()
    }
}

fn github() -> WebhookKeyDto {
    WebhookKeyDto {
        webhook_id: WebhookId::new(),
        workspace_id: WorkspaceId::new(),
        workspace: None,
        name: "GitHub".into(),
        channel: None,
        made_at: datetime!(2026-12-02 09:00:00 UTC),
        last_used_at: None,
    }
}

const GONE: &str = r#"{"error":{"code":"not_found","message":"-"}}"#;

/// What the server lists, and what it was asked to end.
#[derive(Clone, Default)]
struct Server {
    list: Arc<Mutex<Option<KeysResponse>>>,
    ended: Arc<Mutex<Vec<String>>>,
    ends: Arc<Mutex<Option<u16>>>,
}

struct Page<'a> {
    section: Entity<StillSignIn>,
    _closes: ClosesWindow,
    rt: tokio::runtime::Runtime,
    cx: &'a mut VisualTestContext,
    server: Server,
    asked: Rc<RefCell<Vec<Confirmation>>>,
    _dir: tempfile::TempDir,
}

fn page(cx: &mut TestAppContext, list: Option<KeysResponse>) -> Page<'_> {
    cx.update(crate::keys::bind_keys);
    let server = Server {
        list: Arc::new(Mutex::new(list)),
        ..Server::default()
    };
    let says = server.clone();
    let (rt, client, dir) = client_served(move |request| {
        let list = says.list.lock().unwrap().clone();
        let answer = match (request.method.as_str(), list) {
            ("GET", Some(list)) => (200, serde_json::to_string(&list).unwrap()),
            ("DELETE", _) => match *says.ends.lock().unwrap() {
                Some(404) => (404, GONE.to_owned()),
                Some(status) => (status, "{}".to_owned()),
                None => {
                    says.ended.lock().unwrap().push(request.path);
                    *says.list.lock().unwrap() = Some(KeysResponse::default());
                    (204, String::new())
                }
            },
            _ => (503, "{}".to_owned()),
        };
        async move { answer }
    });
    client.pretend_server_has_keys(true);
    let handle = crate::job::Jobs::on(rt.handle());
    let (section, cx) = cx.add_window_view(move |_, cx| {
        let mut section = StillSignIn::new(handle, client, Theme::load(false), cx);
        section.tz = TimeZone::UTC;
        section
    });
    let asked: Rc<RefCell<Vec<Confirmation>>> = Rc::default();
    let log = asked.clone();
    cx.update(|_, cx| {
        let hears = cx.subscribe(&section, move |_, event: &StillEvent, _| {
            let StillEvent::Confirm(question) = event;
            log.borrow_mut().push(question.clone());
        });
        hears.detach();
    });
    Page {
        _closes: ClosesWindow::of(cx),
        rt,
        cx,
        server,
        asked,
        section,
        _dir: dir,
    }
}

fn three() -> Option<KeysResponse> {
    Some(KeysResponse {
        bots: vec![poll(), scout()],
        webhooks: vec![github()],
    })
}

impl Page<'_> {
    fn comes_to(&mut self, done: impl Fn(&A11yTree) -> bool) {
        let there = run_jobs_until(&self.rt, self.cx, |cx| done(&a11y_tree::tree(cx)));
        assert!(there, "{:?}", a11y_tree::tree(self.cx).nodes);
    }

    /// The question, once what the server has is read again.
    fn comes_to_ask(&mut self) -> Confirmation {
        let asked = self.asked.clone();
        assert!(run_jobs_until(&self.rt, self.cx, |_| !asked
            .borrow()
            .is_empty()));
        self.asked.borrow_mut().pop().expect("it asks")
    }

    fn rows(&mut self) -> Vec<String> {
        let tree = a11y_tree::tree(self.cx);
        let rows = tree.with_role("ListItem").into_iter();
        rows.filter_map(|n| n.label.clone()).collect()
    }

    fn buttons(&mut self) -> Vec<String> {
        let tree = a11y_tree::tree(self.cx);
        let buttons = tree.with_role("Button").into_iter();
        buttons.filter_map(|n| n.label.clone()).collect()
    }

    /// Press `button` and say yes; the question's words.
    fn ends(&mut self, button: &'static str) -> (String, String) {
        press(self.cx, button);
        let question = self.asked.borrow_mut().pop().expect("it asks first");
        assert!(self.server.ended.lock().unwrap().is_empty(), "not yet");
        self.cx.update(|window, cx| (question.on_yes)(window, cx));
        (question.ask.title, question.ask.detail)
    }
}

#[gpui::test]
fn each_says_what_it_is_where_and_since_when(cx: &mut TestAppContext) {
    let mut p = page(cx, three());
    assert!(
        a11y_tree::tree(p.cx)
            .nodes
            .iter()
            .all(|n| n.role != "ListItem")
    );
    p.comes_to(|tree| !tree.with_role("ListItem").is_empty());
    assert_eq!(
        p.rows(),
        [
            "Poll, Bot. In Friends · since 1 Dec 2026 · last heard 22 Dec 2026",
            "Scout, Agent. In Friends · on ada-mini · since 1 Dec 2026 · not heard yet. Ending it \
             unlinks its computer.",
            "GitHub, Webhook. Posts in a workspace you're not in · since 2 Dec 2026 · not used yet",
        ]
    );
    assert_eq!(
        p.buttons(),
        [
            "End Poll in Friends",
            "End Scout in Friends",
            "End GitHub in a workspace you're not in",
            "End all"
        ]
    );
}

#[gpui::test]
fn one_is_ended_after_a_question(cx: &mut TestAppContext) {
    let mut p = page(cx, three());
    p.comes_to(|tree| !tree.with_role("ListItem").is_empty());
    let id = p.section.read_with(p.cx, |s, _| {
        s.list.loaded().unwrap().bots[1].installation_id
    });
    let (title, detail) = p.ends("still-end-1");
    assert_eq!(title, "End Scout in Friends?");
    assert!(detail.contains("Its computer is unlinked"), "{detail}");
    p.comes_to(|tree| {
        tree.has("Status", "Scout is ended.") && tree.with_role("ListItem").is_empty()
    });
    let ended = p.server.ended.lock().unwrap().clone();
    assert_eq!(ended, [format!("/v1/account/keys/bots/{id}")]);
}

#[gpui::test]
fn a_webhook_and_all_of_them_are_ended_too(cx: &mut TestAppContext) {
    let mut p = page(cx, three());
    p.comes_to(|tree| !tree.with_role("ListItem").is_empty());
    press(p.cx, "still-end-2");
    let question = p.asked.borrow_mut().pop().expect("it asks");
    assert!(question.ask.detail.contains("nothing can post to it"));
    assert!(!question.stay);
    press(p.cx, "still-end-all");
    let question = p.comes_to_ask();
    assert_eq!(question.ask.title, "End all 3?");
    assert!(question.stay, "Enter ends nothing");
    assert_eq!(question.no, "Cancel");
    assert!(p.server.ended.lock().unwrap().is_empty(), "not yet");
    p.cx.update(|window, cx| (question.on_yes)(window, cx));
    p.comes_to(|tree| tree.has("Status", "They're all ended."));
    assert_eq!(*p.server.ended.lock().unwrap(), ["/v1/account/keys"]);
}

/// It ends what the server has, which may be more or less than the list showed.
#[gpui::test]
fn end_all_asks_with_how_many_there_are_now(cx: &mut TestAppContext) {
    let mut p = page(cx, three());
    p.comes_to(|tree| tree.with_role("ListItem").len() == 3);
    let mut more = three().unwrap();
    more.bots.push(BotKeyDto {
        installation_id: InstallationId::new(),
        name: "Quotes".into(),
        ..poll()
    });
    *p.server.list.lock().unwrap() = Some(more);
    press(p.cx, "still-end-all");
    assert_eq!(p.comes_to_ask().ask.title, "End all 4?");
    assert_eq!(p.rows().len(), 4, "the list shows them");

    // It can't be read: nothing is asked, and it says so.
    *p.server.list.lock().unwrap() = None;
    press(p.cx, "still-end-all");
    p.comes_to(|tree| {
        let alerts = tree.with_role("Alert").into_iter();
        let mut said = alerts.filter_map(|n| n.label.as_deref());
        said.any(|why| why.starts_with("Nothing was ended."))
    });
    // The others are gone: what's left has its own End.
    *p.server.list.lock().unwrap() = Some(KeysResponse {
        bots: vec![poll()],
        webhooks: vec![],
    });
    press(p.cx, "still-end-all");
    p.comes_to(|tree| tree.has("Status", "The others are ended already."));
    assert_eq!(p.rows().len(), 1);
    assert!(p.asked.borrow().is_empty());
}

/// Why an End failed goes with its row; that the list is old is said then.
#[gpui::test]
fn an_old_list_says_so_once_the_row_that_failed_has_left(cx: &mut TestAppContext) {
    let mut p = page(cx, three());
    p.comes_to(|tree| !tree.with_role("ListItem").is_empty());
    *p.server.ends.lock().unwrap() = Some(503);
    let mut fewer = three().unwrap();
    fewer.bots.remove(0);
    *p.server.list.lock().unwrap() = Some(fewer);
    p.ends("still-end-0");
    p.comes_to(|tree| tree.with_role("ListItem").len() == 2);
    *p.server.list.lock().unwrap() = None;
    p.section.update(p.cx, |s, cx| s.reload(cx));
    p.comes_to(|tree| {
        let alerts = tree.with_role("Alert").into_iter();
        let mut said = alerts.filter_map(|n| n.label.as_deref());
        said.any(|why| why.starts_with("This may be out of date."))
    });
}

/// A new password unlinks agents, so they don't count among those that go on.
#[gpui::test]
fn agents_dont_go_on_after_a_new_password(cx: &mut TestAppContext) {
    let mut p = page(cx, three());
    p.comes_to(|tree| !tree.with_role("ListItem").is_empty());
    p.section.read_with(p.cx, |s, _| {
        assert_eq!((s.count(), s.going_on()), (3, 2));
    });
}

#[gpui::test]
fn with_none_it_says_so(cx: &mut TestAppContext) {
    let mut p = page(cx, Some(KeysResponse::default()));
    let section = p.section.clone();
    let read = |cx: &mut VisualTestContext| section.read_with(cx, |s, _| s.list.loaded().is_some());
    assert!(run_jobs_until(&p.rt, p.cx, read));
    assert!(p.rows().is_empty());
    assert!(p.buttons().is_empty());
}

#[gpui::test]
fn one_that_couldnt_load_is_tried_again(cx: &mut TestAppContext) {
    let mut p = page(cx, None);
    p.comes_to(|tree| tree.has("Button", "Try again"));
    assert!(!a11y_tree::tree(p.cx).with_role("Alert").is_empty());
    *p.server.list.lock().unwrap() = three();
    p.section.update(p.cx, |s, cx| s.retry(cx));
    p.comes_to(|tree| tree.with_role("ListItem").len() == 3);

    // Gone again: what was read stays, and says it may be old.
    *p.server.list.lock().unwrap() = None;
    p.section.update(p.cx, |s, cx| s.reload(cx));
    p.comes_to(|tree| !tree.with_role("Alert").is_empty());
    assert_eq!(p.rows().len(), 3);

    // Read again: it isn't old any more.
    *p.server.list.lock().unwrap() = three();
    p.section.update(p.cx, |s, cx| s.reload(cx));
    p.comes_to(|tree| tree.with_role("Alert").is_empty());
}

/// With the server away neither the End nor the list after it gets an answer.
#[gpui::test]
fn an_end_that_failed_still_says_so_when_the_list_fails_too(cx: &mut TestAppContext) {
    let mut p = page(cx, three());
    p.comes_to(|tree| !tree.with_role("ListItem").is_empty());
    *p.server.ends.lock().unwrap() = Some(503);
    *p.server.list.lock().unwrap() = None;
    p.ends("still-end-0");
    let section = p.section.clone();
    let read = |cx: &mut VisualTestContext| section.read_with(cx, |s, _| s.stale.is_some());
    assert!(run_jobs_until(&p.rt, p.cx, read));
    let tree = a11y_tree::tree(p.cx);
    let alerts = tree.with_role("Alert").into_iter();
    let alerts: Vec<_> = alerts.filter_map(|n| n.label.clone()).collect();
    assert_eq!(alerts.len(), 1);
    assert!(
        alerts[0].starts_with("It may not have ended."),
        "{alerts:?}"
    );
}

#[gpui::test]
fn an_end_that_failed_says_so_and_leaves_it_there(cx: &mut TestAppContext) {
    let mut p = page(cx, three());
    p.comes_to(|tree| !tree.with_role("ListItem").is_empty());
    *p.server.ends.lock().unwrap() = Some(503);
    p.ends("still-end-0");
    p.comes_to(|tree| !tree.with_role("Alert").is_empty());
    assert_eq!(p.rows().len(), 3);
    // One that somebody ended meanwhile is as good as ended.
    *p.server.ends.lock().unwrap() = Some(404);
    p.ends("still-end-0");
    p.comes_to(|tree| tree.has("Status", "Poll is ended."));
}

/// The keys never go on to a row that can't be seen.
#[gpui::test]
fn tab_brings_what_it_comes_to_into_view(cx: &mut TestAppContext) {
    let (panel, cx, rt, client) = panel(cx, SettingsTab::Account);
    everything_on(&panel, cx, &rt, &client);
    cx.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(600.0)));
    let (section, scroll) =
        panel.read_with(cx, |p, _| (p.still_sign_in.clone(), p.frame.scroll.clone()));
    section.update(cx, |section, cx| {
        section.list = three().map_or(Remote::Loading, Remote::Loaded);
        cx.notify();
    });
    cx.run_until_parked();
    for (label, selector) in [
        ("End GitHub in a workspace you're not in", "still-end-2"),
        ("End all", "still-end-all"),
    ] {
        let there = |cx: &mut VisualTestContext| {
            let tree = a11y_tree::tree(cx);
            let on = tree
                .nodes
                .iter()
                .find(|n| Some(&n.key) == tree.focus.as_ref());
            on.and_then(|n| n.label.clone()).as_deref() == Some(label)
        };
        let reached = (0..80).any(|_| {
            crate::form::testing::step(cx);
            there(cx)
        });
        assert!(reached, "{label}");
        section.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        let (button, shown) = (cx.debug_bounds(selector).expect(selector), scroll.bounds());
        assert!(shown.contains(&button.origin) && shown.contains(&button.bottom_right()));
    }
}

#[gpui::test]
fn a_server_without_a_list_isnt_asked_for_one(cx: &mut TestAppContext) {
    let (view, cx, rt, client) = panel(cx, SettingsTab::Account);
    let shown = |cx: &mut VisualTestContext| a11y_tree::tree(cx).has("Group", NAME);
    assert!(!shown(cx));
    everything_on(&view, cx, &rt, &client);
    assert!(shown(cx));
    client.pretend_server_has_keys(false);
    view.update(cx, |_: &mut SettingsPanel, cx| cx.notify());
    cx.run_until_parked();
    assert!(!shown(cx));
}
