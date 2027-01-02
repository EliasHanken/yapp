//! A page that's kept on this device, with the real job that sees to it and a server that answers
//! as told.
#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;
use yapp_domain::{DocEdit, DocEditId, UserId};
use yapp_protocol::docs_live::{DocEdited, DocEditedDto, DocPeople, OpenDocResponse};
use yapp_protocol::http::WorkspaceDto;

use super::super::tests::about;
use super::super::{CantWrite, LiveDoc, LiveState, run};
use super::*;
use crate::client::ClientHandle;
use crate::inbox::testing::{Asked, FakeServer};

/// The pages the server has, as far as you see them.
#[derive(Default)]
struct Pages {
    seen: Mutex<HashMap<DocId, (DocSummaryDto, String)>>,
    /// It has the workspace no more, for you.
    is_left: AtomicBool,
    is_broken: AtomicBool,
    /// It answers with another page than the one that's asked for.
    is_mixed_up: AtomicBool,
    /// It doesn't let you open any.
    is_forbidden: AtomicBool,
    /// It can't say which docs there are in this one.
    fails_for: Mutex<Option<WorkspaceId>>,
}

fn refused(status: u16, code: &str) -> (u16, String) {
    let error = json!({ "error": { "code": code, "message": "no" } });
    (status, error.to_string())
}

impl Pages {
    fn answer(&self, asked: &Asked) -> (u16, String) {
        if self.is_broken.load(Ordering::SeqCst) {
            return (503, "{}".into());
        }
        let seen = self.seen.lock().unwrap();
        if asked.what.starts_with("GET /v1/workspaces/") {
            let fails_for = *self.fails_for.lock().unwrap();
            if fails_for.is_some_and(|id| asked.what.contains(&id.to_string())) {
                return refused(500, "internal");
            }
            if self.is_left.load(Ordering::SeqCst) {
                return refused(404, "not_found");
            }
            let docs = DocsResponse {
                docs: seen.values().map(|(doc, _)| doc.clone()).collect(),
                ..DocsResponse::default()
            };
            return (200, serde_json::to_string(&docs).unwrap());
        }
        let Some(id) = asked.what.strip_prefix("PUT /v1/docs/") else {
            return (200, "{}".into());
        };
        let id: DocId = id.strip_suffix("/open").unwrap().parse().unwrap();
        if self.is_forbidden.load(Ordering::SeqCst) {
            return refused(403, "forbidden");
        }
        let given = match self.is_mixed_up.load(Ordering::SeqCst) {
            true => seen.iter().find(|(other, _)| **other != id).map(|(_, p)| p),
            false => seen.get(&id),
        };
        let Some((doc, text)) = given else {
            return refused(404, "not_found");
        };
        let answer = OpenDocResponse {
            doc: doc.clone(),
            number: 7,
            text: Some(text.clone()),
            edits: Vec::new(),
            device: 1,
            people: DocPeople::default(),
            cursors: Vec::new(),
        };
        (200, serde_json::to_string(&answer).unwrap())
    }
}

