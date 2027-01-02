//! Pictures in docs (`docs.pictures.v1`, docs/plans/2026-12-27-docs.md, slice 8): seen by
//! whoever sees the doc and by nobody else, kept while a version names them, and clean.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;
#[path = "support/tree.rs"]
mod tree;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use yapp_domain::{DocEdit, DocEditId, DocId, DocPictureId};
use yapp_picture_notes::samples::{KINDS, PLACE, plain, with_notes};
use yapp_picture_notes::{Kind, without_notes};
use yapp_protocol::docs::{DocPictureDto, picture_address};

type Uncommitted = sqlx::Transaction<'static, sqlx::Postgres>;

/// Each place that can name a picture, as the server writes it there.
const PLACES: [(&str, &str); 5] = [
    (
        "what the page says",
        "INSERT INTO workspace_doc_texts (doc_id, number, body, in_version) SELECT doc, 0, text, 0 FROM it",
    ),
    (
        "a version for History",
        "INSERT INTO workspace_doc_versions (doc_id, version, title, body) SELECT doc, 2, 'Map', text FROM it",
    ),
    (
        "an edit that isn't in the stored text yet, as when the server stopped right after it",
        "INSERT INTO workspace_doc_edits (doc_id, number, edit_id, edit) SELECT doc, 1, doc, edit FROM it",
    ),
    (
        "a comment",
        "INSERT INTO doc_comments (id, doc_id, text) SELECT doc, doc, text FROM it",
    ),
    (
        "the words a comment is about",
        "INSERT INTO doc_comments (id, doc_id, text, words) SELECT doc, doc, 'Nice', text FROM it",
    ),
];

impl Ctx {
    async fn send_picture(&self, token: &str, doc: DocId, bytes: &[u8]) -> reqwest::Response {
        let url = self.url(&format!("/v1/docs/{doc}/pictures"));
        let request = self.http.post(url).bearer_auth(token);
        request.body(bytes.to_vec()).send().await.unwrap()
    }

    async fn picture_in(&self, token: &str, doc: DocId) -> DocPictureId {
        let r = self.send_picture(token, doc, plain(Kind::Png)).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json::<DocPictureDto>().await.unwrap().id
    }

    async fn doc_picture(&self, token: &str, doc: DocId, id: DocPictureId) -> reqwest::Response {
        self.get(token, &format!("/v1/docs/{doc}/pictures/{id}"))
            .await
    }

    async fn sees_picture(&self, token: &str, doc: DocId, id: DocPictureId) -> bool {
        match self.doc_picture(token, doc, id).await.status() {
            StatusCode::OK => true,
            StatusCode::NOT_FOUND => false,
            other => panic!("{other}"),
        }
    }

    /// Save `text` as `doc`'s next version.
    async fn write(&self, token: &str, doc: DocId, version: u32, text: &str) {
        let body = json!({ "title": "Map", "text": text, "version": version });
        let r = self
            .put_json(token, &format!("/v1/docs/{doc}"), &body)
            .await;
        assert_eq!(r.status(), StatusCode::OK);
    }

    /// A day goes by, and what's no longer needed is deleted.
    async fn a_day_later(&self) -> u64 {
        sqlx::query(
            "UPDATE workspace_doc_pictures SET created_at = created_at - interval '25 hours'",
        )
        .execute(&self.pool)
        .await
        .unwrap();
        yapp_server::attachments::sweep_unsent(self.srv.state())
            .await
            .unwrap()
    }

    /// The page `doc` is changed by `statement`, where `$1` is the page, `$2` what names a
    /// picture and `$3` an edit that puts that in. Not committed yet.
    async fn uses(
        &self,
        doc: DocId,
        picture: DocPictureId,
        statement: &'static str,
    ) -> Uncommitted {
        let text = format!("![x]({})", picture_address(picture));
        let edit = serde_json::to_value(DocEdit::replacing(0, 0, text.as_str())).unwrap();
        let mut tx = self.pool.begin().await.unwrap();
        // What a statement has no use for has to be there all the same.
        let all = "SELECT $1::uuid, $2::text, $3::jsonb";
        let asked = sqlx::query(sqlx::AssertSqlSafe(format!(
            "WITH it (doc, text, edit) AS ({all}) {statement}"
        )));
        let asked = asked.bind(doc.as_uuid()).bind(text).bind(edit);
        assert_eq!(asked.execute(&mut *tx).await.unwrap().rows_affected(), 1);
        tx
    }

