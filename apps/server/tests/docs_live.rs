//! Typing together in docs (`docs.live.v1`, docs/plans/2026-12-27-docs.md, slice 12): everyone
//! ends with the same text, nothing answered is lost, whoever loses a doc is out of it at once,
//! and nobody learns who is in one they don't see.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;
#[path = "support/tree.rs"]
mod tree;

use std::time::{Duration, Instant};

use futures_util::StreamExt;
use futures_util::future::join_all;
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, PATIENCE, Ws, comes_true, next_matching, with_docs};
use tokio::time::timeout;
use yapp_domain::{
    DocEdit, DocEditId, DocId, MAX_DOC_CHARS, MAX_DOC_VERSIONS_A_DAY, UserId, WorkspaceId,
};
use yapp_protocol::docs::{DocDto, DocSummaryDto, DocVersionsResponse};
use yapp_protocol::docs_live::{
    DocCursors, DocEdited, DocEditedDto, DocEditsResponse, DocOpenDto, DocSelection,
    OpenDocResponse,
};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{AuditAction, AuditLogResponse};
use yapp_server::app::Config;

const LIVE: [&str; 4] = ["docs.v1", "docs.tree.v1", "docs.access.v1", "docs.live.v1"];

/// Alice owns the workspace, and Mo helps her: both write. Bob is a member and reads.
struct Fx {
    c: Ctx,
    ws: WorkspaceId,
    alice: String,
    bob: String,
    mo: (UserId, String),
    doc: DocId,
}

impl Fx {
    /// With a page that says `text`.
    async fn new(pool: PgPool, text: &str) -> Fx {
        Fx::on(Ctx::with_docs(pool).await, text).await
    }

    async fn on(c: Ctx, text: &str) -> Fx {
        let ws = c.s.ws_a;
        let (alice, bob) = (c.login("alice").await, c.login("bob").await);
        let mo = c.joined("mo", ws, "admin").await;
        let body = json!({ "title": "Plan", "text": text });
        let made = c
            .post_json(&alice, &format!("/v1/workspaces/{ws}/docs"), &body)
            .await;
        let made: DocDto = made.json().await.unwrap();
        let doc = made.summary.id;
        Fx {
            c,
            ws,
            alice,
            bob,
            mo,
            doc,
        }
    }

    async fn close_to(&self, people: &[UserId]) {
        let now = sqlx::query_scalar("SELECT access_version FROM workspace_docs WHERE id = $1");
        let now: i32 = now
            .bind(self.doc.as_uuid())
            .fetch_one(&self.c.pool)
            .await
            .unwrap();
        let body = json!({ "everyone": false, "people": people, "roles": [], "from": now });
        let path = format!("/v1/docs/{}/access", self.doc);
        let r = self.c.put_json(&self.alice, &path, &body).await;
        assert_eq!(r.status(), StatusCode::OK, "{:?}", r.text().await);
    }
}

impl Ctx {
    async fn live(&self, token: &str) -> Ws {
        self.gateway_with(token, &LIVE).await
    }

    async fn try_open(&self, token: &str, doc: DocId, have: Option<u64>) -> reqwest::Response {
        let body = json!({ "have": have });
        self.put_json(token, &format!("/v1/docs/{doc}/open"), &body)
            .await
    }

    async fn open(&self, token: &str, doc: DocId, have: Option<u64>) -> OpenDocResponse {
        let r = self.try_open(token, doc, have).await;
        assert_eq!(r.status(), StatusCode::OK, "{:?}", r.text().await);
        r.json().await.unwrap()
    }

    async fn send(&self, token: &str, doc: DocId, body: Value) -> reqwest::Response {
        self.post_json(token, &format!("/v1/docs/{doc}/edits"), &body)
            .await
    }

    /// Put `text` at `at` in the text after the edit `on`: every edit since.
    async fn types(
        &self,
        token: &str,
        doc: DocId,
        on: u64,
        at: usize,
        text: &str,
    ) -> Vec<DocEditedDto> {
        let edit = DocEdit::replacing(at, 0, text);
        let body = json!({ "id": DocEditId::new(), "on": on, "edit": edit });
        let r = self.send(token, doc, body).await;
        assert_eq!(r.status(), StatusCode::OK, "{:?}", r.text().await);
        r.json::<DocEditsResponse>().await.unwrap().edits
    }

    async fn point(&self, token: &str, doc: DocId, on: u64, at: usize) -> StatusCode {
        let body = json!({ "on": on, "at": { "from": at, "to": at } });
        let path = format!("/v1/docs/{doc}/cursor");
        self.put_json(token, &path, &body).await.status()
    }