struct Fx {
    client: ClientHandle,
    pages: Arc<Pages>,
    server: FakeServer,
    workspace: WorkspaceId,
    path: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

/// Someone in one workspace, without a connection yet.
async fn fixture() -> Fx {
    fixture_answering_after(Duration::ZERO).await
}

async fn fixture_answering_after(wait: Duration) -> Fx {
    let pages = Arc::new(Pages::default());
    let answers = pages.clone();
    let server = FakeServer::start_slow(wait, move |asked| answers.answer(asked)).await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("c.sqlite3");
    let client = ClientHandle::without_tasks(&path, UserId::new(), server.origin.clone()).unwrap();
    let workspace = WorkspaceId::new();
    let f = Fx {
        client,
        pages,
        server,
        workspace,
        path,
        _dir: dir,
    };
    f.is_in(&[workspace]).await;
    f
}

async fn eventually(check: impl Fn() -> bool) -> bool {
    for _ in 0..400 {
        if check() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    false
}

impl Fx {
    async fn is_in(&self, workspaces: &[WorkspaceId]) {
        let workspaces = workspaces.iter().map(|id| {
            let said = json!({ "id": id, "name": "Gamers", "role": "member", "channels": [] });
            serde_json::from_value::<WorkspaceDto>(said).unwrap()
        });
        let cache = &self.client.shared.cache;
        let stored = cache.upsert_directory(workspaces.collect(), Vec::new());
        stored.await.unwrap();
    }

    /// The server has a page that says `text`, and you may change it.
    fn has_page(&self, text: &str) -> DocId {
        let doc = DocSummaryDto {
            workspace_id: self.workspace,
            ..about()
        };
        let id = doc.id;
        let mut seen = self.pages.seen.lock().unwrap();
        seen.insert(id, (doc, text.to_owned()));
        id
    }

    fn says(&self, id: DocId, text: &str) {
        self.pages.seen.lock().unwrap().get_mut(&id).unwrap().1 = text.to_owned();
    }

    /// It was deleted, or is closed to you.
    fn loses(&self, id: DocId) {
        self.pages.seen.lock().unwrap().remove(&id);
    }

    fn open(&self, id: DocId) -> LiveDoc {
        let sh = &self.client.shared;
        let is_new = sh.live_docs.get(id).is_none();
        let live = self.client.open_doc(id);
        if is_new {
            tokio::spawn(run(sh.clone(), live.open.clone()));
        }
        live
    }

    fn connects(&self) {
        LiveDocs::connected(&self.client.shared, true);
        connected(&self.client.shared, true);
    }

    fn connection_goes(&self) {
        LiveDocs::disconnected(&self.client.shared);
    }

    fn kept(&self, id: DocId) -> Option<String> {
        let page = self.client.shared.cache.doc_page(id).unwrap();
        page.map(|page| page.text)
    }

    /// A page of `workspace` that was kept `days_ago`, and that the server doesn't have for you.
    async fn lost(&self, workspace: WorkspaceId, days_ago: i64) -> DocId {
        let doc = DocSummaryDto {
            workspace_id: workspace,
            ..about()
        };
        let id = doc.id;
        let page = KeptPage {
            doc,
            text: "Only for some.".into(),
            seen_ms: now_ms() - days_ago * DAY_MS,
        };
        let cache = &self.client.shared.cache;
        cache.keep_doc_page(page, true).await.unwrap();
        id
    }

    /// A page that says `text`, open and kept.
    async fn at_page(&self, text: &str) -> (DocId, LiveDoc) {
        let id = self.has_page(text);
        self.client.shared.live_docs.lock().connected = true;
        let live = self.open(id);
        assert!(is(&live, LiveState::Live).await);
        assert!(eventually(|| self.kept(id).as_deref() == Some(text)).await);
        (id, live)
    }

    /// A page that says `text`, which was opened and left before the connection went.
    async fn opened_lately(&self, text: &str) -> DocId {
        let (id, live) = self.at_page(text).await;
        drop(live);
        assert!(eventually(|| self.client.shared.live_docs.get(id).is_none()).await);
        self.connection_goes();
        id
    }
}

async fn is(live: &LiveDoc, state: LiveState) -> bool {
    eventually(|| live.now().state == state).await
}

#[tokio::test]
async fn a_page_opened_lately_is_read_without_a_connection_and_not_written_in() {
    let f = fixture().await;
    let before = now_ms();
    let id = f.opened_lately("Be kind.").await;
    let live = f.open(id);
    let now = live.now();
    assert_eq!(
        (now.state, live.text().as_str()),
        (LiveState::Offline, "Be kind.")
    );
    assert!((before..=now_ms()).contains(&now.kept_at.unwrap()));
    assert_eq!(now.doc.unwrap().title, "Plan");
    let edit = DocEdit::replacing(0, 0, "x");
    assert_eq!(live.write(&edit), Err(CantWrite::NotYet));
    assert!(!live.now().unsent);

    let never = f.open(f.has_page("Never opened here."));
    assert_eq!((never.now().doc, never.text().as_str()), (None, ""));
}

#[tokio::test]
async fn back_online_the_newest_comes_while_you_read_and_you_may_write() {
    let f = fixture().await;
    let id = f.opened_lately("Be kind.").await;
    let live = f.open(id);
    assert_eq!(live.text(), "Be kind.");
    f.says(id, "Be very kind.");
    f.connects();
    assert!(is(&live, LiveState::Live).await);
    let new = live.take().apply("Be kind.").unwrap();
    assert_eq!((new.as_str(), live.now().kept_at), ("Be very kind.", None));
    // What's kept may be from before a backup was restored: nothing is built on it.
    let asked = f.server.bodies("PUT /v1/docs/");
    assert_eq!(asked, ["{}", "{}"], "the whole page, both times");
    live.write(&DocEdit::replacing(0, 0, "Oh. ")).unwrap();
    assert!(eventually(|| f.kept(id).as_deref() == Some("Be very kind.")).await);
}

#[tokio::test]
async fn a_page_thats_gone_goes_while_you_read_it_and_from_the_disk() {
    let f = fixture().await;
    let id = f.opened_lately("Only for some.").await;
    let live = f.open(id);
    assert_eq!(live.text(), "Only for some.");
    f.loses(id);
    f.connects();
    assert!(is(&live, LiveState::Gone).await);
    assert_eq!((live.text().as_str(), live.now().kept_at), ("", None));
    assert!(eventually(|| f.kept(id).is_none()).await);
    f.connection_goes();
    assert_eq!(live.text(), "", "nor does it come back");
    assert_eq!(f.open(id).text(), "");
}

#[tokio::test]
async fn pages_you_lost_go_with_the_next_connection_also_if_nobody_opens_them() {
    let f = fixture().await;
    let (stays, lost) = (f.opened_lately("a").await, f.opened_lately("b").await);
    f.loses(lost);
    // The server doesn't say: nothing goes, and it's asked again.
    f.pages.is_broken.store(true, Ordering::SeqCst);
    f.connects();
    assert!(eventually(|| !f.server.bodies("GET /v1/workspaces/").is_empty()).await);
    assert!(f.kept(lost).is_some());
    f.pages.is_broken.store(false, Ordering::SeqCst);
    f.connects();
    assert!(eventually(|| f.kept(lost).is_none()).await);
    assert!(f.kept(stays).is_some());

    // The community has no docs for you any more.
    f.pages.is_left.store(true, Ordering::SeqCst);
    f.connects();
    assert!(eventually(|| f.kept(stays).is_none()).await);
}

#[tokio::test]
async fn a_community_you_left_and_a_server_without_docs_leave_no_page_here() {
    let f = fixture().await;
    let id = f.opened_lately("a").await;
    f.is_in(&[]).await;
    assert_eq!(f.kept(id), None);
    f.is_in(&[f.workspace]).await;
    let id = f.opened_lately("b").await;
    connected(&f.client.shared, false);
    assert!(eventually(|| f.kept(id).is_none()).await);
}

#[tokio::test]
async fn a_list_without_an_open_page_has_it_asked_for_again() {
    let f = fixture().await;
    let id = f.has_page("Only for some.");
    f.client.shared.live_docs.lock().connected = true;
    let live = f.open(id);
    assert!(is(&live, LiveState::Live).await);
    assert!(eventually(|| f.kept(id).is_some()).await);
    f.loses(id);
    f.client.docs(f.workspace).await.unwrap();
    assert_eq!(f.kept(id), None, "before the list is shown");
    assert!(is(&live, LiveState::Gone).await);
    // The connection goes before the server could say more.
    f.connection_goes();
    assert_eq!((live.text().as_str(), f.kept(id)), ("", None));
}

/// The server says that this device doesn't have it open any more, which may be because it was
/// closed to you: it's asked for again a moment later, but you've left it by then.
#[tokio::test]
async fn a_page_thats_over_goes_from_the_disk_also_if_you_leave_it_at_once() {
    let f = fixture().await;
    let (id, live) = f.at_page("Only for some.").await;
    f.loses(id);
    LiveDocs::over(&f.client.shared, id);
    drop(live);
    assert!(eventually(|| f.kept(id).is_none()).await);

    // Or the connection goes, while you still look at it.
    let (id, live) = f.at_page("Only for some.").await;
    LiveDocs::over(&f.client.shared, id);
    f.connection_goes();
    assert!(eventually(|| f.kept(id).is_none()).await);
    drop(live);

    // Or it's heard only once nobody has it open here.
    let id = f.opened_lately("Only for some.").await;
    LiveDocs::over(&f.client.shared, id);
    assert!(eventually(|| f.kept(id).is_none()).await);
}

#[tokio::test]
async fn a_page_thats_over_and_still_yours_is_kept_anew() {
    let f = fixture().await;
    let (id, live) = f.at_page("Be kind.").await;
    f.says(id, "Be very kind.");
    LiveDocs::over(&f.client.shared, id);
    assert!(eventually(|| f.kept(id).as_deref() == Some("Be very kind.")).await);
    assert!(is(&live, LiveState::Live).await);
}

/// Closing the app, and signing out, wait for what runs until then. A request here is given up
/// after a second: with ten communities, that would be ten.
#[tokio::test]
async fn closing_doesnt_wait_for_a_silent_server() {
    let f = fixture_answering_after(Duration::from_secs(60 * 60)).await;
    let sh = &f.client.shared;
    let workspaces: Vec<_> = (0..10).map(|_| WorkspaceId::new()).collect();
    f.is_in(&workspaces).await;
    for workspace in workspaces {
        f.lost(workspace, 2).await;
    }
    sh.live_docs.lock().connected = true;
    let looks = tokio::spawn(look_after(sh.clone()));
    assert!(eventually(|| !f.server.bodies("GET /v1/workspaces/").is_empty()).await);
    sh.cancel.cancel();
    let ends = tokio::time::timeout(Duration::from_secs(5), looks).await;
    ends.expect("it waits for the server").unwrap();
}

#[tokio::test]
async fn a_community_whose_list_fails_holds_up_no_other() {
    let f = fixture().await;
    let (sh, other) = (&f.client.shared, WorkspaceId::new());
    f.is_in(&[f.workspace, other]).await;
    f.lost(f.workspace, 2).await;
    f.lost(other, 2).await;
    let left = || sh.cache.workspaces_of_doc_pages(i64::MAX).unwrap();
    let asked = left();
    assert_eq!(asked.len(), 2);
    *f.pages.fails_for.lock().unwrap() = Some(asked[0]);
    assert!(ask(sh, i64::MAX).await.is_err(), "so that it's asked again");
    assert_eq!(left(), asked[..1]);
    *f.pages.fails_for.lock().unwrap() = None;
    ask(sh, i64::MAX).await.unwrap();
    assert_eq!(left(), []);
}

#[tokio::test]
async fn a_page_that_cant_be_deleted_from_the_disk_is_tried_again() {
    let f = fixture().await;
    let (id, live) = f.at_page("Only for some.").await;
    let disk = rusqlite::Connection::open(&f.path).unwrap();
    disk.execute_batch(
        "CREATE TRIGGER stays BEFORE DELETE ON doc_pages BEGIN SELECT RAISE(ABORT, 'no'); END;",
    )
    .unwrap();
    f.loses(id);
    LiveDocs::over(&f.client.shared, id);
    let open = live.open.clone();
    drop(live);
    let tries_again = || open.lock().keeping.forget_at > Some(Instant::now());
    assert!(eventually(tries_again).await);
    assert!(f.kept(id).is_some());
    disk.execute_batch("DROP TRIGGER stays;").unwrap();
    assert!(eventually(|| f.kept(id).is_none()).await);
    let is_done = || f.client.shared.live_docs.get(id).is_none();
    assert!(eventually(is_done).await, "and then it's let go");
}

/// The server doesn't tell a device that shows neither the page nor the list.
#[tokio::test]
async fn with_a_connection_the_lists_are_asked_for_once_a_day() {
    let f = fixture().await;
    let (sh, asked) = (&f.client.shared, || {
        f.server.bodies("GET /v1/workspaces/").len()
    });
    sh.live_docs.lock().connected = true;
    look(sh, now_ms() + 2 * DAY_MS).await;
    assert_eq!(asked(), 0, "nothing is kept");
    let (stays, lost) = (f.opened_lately("a").await, f.opened_lately("b").await);
    f.loses(lost);
    look(sh, now_ms() + 2 * DAY_MS).await;
    assert_eq!(asked(), 0, "nor can it be without a connection");
    sh.live_docs.lock().connected = true;
    look(sh, now_ms() + DAY_MS / 2).await;
    assert_eq!((asked(), f.kept(lost).is_some()), (0, true));
    look(sh, now_ms() + 2 * DAY_MS).await;
    assert_eq!((asked(), f.kept(lost)), (1, None));
    assert!(f.kept(stays).is_some());
    look(sh, now_ms() + DAY_MS / 2).await;
    assert_eq!(asked(), 1, "it was just listed");
    look(sh, now_ms() + 31 * DAY_MS).await;
    assert_eq!(f.kept(stays), None, "too long without a word");
}

#[tokio::test]
async fn another_page_than_the_one_asked_for_is_no_answer() {
    let f = fixture().await;
    let (a, b) = (f.has_page("a"), f.has_page("b"));
    f.client.shared.live_docs.lock().connected = true;
    f.pages.is_mixed_up.store(true, Ordering::SeqCst);
    let live = f.open(a);
    assert!(is(&live, LiveState::Offline).await);
    assert_eq!((live.text().as_str(), live.now().doc), ("", None));
    f.pages.is_mixed_up.store(false, Ordering::SeqCst);
    assert!(is(&live, LiveState::Live).await);
    assert_eq!(live.text(), "a");
    assert!(eventually(|| f.kept(a).as_deref() == Some("a")).await);
    assert_eq!(f.kept(b), None);
}

#[tokio::test]
async fn a_page_you_may_not_open_isnt_shown_from_the_disk_but_goes() {
    let f = fixture().await;
    let id = f.opened_lately("Only for some.").await;
    f.pages.is_forbidden.store(true, Ordering::SeqCst);
    f.client.shared.live_docs.lock().connected = true;
    let live = f.open(id);
    assert!(is(&live, LiveState::Gone).await);
    assert_eq!(live.text(), "");
    assert!(eventually(|| f.kept(id).is_none()).await);
}

#[tokio::test]
async fn whats_kept_is_what_the_server_has_and_not_what_you_wrote() {
    let f = fixture().await;
    let id = f.has_page("text");
    f.client.shared.live_docs.lock().connected = true;
    let live = f.open(id);
    assert!(is(&live, LiveState::Live).await);
    f.connection_goes();
    live.write(&DocEdit::replacing(0, 0, "my ")).unwrap();
    assert_eq!(live.now().kept_at, None, "it was open: you go on writing");
    assert!(eventually(|| f.client.keeps_unsent_docs() == 1).await);
    assert_eq!(f.kept(id).as_deref(), Some("text"));
    let unsent = f.client.shared.cache.unsent_docs(Some(id)).unwrap();
    assert_eq!(Going::kept(&unsent[0], false).page.text(), "my text");
}

#[tokio::test]
async fn what_others_write_while_its_open_is_kept_as_you_leave_it() {
    let f = fixture().await;
    let id = f.has_page("text");
    f.client.shared.live_docs.lock().connected = true;
    let live = f.open(id);
    assert!(is(&live, LiveState::Live).await);
    assert!(eventually(|| f.kept(id).is_some()).await);
    let edit = DocEditedDto {
        number: 8,
        id: DocEditId::new(),
        user_id: None,
        edit: DocEdit::replacing(0, 0, "new "),
    };
    let edited = DocEdited {
        doc_id: id,
        number: 8,
        edits: vec![edit],
    };
    LiveDocs::edited(&f.client.shared, edited);
    assert_eq!(live.text(), "new text");
    drop(live);
    assert!(eventually(|| f.kept(id).as_deref() == Some("new text")).await);
}

/// A page you lost may be on the disk for as long as the server can't be asked. With a
/// connection, it isn't shown while the server is asked.
#[tokio::test]
async fn with_a_connection_nothing_kept_is_shown_before_the_server_answers() {
    let f = fixture().await;
    let id = f.opened_lately("Only for some.").await;
    f.client.shared.live_docs.lock().connected = true;
    let live = f.client.open_doc(id);
    assert_eq!(
        (live.now().state, live.text().as_str()),
        (LiveState::Opening, "")
    );
    // It doesn't answer: that's as good as no connection.
    f.pages.is_broken.store(true, Ordering::SeqCst);
    tokio::spawn(run(f.client.shared.clone(), live.open.clone()));
    assert!(is(&live, LiveState::Offline).await);
    assert_eq!(live.text(), "Only for some.");
}

/// An edit that's told before the page was given isn't of what was kept.
#[test]
fn an_edit_told_before_the_page_isnt_put_into_whats_kept() {
    let page = KeptPage {
        doc: about(),
        text: "old".into(),
        seen_ms: 5,
    };
    let mut going = Going::with_page(Some(page), false);
    assert!(!going.is_known());
    going.hear_may_change(true);
    assert_eq!(going.may_write(), Err(CantWrite::NotYet));
    assert!(going.newest_page().is_none(), "nor is it kept as new");
}