    async fn file_is_there(&self, id: DocPictureId) -> bool {
        let objects = &self.srv.state().objects;
        objects.open(&id.to_string()).await.unwrap().is_some()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_picture_is_seen_by_whoever_sees_its_doc_and_by_nobody_else(pool: PgPool) {
    let c = Ctx::with_docs(pool).await;
    let ws = c.s.ws_a;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let raids = c.folder(&alice, ws, "Raids", None).await;
    let map = c.page(&alice, ws, "Map", Some(raids)).await;
    let other = c.page(&alice, ws, "Other", None).await;
    let id = c.picture_in(&alice, map).await;
    let text = format!("![The way in]({})", picture_address(id));
    c.write(&alice, map, 1, &text).await;
    assert!(c.sees_picture(&bob, map, id).await);
    // Naming it elsewhere, or asking for it there, shows nothing.
    c.write(&alice, other, 1, &text).await;
    assert!(!c.sees_picture(&bob, other, id).await);

    // Closing what the doc is in counts at once, by the picture's own address too.
    let close = json!({ "from": 1, "everyone": false });
    let path = format!("/v1/docs/{raids}/access");
    let r = c.put_json(&alice, &path, &close).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(!c.sees_picture(&bob, map, id).await);
    assert!(!c.sees_picture(&bob, other, id).await);
    assert!(c.sees_picture(&alice, map, id).await);
    let hidden = c.doc_picture(&bob, map, id).await.text().await.unwrap();
    let never = c.doc_picture(&bob, map, DocPictureId::new()).await;
    assert_eq!(hidden, never.text().await.unwrap());
    let nobody = c
        .http
        .get(c.url(&format!("/v1/docs/{map}/pictures/{id}")))
        .send();
    assert_eq!(nobody.await.unwrap().status(), StatusCode::UNAUTHORIZED);

    // And moving it out of there opens it again.
    assert_eq!(c.moved(&alice, map, None).await, StatusCode::NO_CONTENT);
    assert!(c.sees_picture(&bob, map, id).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn only_those_who_may_change_a_page_add_pictures(pool: PgPool) {
    let c = Ctx::with_docs(pool).await;
    let ws = c.s.ws_a;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let folder = c.folder(&alice, ws, "Raids", None).await;
    let map = c.page(&alice, ws, "Map", None).await;
    c.for_managers(map).await;
    let png = plain(Kind::Png);
    let answered = async |token: &str, doc, bytes: &[u8]| {
        let r = c.send_picture(token, doc, bytes).await;
        r.status()
    };
    assert_eq!(answered(&bob, map, png).await, StatusCode::FORBIDDEN);
    let nowhere = DocId::new();
    assert_eq!(answered(&bob, nowhere, png).await, StatusCode::NOT_FOUND);
    assert_eq!(answered(&alice, folder, png).await, StatusCode::BAD_REQUEST);
    let script = b"<svg onload=alert(1)>";
    let r = c.send_picture(&alice, map, script).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let says = r.text().await.unwrap();
    let words = "a picture in a doc must be a PNG, JPEG, GIF or WebP image";
    assert!(says.contains(&format!("\"{words}\"")), "{says}");
    assert_eq!(answered(&alice, map, png).await, StatusCode::CREATED);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_picture_is_kept_without_its_hidden_notes(pool: PgPool) {
    let c = Ctx::with_docs(pool).await;
    let alice = c.login("alice").await;
    let map = c.page(&alice, c.s.ws_a, "Map", None).await;
    for kind in KINDS {
        let photo = with_notes(kind);
        let r = c.send_picture(&alice, map, &photo).await;
        assert_eq!(r.status(), StatusCode::CREATED, "{kind:?}");
        let id = r.json::<DocPictureDto>().await.unwrap().id;
        let r = c.doc_picture(&alice, map, id).await;
        assert_eq!(r.headers()["x-content-type-options"], "nosniff");
        let kept = r.bytes().await.unwrap().to_vec();
        let place = PLACE.as_bytes();
        assert!(!kept.windows(place.len()).any(|w| w == place), "{kind:?}");
        assert_eq!(Some(kept), without_notes(&photo).unwrap(), "{kind:?}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_picture_goes_with_the_last_version_that_names_it(pool: PgPool) {
    let c = Ctx::with_docs(pool).await;
    let ws = c.s.ws_a;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let map = c.page(&alice, ws, "Map", None).await;
    c.for_managers(map).await;
    let (named, unsaved) = (
        c.picture_in(&alice, map).await,
        c.picture_in(&alice, map).await,
    );
    let swept = yapp_server::attachments::sweep_unsent(c.srv.state()).await;
    assert_eq!(
        swept.unwrap(),
        0,
        "both are new: someone may still be writing"
    );
    let text = format!("![x]({})", picture_address(named));
    c.write(&alice, map, 1, &text).await;
    assert!(c.sees_picture(&bob, map, named).await);
    assert!(!c.sees_picture(&bob, map, unsaved).await, "it's in no text");
    assert!(c.sees_picture(&alice, map, unsaved).await);
    c.write(&alice, map, 2, "Taken out").await;
    assert_eq!(c.a_day_later().await, 1, "the one that was never saved");
    assert!(!c.sees_picture(&alice, map, unsaved).await);
    assert!(!c.file_is_there(unsaved).await);
    assert!(
        c.sees_picture(&alice, map, named).await,
        "version 2 still shows it"
    );
    assert!(
        !c.sees_picture(&bob, map, named).await,
        "which isn't for those who only read"
    );

    let forget = "DELETE FROM workspace_doc_versions WHERE doc_id = $1 AND version = 2";
    let forget = sqlx::query(forget).bind(map.as_uuid());
    forget.execute(&c.pool).await.unwrap();
    assert_eq!(c.a_day_later().await, 1);
    assert!(!c.file_is_there(named).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_doc_takes_its_pictures_along(pool: PgPool) {
    let c = Ctx::with_docs(pool).await;
    let alice = c.login("alice").await;
    let raids = c.folder(&alice, c.s.ws_a, "Raids", None).await;
    let map = c.page(&alice, c.s.ws_a, "Map", Some(raids)).await;
    let id = c.picture_in(&alice, map).await;
    let text = format!("![x]({})", picture_address(id));
    c.write(&alice, map, 1, &text).await;
    assert!(c.file_is_there(id).await);
    assert_eq!(c.deleted(&alice, raids, 1).await, StatusCode::NO_CONTENT);
    assert!(!c.sees_picture(&alice, map, id).await);
    c.a_day_later().await;
    assert!(c.file_is_there(id).await, "the doc can be restored");
    assert_eq!(c.restored(&alice, raids).await, StatusCode::NO_CONTENT);
    assert!(c.sees_picture(&alice, map, id).await);
    assert_eq!(c.deleted(&alice, raids, 1).await, StatusCode::NO_CONTENT);
    c.in_the_bin_for(30).await;
    assert!(!c.file_is_there(id).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_picture_shows_as_soon_as_its_typed_in(pool: PgPool) {
    let c = Ctx::with_docs(pool).await;
    let ws = c.s.ws_a;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let map = c.page(&alice, ws, "Map", None).await;
    c.for_managers(map).await;
    let id = c.picture_in(&alice, map).await;
    let _here = c.gateway_with(&alice, &["docs.v1", "docs.live.v1"]).await;
    let open = format!("/v1/docs/{map}/open");
    let r = c.put_json(&alice, &open, &json!({})).await;
    assert_eq!(r.status(), StatusCode::OK);
    let send = async |on: u64, edit: DocEdit| {
        let body = json!({ "id": DocEditId::new(), "on": on, "edit": edit });
        let path = format!("/v1/docs/{map}/edits");
        let r = c.post_json(&alice, &path, &body).await;
        assert_eq!(r.status(), StatusCode::OK);
    };
    // In no version yet.
    let text = format!("![x]({})", picture_address(id));
    send(0, DocEdit::replacing(0, 0, text.as_str())).await;
    assert!(c.sees_picture(&bob, map, id).await);
    send(1, DocEdit::replacing(0, text.len(), "")).await;
    assert!(!c.sees_picture(&bob, map, id).await);
    assert!(c.sees_picture(&alice, map, id).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_picture_stays_while_anything_on_its_page_names_it(pool: PgPool) {
    let c = Ctx::with_docs(pool).await;
    let alice = c.login("alice").await;
    for binned in [false, true] {
        let mut stay = Vec::new();
        for (place, statement) in PLACES {
            let map = c.page(&alice, c.s.ws_a, "Map", None).await;
            let (used, unused) = (
                c.picture_in(&alice, map).await,
                c.picture_in(&alice, map).await,
            );
            if binned {
                let status = c.deleted(&alice, map, 0).await;
                assert_eq!(status, StatusCode::NO_CONTENT);
            }
            c.uses(map, used, statement).await.commit().await.unwrap();
            stay.push((place, used, unused));
        }
        c.a_day_later().await;
        for (place, used, unused) in stay {
            assert!(c.file_is_there(used).await, "{place}, in the bin: {binned}");
            // Somebody may still be writing where an edit isn't in the text: not before it is.
            let waits = place.starts_with("an edit");
            assert_eq!(c.file_is_there(unused).await, waits, "beside {place}");
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_picture_thats_used_while_the_others_are_deleted_stays(pool: PgPool) {
    let c = Ctx::with_docs(pool).await;
    let alice = c.login("alice").await;
    for (place, statement) in PLACES {
        let map = c.page(&alice, c.s.ws_a, "Map", None).await;
        let id = c.picture_in(&alice, map).await;
        let using = c.uses(map, id, statement).await;
        let sweeps = async { c.a_day_later().await };
        let commits = async {
            // Until the one waits for the other. One that doesn't wait is over long before this is.
            for _ in 0..200 {
                let waits: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM pg_stat_activity \
                     WHERE datname = current_database() AND wait_event_type = 'Lock')",
                )
                .fetch_one(&c.pool)
                .await
                .unwrap();
                if waits {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            using.commit().await.unwrap();
        };
        tokio::join!(sweeps, commits);
        assert!(c.file_is_there(id).await, "{place}");
    }
}