    async fn doc_versions(&self, token: &str, doc: DocId) -> DocVersionsResponse {
        let r = self.get(token, &format!("/v1/docs/{doc}/versions")).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn read_doc(&self, token: &str, doc: DocId) -> DocDto {
        let r = self.get(token, &format!("/v1/docs/{doc}")).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn watch(&self, token: &str, ws: WorkspaceId) {
        let path = format!("/v1/workspaces/{ws}/docs/watching");
        let r = self.put_json(token, &path, &json!({})).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    /// As if everything stored about docs so far was `ago` older.
    async fn later(&self, ago: &str) {
        for sql in [
            "UPDATE workspace_doc_versions SET changed_at = changed_at - $1::interval",
            "UPDATE workspace_doc_texts SET since = since - $1::interval, \
             changed_at = changed_at - $1::interval",
            "UPDATE workspace_doc_edits SET at = at - $1::interval",
        ] {
            sqlx::query(sql)
                .bind(ago)
                .execute(&self.pool)
                .await
                .unwrap();
        }
    }
}

impl Fx {
    /// As if Mo had made `edit` `many` times, which left `text`: in no version yet, and before
    /// this server started.
    async fn mo_made(&self, many: i64, edit: &Value, text: &str) {
        let edits = "INSERT INTO workspace_doc_edits (doc_id, number, user_id, edit_id, edit) \
                     SELECT $1, n, $2, gen_random_uuid(), $3 FROM generate_series(1, $4) n";
        let edits = sqlx::query(edits).bind(self.doc.as_uuid());
        let edits = edits.bind(self.mo.0.as_uuid()).bind(edit).bind(many);
        edits.execute(&self.c.pool).await.unwrap();
        let now = "INSERT INTO workspace_doc_texts (doc_id, number, body, in_version, since) \
                   VALUES ($1, $2, $3, 0, now())";
        let now = sqlx::query(now).bind(self.doc.as_uuid());
        let now = now.bind(many).bind(text);
        now.execute(&self.c.pool).await.unwrap();
    }
}

fn applied(text: &str, edits: &[DocEditedDto]) -> String {
    let next = |text: String, edit: &DocEditedDto| edit.edit.apply(&text).unwrap();
    edits.iter().fold(text.to_owned(), next)
}

async fn edited(ws: &mut Ws) -> DocEdited {
    let pick = |f| match f {
        ServerFrame::DocEdited(edited) => Some(edited),
        _ => None,
    };
    next_matching(ws, "doc.edited", pick).await
}

async fn over(ws: &mut Ws, doc: DocId) {
    let pick = |f| match f {
        ServerFrame::DocOver { doc_id } if doc_id == doc => Some(()),
        _ => None,
    };
    next_matching(ws, "doc.over", pick).await;
}

/// The first `doc.people` that names just `people`.
async fn people(ws: &mut Ws, people: &[UserId]) {
    let pick = |f| match f {
        ServerFrame::DocPeople(now) => {
            let now: Vec<UserId> = now.people.people.iter().map(|p| p.user_id).collect();
            (now == people).then_some(())
        }
        _ => None,
    };
    next_matching(ws, &format!("doc.people with {people:?}"), pick).await;
}

async fn cursors(ws: &mut Ws, pick: impl Fn(&DocCursors) -> bool) -> DocCursors {
    let pick = |f| match f {
        ServerFrame::DocCursors(now) if pick(&now) => Some(now),
        _ => None,
    };
    next_matching(ws, "doc.cursors", pick).await
}

async fn open_docs(ws: &mut Ws) -> Vec<DocOpenDto> {
    let heard = async {
        while let Some(frame) = ws.next().await {
            let text = frame.unwrap().into_text().unwrap_or_default();
            if let Ok(Some(ServerFrame::DocsOpen(now))) = ServerFrame::decode(&text) {
                return now.docs;
            }
        }
        panic!("the connection closed");
    };
    // Told every three seconds at most.
    timeout(PATIENCE, heard).await.expect("docs.open in time")
}

#[sqlx::test(migrations = "./migrations")]
async fn what_two_type_at_once_ends_the_same_for_both_and_for_who_reads(pool: PgPool) {
    let f = Fx::new(pool, "Bring bread").await;
    let c = &f.c;
    let mut bobs = c.live(&f.bob).await;
    let first = c.open(&f.alice, f.doc, None).await;
    assert_eq!(
        (first.number, first.text.as_deref()),
        (0, Some("Bring bread"))
    );
    assert_eq!(first.doc.may_change, Some(true));
    c.open(&f.mo.1, f.doc, None).await;
    c.open(&f.bob, f.doc, None).await;

    let alices = c.types(&f.alice, f.doc, 0, 6, "good ").await;
    assert_eq!(alices.iter().map(|e| e.number).collect::<Vec<_>>(), [1]);
    assert_eq!(alices[0].user_id, Some(c.s.alice));
    // Mo hadn't seen it.
    let mos = c.types(&f.mo.1, f.doc, 0, 11, " and jam").await;
    assert_eq!(mos.iter().map(|e| e.number).collect::<Vec<_>>(), [1, 2]);
    let end = "Bring good bread and jam";
    assert_eq!(applied("Bring bread", &mos), end);

    let mut seen = Vec::new();
    while seen.len() < 2 {
        let more = edited(&mut bobs).await;
        assert_eq!(more.number, seen.len() as u64 + more.edits.len() as u64);
        seen.extend(more.edits);
    }
    assert_eq!(seen, mos, "in their order, as the server has them");

    let path = format!("/v1/docs/{}/edits?after=1", f.doc);
    let missed = c.get(&f.bob, &path).await.json::<DocEditsResponse>().await;
    assert_eq!(missed.unwrap().edits, mos[1..]);
    let since = c.open(&f.alice, f.doc, Some(1)).await;
    assert_eq!(
        (since.number, since.text, since.edits),
        (2, None, mos[1..].to_vec())
    );
    let ahead = c.open(&f.alice, f.doc, Some(99)).await;
    assert_eq!(
        ahead.text.as_deref(),
        Some(end),
        "what never was is read anew"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn an_edit_sent_twice_is_done_once(pool: PgPool) {
    let f = Fx::new(pool, "").await;
    let c = &f.c;
    c.open(&f.alice, f.doc, None).await;
    c.open(&f.mo.1, f.doc, None).await;
    let id = DocEditId::new();
    let body = json!({ "id": id, "on": 0, "edit": DocEdit::replacing(0, 0, "once") });
    let first = c.send(&f.alice, f.doc, body.clone()).await;
    let first: DocEditsResponse = first.json().await.unwrap();
    let again = c.send(&f.alice, f.doc, body.clone()).await;
    assert_eq!(again.json::<DocEditsResponse>().await.unwrap(), first);
    // Nobody learns whose it is, or gets it as theirs.
    let theirs = c.send(&f.mo.1, f.doc, body.clone()).await;
    assert_eq!(theirs.status(), StatusCode::BAD_REQUEST);

    // Both at once, too.
    let two = json!({ "id": DocEditId::new(), "on": 1, "edit": DocEdit::replacing(4, 0, "!") });
    let (a, b) = tokio::join!(
        c.send(&f.alice, f.doc, two.clone()),
        c.send(&f.alice, f.doc, two)
    );
    assert_eq!((a.status(), b.status()), (StatusCode::OK, StatusCode::OK));
    assert_eq!(c.open(&f.alice, f.doc, None).await.text.unwrap(), "once!");
}

#[sqlx::test(migrations = "./migrations")]
async fn an_edit_sent_again_is_answered_only_to_who_may_still_write(pool: PgPool) {
    let f = Fx::new(pool, "").await;
    let c = &f.c;
    c.open(&f.alice, f.doc, None).await;
    c.open(&f.mo.1, f.doc, None).await;
    let body = json!({ "id": DocEditId::new(), "on": 0, "edit": DocEdit::replacing(0, 0, "a") });
    let first = c.send(&f.mo.1, f.doc, body.clone()).await;
    assert_eq!(first.status(), StatusCode::OK);
    // Alice's next letter waits for the database, and Mo's own, sent again, for hers.
    let mut tx = c.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE workspace_doc_edits IN EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await
        .unwrap();
    let hers = json!({ "id": DocEditId::new(), "on": 1, "edit": DocEdit::replacing(1, 0, "b") });
    let again = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        c.send(&f.mo.1, f.doc, body).await
    };
    let loses = async {
        tokio::time::sleep(Duration::from_millis(600)).await;
        let path = format!("/v1/workspaces/{}/members/{}/role", f.ws, f.mo.0);
        let role = json!({ "role": "member" });
        let r = c.put_json(&f.alice, &path, &role).await;
        assert!(r.status().is_success(), "{:?}", r.text().await);
        tx.commit().await.unwrap();
    };
    let (hers, again, ()) = tokio::join!(c.send(&f.alice, f.doc, hers), again, loses);
    assert_eq!(hers.status(), StatusCode::OK);
    assert_eq!(again.status(), StatusCode::CONFLICT, "asked anew");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_page_that_was_only_looked_at_is_soon_out_of_memory(pool: PgPool) {
    let f = Fx::new(pool, "Notes").await;
    let c = &f.c;
    let held = || c.srv.state().docs_live.in_memory().0;
    c.open(&f.bob, f.doc, None).await;
    let path = format!("/v1/docs/{}/open", f.doc);
    c.delete(&f.bob, &path).await;
    assert_eq!(held(), 1);
    assert!(comes_true(async || held() == 0).await);

    // One that somebody wrote in stays for the version that's due.
    c.open(&f.alice, f.doc, None).await;
    c.types(&f.alice, f.doc, 0, 0, "a").await;
    c.delete(&f.alice, &path).await;
    tokio::time::sleep(Duration::from_secs(8)).await;
    assert_eq!(held(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn only_so_much_of_docs_is_held_in_memory(pool: PgPool) {
    let config = Config {
        docs_in_memory: 100_000,
        ..with_docs()
    };
    let f = Fx::on(Ctx::with_config(pool, config).await, "").await;
    let c = &f.c;
    let mut pages = Vec::new();
    for title in ["A", "B", "C", "D"] {
        let body = json!({ "title": title, "text": "a".repeat(40_000) });
        let path = format!("/v1/workspaces/{}/docs", f.ws);
        let made = c.post_json(&f.alice, &path, &body).await;
        let made: DocDto = made.json().await.unwrap();
        pages.push(made.summary.id);
    }
    for page in &pages[..3] {
        c.open(&f.alice, *page, None).await;
    }
    let (count, bytes) = c.srv.state().docs_live.in_memory();
    assert!(count == 3 && bytes > 120_000, "{count}, {bytes}");
    let r = c.try_open(&f.alice, pages[3], None).await;
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(r.text().await.unwrap().contains("too many pages are open"));
    // Whoever writes already goes on, and room is made of what nobody writes in.
    c.types(&f.alice, pages[0], 0, 0, "b").await;
    let opened = async || {
        let r = c.try_open(&f.alice, pages[3], None).await;
        r.status() == StatusCode::OK
    };
    assert!(comes_true(opened).await);
    // So the first ones are read again once somebody writes there.
    tokio::time::sleep(Duration::from_secs(8)).await;
    for page in &pages[..2] {
        c.open(&f.alice, *page, None).await;
    }
    assert_eq!(c.types(&f.alice, pages[1], 0, 0, "b").await[0].number, 1);
    assert_eq!(c.types(&f.alice, pages[0], 1, 0, "b").await[0].number, 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn only_who_has_it_open_and_may_change_it_writes(pool: PgPool) {
    let f = Fx::new(pool, "Rules").await;
    let c = &f.c;
    c.for_managers(f.doc).await;
    let body = |on: u64, edit: DocEdit| json!({ "id": DocEditId::new(), "on": on, "edit": edit });
    let hi = || DocEdit::replacing(0, 0, "hi");
    let closed = c.send(&f.alice, f.doc, body(0, hi())).await;
    assert_eq!(closed.status(), StatusCode::CONFLICT, "not open");
    c.open(&f.bob, f.doc, None).await;
    let reads = c.send(&f.bob, f.doc, body(0, hi())).await;
    assert_eq!(reads.status(), StatusCode::FORBIDDEN);
    assert_eq!(c.point(&f.bob, f.doc, 0, 1).await, StatusCode::FORBIDDEN);

    let carol = c.login("carol").await;
    let stranger = c.try_open(&carol, f.doc, None).await;
    assert_eq!(stranger.status(), StatusCode::NOT_FOUND);
    let folder = c.folder(&f.alice, f.ws, "Old", None).await;
    let r = c.try_open(&f.alice, folder, None).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST, "a folder has no text");

    c.open(&f.alice, f.doc, None).await;
    let long = "x".repeat(MAX_DOC_CHARS);
    for (on, edit) in [
        (0, DocEdit::replacing(6, 0, "past its end")),
        (0, DocEdit::replacing(0, 0, long)),
        (0, DocEdit::replacing(0, 0, "a\u{202e}b")),
    ] {
        let r = c.send(&f.alice, f.doc, body(on, edit)).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    }
    let ahead = c.send(&f.alice, f.doc, body(5, hi())).await;
    assert_eq!(ahead.status(), StatusCode::CONFLICT, "after what never was");
    assert_eq!(c.open(&f.alice, f.doc, None).await.text.unwrap(), "Rules");

    // Closed again, by the one who had it open.
    let r = c
        .delete(&f.alice, &format!("/v1/docs/{}/open", f.doc))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let closed = c.send(&f.alice, f.doc, body(0, hi())).await;
    assert_eq!(closed.status(), StatusCode::CONFLICT);
}

#[sqlx::test(migrations = "./migrations")]
async fn everything_answered_is_there_after_the_server_starts_again(pool: PgPool) {
    let mut f = Fx::new(pool, "").await;
    f.c.open(&f.alice, f.doc, None).await;
    // More than are stored one by one before the whole text is.
    for n in 0..47 {
        f.c.types(&f.alice, f.doc, n, n as usize, "a").await;
    }
    f.c.restart().await;
    let again = f.c.open(&f.alice, f.doc, Some(45)).await;
    assert_eq!((again.number, again.edits.len()), (47, 2));
    let whole = f.c.open(&f.alice, f.doc, None).await;
    assert_eq!(whole.text.unwrap(), "a".repeat(47));
    let more = f.c.types(&f.alice, f.doc, 40, 0, "b").await;
    assert_eq!(more.last().unwrap().number, 48);
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_reads_a_page_gets_what_was_typed_and_makes_no_version(pool: PgPool) {
    let f = Fx::new(pool, "one").await;
    let c = &f.c;
    c.open(&f.alice, f.doc, None).await;
    c.types(&f.alice, f.doc, 0, 3, "!").await;
    c.later("4 minutes").await;
    for reader in [&f.bob, &f.mo.1, &f.alice] {
        let read = c.read_doc(reader, f.doc).await;
        assert_eq!((read.text.as_str(), read.number), ("one!", Some(1)));
        assert_eq!(read.summary.version, 1);
        assert_eq!(read.summary.changed_by.unwrap().id, c.s.alice);
        let ago = time::OffsetDateTime::now_utc() - read.summary.changed_at;
        assert!(
            (3..6).contains(&ago.whole_minutes()),
            "when she typed: {ago}"
        );
    }
    let kept = c.doc_versions(&f.mo.1, f.doc).await;
    assert_eq!((kept.versions.len(), kept.changed_since), (1, true));
    let first = &kept.versions[0];
    let ago = time::OffsetDateTime::now_utc() - first.changed_at;
    assert!(ago.whole_minutes() < 6, "{ago}");
    let path = format!("/v1/docs/{}/versions/1", f.doc);
    let was: DocDto = c.get(&f.mo.1, &path).await.json().await.unwrap();
    assert_eq!((was.text.as_str(), was.number), ("one", None));
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_that_saves_whole_pages_saves_past_whats_typed(pool: PgPool) {
    let f = Fx::new(pool, "one\n\ntwo\n\nthree").await;
    let c = &f.c;
    c.open(&f.alice, f.doc, None).await;
    c.types(&f.alice, f.doc, 0, 3, "!").await;
    let read = c.read_doc(&f.mo.1, f.doc).await;
    assert_eq!(read.text, "one!\n\ntwo\n\nthree");

    // Alice goes on typing while Mo changes something else in what they read.
    c.types(&f.alice, f.doc, 1, 4, "!!").await;
    let mut alices = c.live(&f.alice).await;
    let put = async |(version, number): (u32, Option<u64>), title: &str, text: &str| {
        let body = json!({ "title": title, "text": text, "version": version, "number": number });
        c.put_json(&f.mo.1, &format!("/v1/docs/{}", f.doc), &body)
            .await
    };
    // Which text it was written on has to be said: Alice's first "!" would be there twice.
    let unsaid = put((1, None), "Plans", "one!\n\ntwo\n\nthree and four").await;
    assert_eq!(unsaid.status(), StatusCode::CONFLICT);
    let never = put((1, Some(9)), "Plans", "nine").await;
    assert_eq!(never.status(), StatusCode::CONFLICT);
    let r = put((1, read.number), "Plans", "one!\n\ntwo\n\nthree and four").await;
    assert_eq!(r.status(), StatusCode::OK, "{:?}", r.text().await);
    let saved: DocDto = r.json().await.unwrap();
    assert_eq!(
        saved.text, "one!!!\n\ntwo\n\nthree and four",
        "both are in it"
    );
    assert_eq!((saved.summary.version, saved.number), (3, Some(3)));
    // What Alice typed until then is a version of its own.
    let path = format!("/v1/docs/{}/versions/2", f.doc);
    let was: DocDto = c.get(&f.alice, &path).await.json().await.unwrap();
    assert_eq!(was.text, "one!!!\n\ntwo\n\nthree");
    assert_eq!(was.summary.changed_by.unwrap().id, c.s.alice);
    // In either order.
    let (mut edit, mut title) = (None, None);
    while edit.is_none() || title.is_none() {
        let pick = |f| match f {
            ServerFrame::DocEdited(now) if now.number == 3 => Some((Some(now), None)),
            ServerFrame::DocChanged { title, .. } => title.map(|title| (None, Some(title))),
            _ => None,
        };
        let heard = next_matching(&mut alices, "the edit and the title", pick).await;
        (edit, title) = (edit.or(heard.0), title.or(heard.1));
    }
    assert_eq!(edit.unwrap().edits.last().unwrap().user_id, Some(f.mo.0));
    assert_eq!(title.unwrap(), "Plans");

    let late = put((1, Some(1)), "Plans", "all of it").await;
    assert_eq!(late.status(), StatusCode::CONFLICT);
    let same = put((3, saved.number), "Plans", &saved.text).await;
    assert_eq!(same.json::<DocDto>().await.unwrap().summary.version, 3);
    let open = c.open(&f.alice, f.doc, None).await;
    assert_eq!((open.number, open.text.unwrap()), (3, saved.text));
    let kept = c.doc_versions(&f.alice, f.doc).await;
    // Alice's first is gone: she wrote the second within a few minutes.
    assert!(!kept.changed_since);
    let kept: Vec<u32> = kept.versions.iter().map(|v| v.version).collect();
    assert_eq!(kept[..2], [3, 2]);
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_wipes_the_history_by_saving_a_lot(pool: PgPool) {
    let f = Fx::new(pool, "as it was").await;
    let c = &f.c;
    c.later("3 days").await;
    let (_, tom) = c.joined("tom", f.ws, "admin").await;
    let save = async |who: &str, version: usize, text: &str| {
        let body = json!({ "title": "Plan", "text": text, "version": version });
        let r = c.put_json(who, &format!("/v1/docs/{}", f.doc), &body).await;
        assert_eq!(r.status(), StatusCode::OK, "{:?}", r.text().await);
    };
    save(&f.alice, 1, "what Alice wrote just now").await;
    // Two who take turns, in the same hour: what one person saves in a moment is one anyway.
    for version in 2..=70 {
        let who = [&tom, &f.mo.1][version % 2];
        save(who, version, &format!("spam {version}")).await;
    }
    let kept = c.doc_versions(&f.alice, f.doc).await.versions;
    let versions: Vec<u32> = kept.iter().map(|v| v.version).collect();
    assert_eq!(
        (versions[0], &versions[versions.len() - 2..]),
        (71, &[2, 1][..])
    );
    assert!(kept.len() <= MAX_DOC_VERSIONS_A_DAY + 2, "{versions:?}");
    for (version, text) in [(1, "as it was"), (2, "what Alice wrote just now")] {
        let path = format!("/v1/docs/{}/versions/{version}", f.doc);
        let was: DocDto = c.get(&f.alice, &path).await.json().await.unwrap();
        assert_eq!(was.text, text);
    }
    // Those whose versions went are named on the next one, which stays its writer's.
    let named = kept.iter().filter(|v| v.authors.len() == 2).count();
    assert!(named > 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn what_was_typed_last_comes_back_from_the_bin(pool: PgPool) {
    let f = Fx::new(pool, "one").await;
    let c = &f.c;
    let mut mos = c.live(&f.mo.1).await;
    c.open(&f.mo.1, f.doc, None).await;
    c.types(&f.mo.1, f.doc, 0, 3, " two").await;
    // Only for some, which stays so.
    f.close_to(&[f.mo.0]).await;
    assert_eq!(c.deleted(&f.alice, f.doc, 0).await, StatusCode::NO_CONTENT);
    over(&mut mos, f.doc).await;
    let shut = c.try_open(&f.mo.1, f.doc, Some(1)).await;
    assert_eq!(shut.status(), StatusCode::NOT_FOUND);
    assert_eq!(c.restored(&f.mo.1, f.doc).await, StatusCode::NO_CONTENT);
    let back = c.open(&f.mo.1, f.doc, None).await;
    assert_eq!((back.number, back.text.as_deref()), (1, Some("one two")));
    let bob = c.try_open(&f.bob, f.doc, None).await;
    assert_eq!(bob.status(), StatusCode::NOT_FOUND, "it isn't for him");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_version_names_everybody_who_wrote_it(pool: PgPool) {
    let config = Config {
        doc_upkeep_every: Duration::from_millis(50),
        ..with_docs()
    };
    let f = Fx::on(Ctx::with_config(pool, config).await, "").await;
    let c = &f.c;
    let mut writers = vec![(c.s.alice, f.alice.clone()), f.mo.clone()];
    for name in ["ada", "tom", "kim"] {
        writers.push(c.joined(name, f.ws, "admin").await);
    }
    for (n, (_, token)) in writers.iter().enumerate() {
        c.open(token, f.doc, None).await;
        c.types(token, f.doc, n as u64, n, "x").await;
    }
    // Kim last, and Alice once more: she's there once.
    c.types(&f.alice, f.doc, 5, 5, "y").await;
    let who = |doc: &DocSummaryDto| {
        let named: Vec<UserId> = doc.authors.iter().map(|user| user.id).collect();
        (
            doc.changed_by.as_ref().map(|by| by.id),
            named,
            doc.more_authors,
        )
    };
    let (alice, mo, ada) = (writers[0].0, writers[1].0, writers[2].0);
    let all = (Some(alice), vec![alice, mo, ada], 2);
    let is = async |n: usize| c.doc_versions(&f.alice, f.doc).await.versions.len() == n;
    c.later("6 minutes").await;
    assert!(comes_true(async || is(2).await).await, "writing paused");
    let kept = c.doc_versions(&f.alice, f.doc).await.versions;
    assert_eq!(who(&kept[0]), all);
    assert_eq!(who(&kept[1]), (Some(alice), vec![], 0), "just her");
    assert_eq!(who(&c.read_doc(&f.bob, f.doc).await.summary), all);

    // The log has each of them, once.
    let log = c
        .get(&f.alice, &format!("/v1/workspaces/{}/audit", f.ws))
        .await;
    let log: AuditLogResponse = log.json().await.unwrap();
    let changed = log
        .entries
        .iter()
        .filter(|e| e.action == AuditAction::DocChanged);
    let mut changed: Vec<UserId> = changed.map(|e| e.actor.as_ref().unwrap().id).collect();
    changed.sort();
    let mut those: Vec<UserId> = writers.iter().map(|(id, _)| *id).collect();
    those.sort();
    assert_eq!(changed, those);

    // Then it begins anew, and what's undone is nobody's.
    c.types(&writers[3].1, f.doc, 6, 0, "z").await;
    let edit = DocEdit::replacing(0, 1, "");
    let body = json!({ "id": DocEditId::new(), "on": 7, "edit": edit });
    let r = c.send(&writers[3].1, f.doc, body).await;
    assert_eq!(r.status(), StatusCode::OK);
    c.later("6 minutes").await;
    let seen_to = async || !c.doc_versions(&f.alice, f.doc).await.changed_since;
    assert!(comes_true(seen_to).await);
    assert!(is(2).await, "it says what it did");
    c.types(&f.mo.1, f.doc, 8, 0, "m").await;
    c.later("6 minutes").await;
    assert!(comes_true(async || is(3).await).await);
    let kept = c.doc_versions(&f.alice, f.doc).await.versions;
    assert_eq!(who(&kept[0]), (Some(mo), vec![], 0));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_version_of_what_you_read_isnt_somebody_elses(pool: PgPool) {
    let config = Config {
        doc_upkeep_every: Duration::from_millis(50),
        ..with_docs()
    };
    let f = Fx::on(Ctx::with_config(pool, config).await, "one").await;
    let c = &f.c;
    c.open(&f.alice, f.doc, None).await;
    c.types(&f.alice, f.doc, 0, 3, " two").await;
    let read = c.read_doc(&f.mo.1, f.doc).await;
    c.later("6 minutes").await;
    let is = async |n: usize| c.doc_versions(&f.alice, f.doc).await.versions.len() == n;
    assert!(comes_true(async || is(2).await).await, "writing paused");
    let save = async |on: &DocDto, title: &str, text: &str| {
        let body = json!({
            "title": title, "text": text, "version": on.summary.version, "number": on.number,
        });
        let path = format!("/v1/docs/{}", f.doc);
        c.put_json(&f.mo.1, &path, &body).await
    };
    let r = save(&read, "Plan", "one two three").await;
    assert_eq!(r.status(), StatusCode::OK, "{:?}", r.text().await);
    let saved: DocDto = r.json().await.unwrap();
    assert_eq!(
        (saved.summary.version, saved.text.as_str()),
        (3, "one two three")
    );

    // Another name is.
    assert_eq!(
        save(&saved, "Plans", &saved.text).await.status(),
        StatusCode::OK
    );
    let late = save(&saved, "Plan", "one").await;
    assert_eq!(late.status(), StatusCode::CONFLICT);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_version_comes_after_a_pause_and_old_edits_go(pool: PgPool) {
    let config = Config {
        doc_upkeep_every: Duration::from_millis(50),
        ..with_docs()
    };
    let f = Fx::on(Ctx::with_config(pool, config).await, "").await;
    let c = &f.c;
    let other = c.page(&f.alice, f.ws, "Other", None).await;
    let versions = async |doc: DocId| -> i32 {
        let sql = sqlx::query_scalar("SELECT version FROM workspace_docs WHERE id = $1");
        sql.bind(doc.as_uuid()).fetch_one(&c.pool).await.unwrap()
    };
    let left = async || -> i64 {
        let sql = sqlx::query_scalar("SELECT count(*) FROM workspace_doc_edits");
        sql.fetch_one(&c.pool).await.unwrap()
    };
    for doc in [f.doc, other] {
        c.open(&f.alice, doc, None).await;
    }
    c.types(&f.alice, other, 0, 0, "a").await;
    c.later("2 minutes").await;
    c.types(&f.alice, f.doc, 0, 0, "b").await;
    c.later("4 minutes").await;
    assert!(comes_true(async || versions(other).await == 2).await);
    assert_eq!(versions(f.doc).await, 1, "for all we know they still write");
    c.later("2 minutes").await;
    assert!(comes_true(async || versions(f.doc).await == 2).await);

    assert_eq!(left().await, 2);
    c.later("8 days").await;
    assert!(comes_true(async || left().await == 0).await);
    // Whoever was away for longer starts from the text there is, and what they wrote on the
    // old one can't be put in.
    let mut f = f;
    f.c.restart().await;
    let c = &f.c;
    let now = c.open(&f.alice, f.doc, Some(0)).await;
    assert_eq!((now.number, now.text.as_deref()), (1, Some("b")));
    let body = json!({ "id": DocEditId::new(), "on": 0, "edit": DocEdit::replacing(0, 0, "c") });
    let r = c.send(&f.alice, f.doc, body).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert_eq!(c.types(&f.alice, f.doc, 1, 1, "c").await[0].number, 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_loses_a_doc_is_out_of_it_and_hears_no_more(pool: PgPool) {
    let f = Fx::new(pool, "Secret").await;
    let c = &f.c;
    let dan = c.joined("dan", f.ws, "member").await;
    let folder = c.folder(&f.alice, f.ws, "Board", None).await;
    let quiet = async |ws: &mut Ws, why: &str| {
        // Something said to everyone, after which it would have come.
        while let Ok(Some(Ok(frame))) = timeout(Duration::from_millis(400), ws.next()).await {
            let text = frame.into_text().unwrap_or_default();
            for word in ["doc.edited", "doc.people", "doc.cursors", "docs.open"] {
                assert!(!text.contains(word), "{why}: {text}");
            }
        }
    };
    for way in ["access", "move", "removed"] {
        let (mut dans, mut alices) = (c.live(&dan.1).await, c.live(&f.alice).await);
        c.open(&f.alice, f.doc, None).await;
        c.watch(&dan.1, f.ws).await;
        let number = c.open(&dan.1, f.doc, None).await.number;
        people(&mut alices, &[c.s.alice, dan.0]).await;

        match way {
            "access" => f.close_to(&[c.s.alice]).await,
            "move" => {
                let now = sqlx::query("UPDATE workspace_docs SET access_version = 1 WHERE id = $1");
                now.bind(folder.as_uuid()).execute(&c.pool).await.unwrap();
                let body =
                    json!({ "everyone": false, "people": [c.s.alice], "roles": [], "from": 1 });
                let r = c
                    .put_json(&f.alice, &format!("/v1/docs/{folder}/access"), &body)
                    .await;
                assert_eq!(r.status(), StatusCode::OK);
                let moved = c.moved(&f.alice, f.doc, Some(folder)).await;
                assert_eq!(moved, StatusCode::NO_CONTENT);
            }
            _ => {
                let path = format!("/v1/workspaces/{}/members/{}", f.ws, dan.0);
                assert_eq!(
                    c.delete(&f.alice, &path).await.status(),
                    StatusCode::NO_CONTENT
                );
            }
        }
        // At once: no frame has to come first.
        let edit = DocEdit::replacing(0, 0, "x");
        let body = json!({ "id": DocEditId::new(), "on": number, "edit": edit });
        let r = c.send(&dan.1, f.doc, body).await;
        assert_eq!(r.status(), StatusCode::CONFLICT, "{way}");
        let r = c
            .get(&dan.1, &format!("/v1/docs/{}/edits?after=0", f.doc))
            .await;
        assert_eq!(r.status(), StatusCode::CONFLICT, "{way}");
        let r = c.try_open(&dan.1, f.doc, None).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{way}");
        if way != "removed" {
            // Whoever is removed has their connection closed instead.
            over(&mut dans, f.doc).await;
        }
        c.types(&f.alice, f.doc, number, 0, "s").await;
        people(&mut alices, &[c.s.alice]).await;
        if way == "removed" {
            // What was sent before may still be on its way; what was written since isn't.
            let later = format!("\"number\":{}", number + 1);
            let ends = async {
                while let Some(Ok(frame)) = dans.next().await {
                    let text = frame.into_text().unwrap_or_default();
                    assert!(!text.contains(&later), "{text}");
                }
            };
            timeout(PATIENCE, ends).await.expect("the connection ends");
        } else {
            quiet(&mut dans, way).await;
        }
        // As it was, for the next way.
        let sql = "UPDATE workspace_docs SET seen_by_some = false, parent_id = NULL WHERE id = $1";
        sqlx::query(sql)
            .bind(f.doc.as_uuid())
            .execute(&c.pool)
            .await
            .unwrap();
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_may_only_read_from_now_on_stays_and_reads(pool: PgPool) {
    let f = Fx::new(pool, "Notes").await;
    let c = &f.c;
    c.for_managers(f.doc).await;
    c.open(&f.mo.1, f.doc, None).await;
    c.types(&f.mo.1, f.doc, 0, 0, "a").await;
    let path = format!("/v1/workspaces/{}/members/{}/role", f.ws, f.mo.0);
    let r = c
        .put_json(&f.alice, &path, &json!({ "role": "member" }))
        .await;
    assert!(r.status().is_success(), "{:?}", r.text().await);
    let path = format!("/v1/docs/{}/edits?after=0", f.doc);
    let r = c.get(&f.mo.1, &path).await;
    assert_eq!(r.status(), StatusCode::CONFLICT, "asked anew who they are");
    let again = c.open(&f.mo.1, f.doc, Some(1)).await;
    assert_eq!(again.doc.may_change, Some(false));
    let edit = DocEdit::replacing(0, 0, "x");
    let body = json!({ "id": DocEditId::new(), "on": 1, "edit": edit });
    let r = c.send(&f.mo.1, f.doc, body).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_only_reads_isnt_told_what_was_taken_out_before_they_came(pool: PgPool) {
    let f = Fx::new(pool, "Notes").await;
    let c = &f.c;
    c.for_managers(f.doc).await;
    let edits = async |who: &str, after: u64| {
        let path = format!("/v1/docs/{}/edits?after={after}", f.doc);
        c.get(who, &path).await
    };
    let numbers = |edits: &[DocEditedDto]| edits.iter().map(|e| e.number).collect::<Vec<_>>();
    let takes_out = async |on: u64| {
        let edit = DocEdit::replacing(0, 7, "");
        let body = json!({ "id": DocEditId::new(), "on": on, "edit": edit });
        assert_eq!(c.send(&f.alice, f.doc, body).await.status(), StatusCode::OK);
    };
    let mut bobs = c.live(&f.bob).await;
    c.open(&f.alice, f.doc, None).await;
    c.types(&f.alice, f.doc, 0, 0, "secret ").await;
    takes_out(1).await;
    // Whatever Bob says they have, it's the text as it is.
    for have in [None, Some(0), Some(1)] {
        let opened = c.open(&f.bob, f.doc, have).await;
        assert_eq!((opened.number, opened.edits.len()), (2, 0), "{have:?}");
        assert_eq!(opened.text.as_deref(), Some("Notes"));
    }
    for after in [0, 1] {
        assert_eq!(edits(&f.bob, after).await.status(), StatusCode::CONFLICT);
    }
    // Nor in what's told only now: that waits for its beat.
    let had = c.open(&f.mo.1, f.doc, Some(0)).await;
    assert_eq!((numbers(&had.edits), had.text), (vec![1, 2], None));
    c.types(&f.alice, f.doc, 2, 5, "!").await;
    let told = edited(&mut bobs).await;
    assert_eq!((told.number, numbers(&told.edits)), (3, vec![3]));

    // What came since is for them, also when they're back in a moment.
    let since: DocEditsResponse = edits(&f.bob, 2).await.json().await.unwrap();
    assert_eq!(numbers(&since.edits), [3]);
    let back = c.open(&f.bob, f.doc, Some(2)).await;
    assert_eq!((numbers(&back.edits), back.text), (vec![3], None));
    let anew = c.open(&f.bob, f.doc, Some(1)).await;
    assert_eq!(
        (anew.edits.len(), anew.text.as_deref()),
        (0, Some("Notes!"))
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_may_not_change_a_page_any_more_is_told_what_a_reader_is(pool: PgPool) {
    let f = Fx::new(pool, "Notes").await;
    let c = &f.c;
    let changed_by = async |from: i32, people: &[UserId]| {
        let who = match people.is_empty() {
            true => "managers",
            false => "some",
        };
        let body =
            json!({ "everyone": true, "changers": who, "change_people": people, "from": from });
        let path = format!("/v1/docs/{}/access", f.doc);
        let r = c.put_json(&f.alice, &path, &body).await;
        assert_eq!(r.status(), StatusCode::OK, "{:?}", r.text().await);
    };
    let numbers = |edits: &[DocEditedDto]| edits.iter().map(|e| e.number).collect::<Vec<_>>();
    let first = "SELECT access_version FROM workspace_docs WHERE id = $1";
    let first = sqlx::query_scalar(first).bind(f.doc.as_uuid());
    let first: i32 = first.fetch_one(&c.pool).await.unwrap();
    changed_by(first, &[c.s.bob]).await;
    c.open(&f.alice, f.doc, None).await;
    c.types(&f.alice, f.doc, 0, 0, "secret ").await;
    let had = c.open(&f.bob, f.doc, Some(0)).await;
    assert_eq!(numbers(&had.edits), [1], "Bob may change it");
    c.types(&f.bob, f.doc, 1, 0, "b").await;

    changed_by(first + 1, &[]).await;
    let path = |after: u64| format!("/v1/docs/{}/edits?after={after}", f.doc);
    let before = c.get(&f.bob, &path(0)).await;
    assert_eq!(before.status(), StatusCode::CONFLICT);
    // What was told on this device since they opened it stays theirs to ask for: so they learn
    // which of their own letters were in time.
    let since: DocEditsResponse = c.get(&f.bob, &path(1)).await.json().await.unwrap();
    assert_eq!(numbers(&since.edits), [2]);
    let again = c.open(&f.bob, f.doc, Some(1)).await;
    assert_eq!(again.doc.may_change, Some(false));
    assert_eq!((numbers(&again.edits), again.text), (vec![2], None));
    let anew = c.open(&f.bob, f.doc, Some(0)).await;
    assert_eq!(anew.text.as_deref(), Some("bsecret Notes"));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_time_out_while_a_doc_is_being_opened_holds(pool: PgPool) {
    let f = Fx::new(pool, "Rules").await;
    let c = &f.c;
    let body = json!({ "everyone": true, "changers": "everyone", "from": 1 });
    let path = format!("/v1/docs/{}/access", f.doc);
    let r = c.put_json(&f.alice, &path, &body).await;
    assert_eq!(r.status(), StatusCode::OK, "{:?}", r.text().await);
    // It's known that Bob may write, and the app waits for the text.
    let mut tx = c.pool.begin().await.unwrap();
    let hold = "LOCK TABLE workspace_doc_edits IN ACCESS EXCLUSIVE MODE";
    sqlx::query(hold).execute(&mut *tx).await.unwrap();
    let opened = c.open(&f.bob, f.doc, None);
    let timed_out = async {
        c.someone_waits().await;
        c.time_out(&f.alice, f.ws, c.s.bob, 60).await;
        tx.rollback().await.unwrap();
    };
    let (opened, ()) = tokio::join!(opened, timed_out);
    assert_eq!(opened.doc.may_change, Some(false));
    let edit = DocEdit::replacing(0, 0, "x");
    let body = json!({ "id": DocEditId::new(), "on": 0, "edit": edit });
    let r = c.send(&f.bob, f.doc, body).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_deleted_doc_and_a_signed_out_device_are_over(pool: PgPool) {
    let f = Fx::new(pool, "Notes").await;
    let c = &f.c;
    let (mut alices, _mos) = (c.live(&f.alice).await, c.live(&f.mo.1).await);
    c.open(&f.alice, f.doc, None).await;
    c.open(&f.mo.1, f.doc, None).await;
    people(&mut alices, &[c.s.alice, f.mo.0]).await;
    c.delete(&f.mo.1, "/v1/sessions/current").await;
    people(&mut alices, &[c.s.alice]).await;
    assert_eq!(c.deleted(&f.alice, f.doc, 0).await, StatusCode::NO_CONTENT);
    over(&mut alices, f.doc).await;
    let edit = DocEdit::replacing(0, 0, "x");
    let body = json!({ "id": DocEditId::new(), "on": 0, "edit": edit });
    assert_eq!(
        c.send(&f.alice, f.doc, body).await.status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        c.try_open(&f.alice, f.doc, None).await.status(),
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn who_is_in_a_doc_shows_only_to_those_who_see_it(pool: PgPool) {
    let f = Fx::new(pool, "Secret").await;
    let c = &f.c;
    let open = c.page(&f.alice, f.ws, "Open", None).await;
    f.close_to(&[c.s.alice, f.mo.0]).await;
    let (mut bobs, mut mos) = (c.live(&f.bob).await, c.live(&f.mo.1).await);
    c.watch(&f.bob, f.ws).await;
    c.watch(&f.mo.1, f.ws).await;
    let _alices = c.live(&f.alice).await;
    c.open(&f.alice, f.doc, None).await;
    c.open(&f.alice, open, None).await;
    let of = |doc_id: DocId| DocOpenDto {
        doc_id,
        people: vec![c.s.alice],
        more: 0,
    };
    let mut both = vec![of(f.doc), of(open)];
    both.sort_by_key(|doc| doc.doc_id);
    while open_docs(&mut mos).await != both {}
    assert_eq!(
        open_docs(&mut bobs).await,
        [of(open)],
        "and nothing of the other"
    );
    c.delete(&f.alice, &format!("/v1/docs/{open}/open")).await;
    assert_eq!(open_docs(&mut bobs).await, []);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_list_changes_only_for_those_who_see_what_changed(pool: PgPool) {
    let f = Fx::new(pool, "Secret").await;
    let c = &f.c;
    f.close_to(&[c.s.alice, f.mo.0]).await;
    let folder = c.folder(&f.alice, f.ws, "Folder", None).await;
    let inside = c.page(&f.alice, f.ws, "Inside", Some(f.doc)).await;
    let (mut bobs, mut mos) = (c.live(&f.bob).await, c.live(&f.mo.1).await);
    let changed = |frame| matches!(frame, ServerFrame::DocsChanged { .. }).then_some(());
    c.watch(&f.bob, f.ws).await;
    c.watch(&f.mo.1, f.ws).await;
    let another = c.page(&f.alice, f.ws, "Another", Some(f.doc)).await;
    next_matching(&mut mos, "docs.changed", changed).await;
    c.watch(&f.mo.1, f.ws).await;
    c.moved(&f.alice, another, Some(inside)).await;
    next_matching(&mut mos, "docs.changed", changed).await;
    c.watch(&f.mo.1, f.ws).await;
    c.deleted(&f.alice, another, 0).await;
    next_matching(&mut mos, "docs.changed", changed).await;
    f.close_to(&[c.s.alice]).await;

    // The first that Bob hears is a new name of what Bob sees.
    let name = json!({ "title": "Folders", "text": "", "version": 1 });
    let path = format!("/v1/docs/{folder}");
    let r = c.put_json(&f.alice, &path, &name).await;
    assert_eq!(r.status(), StatusCode::OK);
    let first = |frame| match frame {
        ServerFrame::DocsChanged { .. } => Some("docs.changed"),
        ServerFrame::DocChanged { .. } => Some("doc.changed"),
        _ => None,
    };
    let first = next_matching(&mut bobs, "a change", first).await;
    assert_eq!(first, "doc.changed");
    // Bob is told of what comes out to where Bob sees it, and of what goes from there.
    for to in [None, Some(f.doc)] {
        c.moved(&f.alice, inside, to).await;
        next_matching(&mut bobs, "docs.changed", changed).await;
        c.watch(&f.bob, f.ws).await;
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn cursors_are_told_moved_and_never_stored(pool: PgPool) {
    let f = Fx::new(pool, "abc").await;
    let c = &f.c;
    let (mut bobs, _alices) = (c.live(&f.bob).await, c.live(&f.alice).await);
    let bob = c.open(&f.bob, f.doc, None).await;
    let alice = c.open(&f.alice, f.doc, None).await;
    let mo = c.open(&f.mo.1, f.doc, None).await;
    let devices = [bob.device, alice.device, mo.device];
    assert!(devices[0] != devices[1] && !devices[..2].contains(&devices[2]));
    assert_eq!(c.point(&f.alice, f.doc, 0, 2).await, StatusCode::NO_CONTENT);
    let at = |place: usize| DocSelection {
        from: place,
        to: place,
    };
    let now = cursors(&mut bobs, |now| !now.cursors.is_empty()).await;
    let first = &now.cursors[0];
    assert_eq!((first.device, first.at), (alice.device, at(2)));
    assert_eq!(now.cursors[0].user_id, c.s.alice);
    // Mo types in front of it. Whoever opens the doc now is told where it is by now.
    c.types(&f.mo.1, f.doc, 0, 0, "xy").await;
    let late = c.open(&f.bob, f.doc, None).await;
    let alices = (late.cursors.iter()).find(|cursor| cursor.device == alice.device);
    assert_eq!(alices.unwrap().at, at(4));
    // One from an app that hasn't heard of that yet is moved there too.
    assert_eq!(c.point(&f.alice, f.doc, 0, 3).await, StatusCode::NO_CONTENT);
    cursors(&mut bobs, |now| {
        now.cursors.iter().any(|cursor| cursor.at == at(5))
    })
    .await;
    c.delete(&f.alice, &format!("/v1/docs/{}/open", f.doc))
        .await;
    cursors(&mut bobs, |now| now.gone == [alice.device]).await;
    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns \
         WHERE table_name LIKE 'workspace_doc%' AND column_name LIKE '%cursor%'",
    )
    .fetch_all(&c.pool)
    .await
    .unwrap();
    assert!(columns.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn someone_offline_shows_once_they_write_and_a_block_hides_both(pool: PgPool) {
    let f = Fx::new(pool, "abc").await;
    let c = &f.c;
    let set = json!({ "presence": "invisible" });
    c.put_json(&f.alice, "/v1/account/presence", &set).await;
    let _alices = c.live(&f.alice).await;
    let mut mos = c.live(&f.mo.1).await;
    let alice = c.open(&f.alice, f.doc, None).await;
    let own: Vec<UserId> = alice.people.people.iter().map(|p| p.user_id).collect();
    assert_eq!(own, [c.s.alice], "they see themselves");
    let there = c.open(&f.mo.1, f.doc, None).await.people.people;
    assert_eq!(there.len(), 1, "only Mo: {there:?}");
    c.point(&f.alice, f.doc, 0, 1).await;
    c.types(&f.alice, f.doc, 0, 0, "x").await;
    people(&mut mos, &[c.s.alice, f.mo.0]).await;

    let r = c
        .put_json(
            &f.mo.1,
            &format!("/v1/account/blocks/{}", c.s.alice),
            &json!({}),
        )
        .await;
    assert!(r.status().is_success());
    people(&mut mos, &[f.mo.0]).await;
    c.types(&f.alice, f.doc, 1, 0, "y").await;
    let heard = loop {
        let heard = edited(&mut mos).await;
        if heard.number == 2 {
            break heard;
        }
    };
    assert_eq!(
        heard.edits.last().unwrap().user_id,
        None,
        "the words, and not whose"
    );
    let read = c.open(&f.mo.1, f.doc, Some(0)).await;
    assert!(read.edits.iter().all(|edit| edit.user_id.is_none()));
    assert!(read.cursors.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn nothing_says_that_someone_offline_or_blocked_is_there(pool: PgPool) {
    let f = Fx::new(pool, "abc").await;
    let c = &f.c;
    let set = json!({ "presence": "invisible" });
    c.put_json(&f.mo.1, "/v1/account/presence", &set).await;
    // Not even before their device is connected, when it isn't known how they show.
    c.open(&f.mo.1, f.doc, None).await;
    let mut alices = c.live(&f.alice).await;
    let only_alice = |open: &OpenDocResponse| {
        let there: Vec<UserId> = open.people.people.iter().map(|p| p.user_id).collect();
        assert_eq!(there, [c.s.alice]);
    };
    let alice = c.open(&f.alice, f.doc, None).await;
    only_alice(&alice);
    assert_ne!(alice.device, 2, "it would say that one was there before");
    let mos = c.live(&f.mo.1).await;
    c.open(&f.mo.1, f.doc, None).await;
    only_alice(&c.open(&f.alice, f.doc, None).await);
    c.point(&f.mo.1, f.doc, 0, 1).await;
    let leave = format!("/v1/docs/{}/open", f.doc);
    c.delete(&f.mo.1, &leave).await;
    // The first that's said of cursors is what Alice does herself.
    c.point(&f.alice, f.doc, 0, 1).await;
    let first = cursors(&mut alices, |_| true).await;
    assert_eq!((first.cursors.len(), first.gone.len()), (1, 0));
    drop(mos);

    // The same for somebody blocked, who shows to everyone else.
    let (ann, anns) = c.joined("ann", f.ws, "admin").await;
    let _anns = c.live(&anns).await;
    let path = format!("/v1/account/blocks/{ann}");
    let r = c.put_json(&f.alice, &path, &json!({})).await;
    assert!(r.status().is_success());
    let mut bobs = c.live(&f.bob).await;
    c.open(&f.bob, f.doc, None).await;
    let ann = c.open(&anns, f.doc, None).await.device;
    c.point(&anns, f.doc, 0, 2).await;
    cursors(&mut bobs, |now| now.cursors.iter().any(|c| c.device == ann)).await;
    c.delete(&anns, &leave).await;
    cursors(&mut bobs, |now| now.gone == [ann]).await;
    c.point(&f.alice, f.doc, 0, 3).await;
    loop {
        let now = cursors(&mut alices, |_| true).await;
        assert!(now.gone.is_empty() && now.cursors.len() == 1, "{now:?}");
        if now.cursors[0].at.to == 3 {
            break;
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_frame_too_long_to_send_says_how_far_the_edits_go(pool: PgPool) {
    let f = Fx::new(pool, "").await;
    let c = &f.c;
    let mut bobs = c.live(&f.bob).await;
    c.open(&f.bob, f.doc, None).await;
    c.open(&f.alice, f.doc, None).await;
    let long = "\u{1f600}".repeat(MAX_DOC_CHARS);
    c.types(&f.alice, f.doc, 0, 0, &long).await;
    let heard = edited(&mut bobs).await;
    assert_eq!((heard.number, heard.edits.len()), (1, 0));
    let path = format!("/v1/docs/{}/edits?after=0", f.doc);
    let missed = c.get(&f.bob, &path).await.json::<DocEditsResponse>().await;
    assert_eq!(applied("", &missed.unwrap().edits), long);
}

#[sqlx::test(migrations = "./migrations")]
async fn what_was_written_while_another_typed_for_an_hour_is_joined(pool: PgPool) {
    let f = Fx::new(pool, "hello").await;
    let c = &f.c;
    // A letter each 150 ms.
    let many = 24_000;
    let now = "a".repeat(many) + "hello";
    f.mo_made(many as i64, &json!([{ "at": 0, "text": "a" }]), &now)
        .await;
    let back = c.open(&f.alice, f.doc, Some(0)).await;
    assert_eq!((back.number, back.text), (many as u64, None));
    assert_eq!(back.edits.len(), many);
    assert_eq!(applied("hello", &back.edits), now);
    // What an app does with what it wrote on the old text.
    let own = DocEdit::replacing(5, 0, " world");
    let own = (back.edits.iter()).fold(own, |own, earlier| own.moved_past(&earlier.edit));
    let body = json!({ "id": DocEditId::new(), "on": many, "edit": own });
    let r = c.send(&f.alice, f.doc, body).await;
    assert_eq!(r.status(), StatusCode::OK, "{:?}", r.text().await);

    // One that saves whole pages, on the version from before all that.
    let body = json!({ "title": "Plan", "text": "hello there", "version": 1, "number": 0 });
    let r = c
        .put_json(&f.alice, &format!("/v1/docs/{}", f.doc), &body)
        .await;
    assert_eq!(r.status(), StatusCode::OK, "{:?}", r.text().await);
    let saved: DocDto = r.json().await.unwrap();
    assert_eq!(saved.text, "a".repeat(many) + "hello there world");
}

#[sqlx::test(migrations = "./migrations")]
async fn asking_for_every_edit_there_is_holds_nobody_up(pool: PgPool) {
    let f = Fx::new(pool, "hello").await;
    let c = &f.c;
    let many = 60_000;
    let same = json!([{ "at": 0, "removed": 1, "text": "h" }]);
    f.mo_made(many as i64, &same, "hello").await;
    c.open(&f.mo.1, f.doc, None).await;
    c.open(&f.alice, f.doc, None).await;
    // A device that has the page open is never that far behind.
    let path = |after: u64| format!("/v1/docs/{}/edits?after={after}", f.doc);
    let read = c.get(&f.mo.1, &path(0)).await;
    assert_eq!(read.status(), StatusCode::CONFLICT);
    let edit = json!({ "id": DocEditId::new(), "on": 0, "edit": DocEdit::replacing(0, 0, "x") });
    let wrote = c.send(&f.alice, f.doc, edit).await;
    assert_eq!(wrote.status(), StatusCode::CONFLICT);
    let read = c.get(&f.mo.1, &path(many - 900)).await;
    let read: DocEditsResponse = read.json().await.unwrap();
    assert_eq!(read.edits.len(), 900);
    // Nor is it sent all of them when it opens it.
    let back = c.open(&f.mo.1, f.doc, Some(0)).await;
    assert_eq!((back.edits.len(), back.text.as_deref()), (0, Some("hello")));

    // As many as somebody is sent are read while others go on typing.
    let much = async {
        let back = c.open(&f.mo.1, f.doc, Some(many - 45_000)).await;
        (back.edits.len(), Instant::now())
    };
    let letter = async {
        c.types(&f.alice, f.doc, many, 0, "x").await;
        Instant::now()
    };
    let ((edits, read_at), typed_at) = tokio::join!(much, letter);
    assert!(edits >= 45_000, "{edits}");
    assert!(typed_at < read_at, "the letter waited until all was read");
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_has_much_read_from_the_database_without_end(pool: PgPool) {
    let config = Config {
        doc_catch_ups_per_user: (2, Duration::from_secs(60)),
        ..with_docs()
    };
    let f = Fx::on(Ctx::with_config(pool, config).await, "hello").await;
    let c = &f.c;
    let long = json!([{ "at": 0, "removed": 1, "text": "h".repeat(4_000) }]);
    f.mo_made(1_000, &long, "hello").await;
    c.open(&f.mo.1, f.doc, None).await;
    c.open(&f.alice, f.doc, None).await;
    // Under what counts as far behind, and 3.6 MB each time.
    let path = format!("/v1/docs/{}/edits?after=100", f.doc);
    for _ in 0..2 {
        assert_eq!(c.get(&f.mo.1, &path).await.status(), StatusCode::OK);
    }
    let limited = c.get(&f.mo.1, &path).await;
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(limited.headers().contains_key("retry-after"));
    let edit = json!({ "id": DocEditId::new(), "on": 100, "edit": DocEdit::replacing(0, 0, "x") });
    assert_eq!(
        c.try_open(&f.mo.1, f.doc, Some(100)).await.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "it's the same read"
    );
    // What's in memory isn't read, and nobody else waits.
    c.types(&f.alice, f.doc, 1_000, 0, "x").await;
    let near = format!("/v1/docs/{}/edits?after=1000", f.doc);
    assert_eq!(c.get(&f.mo.1, &near).await.status(), StatusCode::OK);
    assert_eq!(c.send(&f.alice, f.doc, edit).await.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn two_devices_with_many_docs_open_catch_up_after_an_hour(pool: PgPool) {
    let f = Fx::new(pool, "hello").await;
    let c = &f.c;
    let many = 24_000;
    let now = "a".repeat(many) + "hello";
    f.mo_made(many as i64, &json!([{ "at": 0, "text": "a" }]), &now)
        .await;
    // As many as two devices may have open. Opens of one page wait for each other, and all that
    // wait share the ten seconds of a request: eight at once ran out of them on a slow machine.
    for _ in 0..20 {
        let opens = (0..2).map(|_| c.open(&f.alice, f.doc, Some(0)));
        for back in join_all(opens).await {
            assert_eq!((back.edits.len(), back.text), (many, None));
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_sends_whole_pages_without_end(pool: PgPool) {
    let f = Fx::new(pool, "").await;
    let c = &f.c;
    c.open(&f.alice, f.doc, None).await;
    c.open(&f.mo.1, f.doc, None).await;
    let whole = "漢".repeat(MAX_DOC_CHARS);
    let (mut on, mut len) = (0, 0);
    let limited = loop {
        let edit = DocEdit::replacing(0, len, whole.as_str());
        let body = json!({ "id": DocEditId::new(), "on": on, "edit": edit });
        let r = c.send(&f.alice, f.doc, body).await;
        if r.status() != StatusCode::OK {
            break r;
        }
        (on, len) = (on + 1, MAX_DOC_CHARS);
        assert!(on < 30, "more than any person would");
    };
    assert!(on >= 5, "a few big pastes are fine: {on}");
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(limited.headers().contains_key("retry-after"));
    // It's the same as a whole page or as a new one, and nobody else waits for that.
    let body = json!({ "title": "Plan", "text": whole, "version": 1 });
    let save = c
        .put_json(&f.alice, &format!("/v1/docs/{}", f.doc), &body)
        .await;
    assert_eq!(save.status(), StatusCode::TOO_MANY_REQUESTS);
    let body = json!({ "title": "Another", "text": whole });
    let make = c
        .post_json(&f.alice, &format!("/v1/workspaces/{}/docs", f.ws), &body)
        .await;
    assert_eq!(make.status(), StatusCode::TOO_MANY_REQUESTS);
    let body = json!({ "id": DocEditId::new(), "on": on, "edit": DocEdit::replacing(0, 1, "x") });
    assert_eq!(c.send(&f.mo.1, f.doc, body).await.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn two_who_paste_much_and_type_fast_are_never_held_up(pool: PgPool) {
    let f = Fx::new(pool, "").await;
    let c = &f.c;
    let much = "word ".repeat(4_000);
    let write = async |token: &str| {
        let mut on = c.open(token, f.doc, None).await.number;
        for n in 0..150 {
            // `types` says that each was taken.
            let edits = match n % 50 {
                0 => {
                    let edits = c.types(token, f.doc, on, 0, &much).await;
                    on = edits.last().unwrap().number;
                    let undo = DocEdit::replacing(0, much.len(), "");
                    let body = json!({ "id": DocEditId::new(), "on": on, "edit": undo });
                    let r = c.send(token, f.doc, body).await;
                    assert_eq!(r.status(), StatusCode::OK, "{:?}", r.text().await);
                    r.json::<DocEditsResponse>().await.unwrap().edits
                }
                _ => c.types(token, f.doc, on, 0, "a").await,
            };
            on = edits.last().unwrap().number;
        }
    };
    tokio::join!(write(&f.alice), write(&f.mo.1));
}

#[sqlx::test(migrations = "./migrations")]
async fn edits_are_kept_up_to_a_size_and_whoever_needs_older_ones_starts_anew(pool: PgPool) {
    let config = Config {
        doc_upkeep_every: Duration::from_millis(50),
        ..with_docs()
    };
    let f = Fx::on(Ctx::with_config(pool, config).await, "hello").await;
    let c = &f.c;
    let many: u64 = 300;
    let page = json!([{ "at": 0, "removed": 1, "text": "h".repeat(MAX_DOC_CHARS) }]);
    f.mo_made(many as i64, &page, "hello").await;
    let kept = async || -> (i64, i64, i64) {
        let sql = "SELECT sum(octet_length(edit::text)), min(number), max(number) \
                   FROM workspace_doc_edits";
        sqlx::query_as(sql).fetch_one(&c.pool).await.unwrap()
    };
    assert!(comes_true(async || kept().await.0 <= 4 * 1024 * 1024).await);
    let (_, first, last) = kept().await;
    assert!(first > 1 && last == many as i64, "the newest are there");

    // As when they're too old: the whole text, and what they wrote isn't put in by guessing.
    let back = c.open(&f.alice, f.doc, Some(5)).await;
    assert_eq!((back.edits.len(), back.text.as_deref()), (0, Some("hello")));
    let edit = json!({ "id": DocEditId::new(), "on": 5, "edit": DocEdit::replacing(5, 0, "!") });
    let r = c.send(&f.alice, f.doc, edit).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    let body = json!({ "title": "Plan", "text": "hello!", "version": 1 });
    let r = c
        .put_json(&f.alice, &format!("/v1/docs/{}", f.doc), &body)
        .await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    let near = c.open(&f.alice, f.doc, Some(many - 3)).await;
    assert_eq!((near.edits.len(), near.text), (3, None));
    c.types(&f.alice, f.doc, many, 5, "!").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn letting_go_of_many_small_edits_looks_at_each_once(pool: PgPool) {
    let config = Config {
        doc_upkeep_every: Duration::from_millis(50),
        ..with_docs()
    };
    let f = Fx::on(Ctx::with_config(pool, config).await, "hello").await;
    // Looked at anew for each edit, these take minutes.
    let edit = json!([{ "at": 0, "removed": 1, "text": "h".repeat(500) }]);
    f.mo_made(10_000, &edit, "hello").await;
    let first = async || -> i64 {
        let sql = "SELECT min(number) FROM workspace_doc_edits";
        sqlx::query_scalar(sql).fetch_one(&f.c.pool).await.unwrap()
    };
    assert!(comes_true(async || first().await > 1).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn many_who_type_at_once_all_end_with_the_same_text(pool: PgPool) {
    let f = Fx::new(pool, "start").await;
    let c = &f.c;
    let mut writers = vec![f.alice.clone(), f.mo.1.clone()];
    for n in 0..4 {
        writers.push(c.joined(&format!("w{n}"), f.ws, "admin").await.1);
    }
    let typing = writers.iter().enumerate().map(|(n, token)| async move {
        let open = c.open(token, f.doc, None).await;
        let (mut number, mut text) = (open.number, open.text.unwrap());
        for turn in 0..15 {
            let len = text.chars().count();
            let at = (n * 7 + turn * 3) % (len + 1);
            let removed = (turn % 4 == 3) as usize * (len - at).min(2);
            let edit = DocEdit::replacing(at, removed, format!("{n}"));
            let body = json!({ "id": DocEditId::new(), "on": number, "edit": edit });
            let r = c.send(token, f.doc, body).await;
            assert_eq!(r.status(), StatusCode::OK, "{:?}", r.text().await);
            let edits = r.json::<DocEditsResponse>().await.unwrap().edits;
            text = applied(&text, &edits);
            number = edits.last().unwrap().number;
        }
        let path = format!("/v1/docs/{}/edits?after={number}", f.doc);
        (token, number, text, path)
    });
    let ended = join_all(typing).await;
    let end = c.open(&f.alice, f.doc, None).await;
    assert_eq!(end.number, 90);
    for (token, number, text, path) in ended {
        let rest = c.get(token, &path).await.json::<DocEditsResponse>().await;
        let rest = rest.unwrap().edits;
        assert_eq!(number + rest.len() as u64, 90);
        assert_eq!(applied(&text, &rest), end.text.clone().unwrap());
    }
}

/// What `writers` who type without a pause and `readers` cost for `during`: frames and bytes a
/// second in all, and how long a letter takes to those who read, each from being sent.
async fn load(f: &Fx, writers: usize, readers: usize, during: Duration) {
    let c = &f.c;
    let doc = c
        .page(&f.alice, f.ws, &format!("{writers} and {readers}"), None)
        .await;
    let mut people = Vec::new();
    for n in 0..writers + readers {
        let role = if n < writers { "admin" } else { "member" };
        let name = format!("p{writers}x{readers}n{n}");
        let token = c.joined(&name, f.ws, role).await.1;
        let ws = c.live(&token).await;
        c.open(&token, doc, None).await;
        people.push((token, ws));
    }
    let sent = std::sync::Mutex::new(std::collections::HashMap::new());
    let began = Instant::now();
    let mut writing = Vec::new();
    let mut hearing = Vec::new();
    for (n, (token, mut ws)) in people.into_iter().enumerate() {
        if n < writers {
            let sent = &sent;
            writing.push(async move {
                let (mut on, mut answers) = (0, Vec::new());
                let mut beat = tokio::time::interval(Duration::from_millis(150));
                while began.elapsed() < during {
                    beat.tick().await;
                    let id = DocEditId::new();
                    let at = json!({ "from": 1, "to": 1 });
                    let edit = DocEdit::replacing(0, 0, "a");
                    let body = json!({ "id": id, "on": on, "edit": edit, "cursor": at });
                    let asked = Instant::now();
                    sent.lock().unwrap().insert(id, asked);
                    let r = c.send(&token, doc, body).await;
                    assert_eq!(r.status(), StatusCode::OK);
                    let edits = r.json::<DocEditsResponse>().await.unwrap().edits;
                    answers.push(asked.elapsed());
                    on = edits.last().unwrap().number;
                }
                answers
            });
        }
        hearing.push(async move {
            let (mut frames, mut bytes, mut heard) = (0_u64, 0_u64, Vec::new());
            let end = tokio::time::Instant::from_std(began + during);
            while let Ok(Some(Ok(frame))) = tokio::time::timeout_at(end, ws.next()).await {
                let text = frame.into_text().unwrap_or_default();
                frames += 1;
                bytes += text.len() as u64;
                if let Ok(Some(ServerFrame::DocEdited(edited))) = ServerFrame::decode(&text) {
                    let now = Instant::now();
                    heard.extend(edited.edits.into_iter().map(|edit| (edit.id, now)));
                }
            }
            (frames, bytes, heard)
        });
    }
    let (answers, heard) = tokio::join!(join_all(writing), join_all(hearing));
    let sent = sent.into_inner().unwrap();
    let mut answers: Vec<Duration> = answers.into_iter().flatten().collect();
    let frames: u64 = heard.iter().map(|h| h.0).sum();
    let bytes: u64 = heard.iter().map(|h| h.1).sum();
    let heard = heard.into_iter().flat_map(|h| h.2);
    let mut late: Vec<Duration> = heard.map(|(id, at)| at - sent[&id]).collect();
    answers.sort();
    late.sort();
    let part = |of: &[Duration], hundredths: usize| of[(of.len() - 1) * hundredths / 100];
    let seconds = during.as_secs();
    println!(
        "{writers} writing, {readers} reading: {} edits, {} frames/s, {} kB/s; answered in \
         {:?} (middle), {:?} (95 of 100); heard after {:?}, {:?}, at most {:?}",
        answers.len(),
        frames / seconds,
        bytes / 1000 / seconds,
        part(&answers, 50),
        part(&answers, 95),
        part(&late, 50),
        part(&late, 95),
        part(&late, 100),
    );
    assert!(part(&answers, 95) < Duration::from_secs(1));
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "a measurement of about a minute: run it by name, with --nocapture"]
async fn how_much_typing_together_costs(pool: PgPool) {
    let config = Config {
        // Everyone signs in from here.
        login_attempts_per_ip: (1_000, Duration::from_secs(60)),
        ..with_docs()
    };
    let f = Fx::on(Ctx::with_config(pool, config).await, "").await;
    for (writers, readers) in [(2, 3), (5, 50), (20, 80)] {
        load(&f, writers, readers, Duration::from_secs(15)).await;
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn who_opens_a_doc_while_others_are_looked_at_again_stays_in_it(pool: PgPool) {
    let config = Config {
        doc_upkeep_every: Duration::from_millis(1),
        ..with_docs()
    };
    let f = Fx::on(Ctx::with_config(pool, config).await, "").await;
    let c = &f.c;
    let other = c.page(&f.alice, f.ws, "Other", None).await;
    // Somebody has to have one open, to be looked at.
    let _alices = c.live(&f.alice).await;
    c.open(&f.alice, other, None).await;
    for on in 0..60 {
        c.open(&f.alice, f.doc, None).await;
        c.types(&f.alice, f.doc, on, 0, "x").await;
        let open = format!("/v1/docs/{}/open", f.doc);
        let r = c.delete(&f.alice, &open).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }
}
