//! A workspace's docs (docs/plans/2026-12-27-docs.md): every member reads them, only those
//! who may change its settings write them, nobody outside learns that one exists, and
//! nobody saves over what they haven't seen.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;
#[path = "support/tree.rs"]
mod tree;

use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, comes_true, error_code};
use yapp_domain::{DocId, MAX_DOC_CHARS, MAX_DOCS, UserId, WorkspaceId};
use yapp_protocol::docs::{DocDto, DocVersionsResponse, DocsResponse};
use yapp_protocol::http::{AuditAction, AuditLogResponse};
use yapp_protocol::version::FEATURES;
use yapp_server::app::Config;

impl Ctx {
    async fn docs(&self, token: &str, ws: WorkspaceId) -> DocsResponse {
        let r = self.get(token, &format!("/v1/workspaces/{ws}/docs")).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn new_doc(&self, token: &str, ws: WorkspaceId, body: Value) -> reqwest::Response {
        self.post_json(token, &format!("/v1/workspaces/{ws}/docs"), &body)
            .await
    }

    /// A doc in `ws` called `title`, made by `token`.
    async fn made(&self, token: &str, ws: WorkspaceId, title: &str, text: &str) -> DocDto {
        let body = json!({ "title": title, "text": text });
        let r = self.new_doc(token, ws, body).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn save(&self, token: &str, doc: DocId, body: Value) -> reqwest::Response {
        self.put_json(token, &format!("/v1/docs/{doc}"), &body)
            .await
    }

    async fn doc_versions(&self, token: &str, doc: DocId) -> Vec<u32> {
        let r = self.get(token, &format!("/v1/docs/{doc}/versions")).await;
        assert_eq!(r.status(), StatusCode::OK);
        let kept: DocVersionsResponse = r.json().await.unwrap();
        kept.versions.iter().map(|v| v.version).collect()
    }

    /// What the audit log says of docs, oldest first.
    async fn doc_log(&self, token: &str, ws: WorkspaceId) -> Vec<(AuditAction, String)> {
        let r = self.get(token, &format!("/v1/workspaces/{ws}/audit")).await;
        let log: AuditLogResponse = r.json().await.unwrap();
        let entries = log.entries.into_iter().rev();
        entries.map(|e| (e.action, e.detail)).collect()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_doc_is_made_changed_read_and_deleted(pool: PgPool) {
    let c = Ctx::with_docs(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ws = c.s.ws_a;
    assert_eq!(
        c.docs(&alice, ws).await,
        DocsResponse {
            docs: vec![],
            may_write: true,
            may_set_access: Some(true),
        }
    );

    let rules = c
        .made(&alice, ws, " Rules ", "# Rules\r\n\r\n- Be kind")
        .await;
    assert_eq!(rules.summary.title, "Rules");
    assert_eq!(rules.text, "# Rules\n\n- Be kind", "Markdown, as written");
    assert_eq!(rules.summary.version, 1);
    assert_eq!(rules.summary.workspace_id, ws);
    assert_eq!(rules.summary.changed_by.as_ref().unwrap().id, c.s.alice);
    let bring = c.made(&alice, ws, "bring", "").await;

    let listed = c.docs(&bob, ws).await;
    assert_eq!(
        (listed.may_write, listed.may_set_access),
        (true, Some(false))
    );
    let titles: Vec<_> = listed.docs.iter().map(|d| d.title.as_str()).collect();
    assert_eq!(titles, ["bring", "Rules"], "by title, whatever its case");

    let id = rules.summary.id;
    let body = json!({ "title": "House rules", "text": "- Be kind", "version": 1 });
    let r = c.save(&alice, id, body).await;
    assert_eq!(r.status(), StatusCode::OK);
    let saved: DocDto = r.json().await.unwrap();
    assert_eq!(
        (saved.summary.version, saved.text.as_str()),
        (2, "- Be kind")
    );
    // Bob gets what Alice does, but that he may delete it.
    let as_bob = |mut doc: DocDto| {
        assert_eq!(doc.summary.may_delete.replace(false), Some(true));
        doc
    };
    let read = c.get(&bob, &format!("/v1/docs/{id}")).await;
    assert_eq!(read.json::<DocDto>().await.unwrap(), as_bob(saved));

    // What it was is still there, for those who may change it.
    assert_eq!(c.doc_versions(&alice, id).await, [2, 1]);
    let was = c.get(&alice, &format!("/v1/docs/{id}/versions/1")).await;
    let was: DocDto = was.json().await.unwrap();
    assert_eq!((rules.number, was.number), (Some(0), None));
    assert_eq!((was.summary, was.text), (rules.summary, rules.text));
    for none in ["0", "3", "-1", "4294967295", "x"] {
        let r = c
            .get(&alice, &format!("/v1/docs/{id}/versions/{none}"))
            .await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{none}");
    }

    let gone = c.delete(&alice, &format!("/v1/docs/{id}")).await;
    assert_eq!(gone.status(), StatusCode::NO_CONTENT);
    let left = c.docs(&alice, ws).await.docs;
    assert_eq!(left, [bring.summary]);
    for path in ["", "/versions", "/versions/1"] {
        let r = c.get(&alice, &format!("/v1/docs/{id}{path}")).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{path}");
    }
    let said = |action, title: &str| (action, title.to_owned());
    assert_eq!(
        c.doc_log(&alice, ws).await,
        [
            said(AuditAction::DocAdded, "Rules"),
            said(AuditAction::DocAdded, "bring"),
            said(AuditAction::DocChanged, "Rules to House rules"),
            said(AuditAction::DocDeleted, "House rules"),
        ]
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_member_reads_what_managers_write_and_a_stranger_learns_nothing(pool: PgPool) {
    let c = Ctx::with_docs(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let ws = c.s.ws_a;
    let id = c.made(&alice, ws, "Rules", "Be kind").await.summary.id;
    c.for_managers(id).await;
    let new = json!({ "title": "Mine", "text": "", "parent": id });
    let change = json!({ "title": "Mine", "text": "", "version": 1 });
    let one = format!("/v1/docs/{id}");

    // Bob is a member, Carol is in another workspace.
    for (token, refused) in [
        (&bob, StatusCode::FORBIDDEN),
        (&carol, StatusCode::NOT_FOUND),
    ] {
        assert_eq!(c.new_doc(token, ws, new.clone()).await.status(), refused);
        assert_eq!(c.save(token, id, change.clone()).await.status(), refused);
        assert_eq!(c.delete(token, &one).await.status(), refused);
    }
    let list = format!("/v1/workspaces/{ws}/docs");
    let (versions, first) = (format!("{one}/versions"), format!("{one}/versions/1"));
    for (path, reads) in [
        (&list, StatusCode::OK),
        (&one, StatusCode::OK),
        // What was taken out of a page isn't there any more for those who read it.
        (&versions, StatusCode::FORBIDDEN),
        (&first, StatusCode::FORBIDDEN),
        (&format!("{one}/versions/9"), StatusCode::FORBIDDEN),
    ] {
        assert_eq!(c.get(&bob, path).await.status(), reads, "{path}");
        let r = c.get(&carol, path).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{path}");
        let r = c.get("yapp_s_nobody", path).await;
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "{path}");
    }
    // To Carol it's as one that was never made.
    let never = c.get(&carol, &format!("/v1/docs/{}", DocId::new())).await;
    let there = c.get(&carol, &one).await;
    assert_eq!(never.text().await.unwrap(), there.text().await.unwrap());

    // Whoever leaves can't read them any more.
    sqlx::query("DELETE FROM memberships WHERE user_id = $1")
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    assert_eq!(c.get(&bob, &one).await.status(), StatusCode::NOT_FOUND);
    let untouched = c.get(&alice, &one).await.json::<DocDto>().await.unwrap();
    assert_eq!(untouched.text, "Be kind");
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_saves_over_what_they_havent_seen(pool: PgPool) {
    let c = Ctx::with_docs(pool).await;
    let alice = c.login("alice").await;
    let id = c.made(&alice, c.s.ws_a, "Rules", "one").await.summary.id;
    let saying = |text: &str| json!({ "title": "Rules", "text": text, "version": 1 });
    // Two at the same moment, both written on the first version: one of them is told.
    let (a, b) = (saying("two"), saying("three"));
    let (a, b) = tokio::join!(c.save(&alice, id, a), c.save(&alice, id, b));
    let mut answers = [a.status(), b.status()];
    answers.sort();
    assert_eq!(answers, [StatusCode::OK, StatusCode::CONFLICT]);
    let late = c.save(&alice, id, saying("four")).await;
    assert_eq!(error_code(late).await, "conflict");
    assert_eq!(c.doc_versions(&alice, id).await, [2, 1]);

    // The same again isn't a new version.
    let now = c.get(&alice, &format!("/v1/docs/{id}")).await;
    let now: DocDto = now.json().await.unwrap();
    let same = json!({ "title": "Rules", "text": now.text, "version": 2 });
    assert_eq!(c.save(&alice, id, same).await.status(), StatusCode::OK);
    assert_eq!(c.doc_versions(&alice, id).await, [2, 1]);
}

#[sqlx::test(migrations = "./migrations")]
async fn docs_have_limits(pool: PgPool) {
    let c = Ctx::with_docs(pool).await;
    let alice = c.login("alice").await;
    let ws = c.s.ws_a;
    // The longest there may be, in the largest letters: more than other requests may carry.
    let longest = "🦀".repeat(MAX_DOC_CHARS);
    let doc = c.made(&alice, ws, "Long", &longest).await;
    assert_eq!(doc.text, longest);
    let id = doc.summary.id;
    for (title, text) in [
        ("", "fine".to_owned()),
        ("fine", format!("{longest}x")),
        ("fine", "a\u{202e}b".to_owned()),
    ] {
        let body = json!({ "title": title, "text": text });
        let r = c.new_doc(&alice, ws, body).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{title:?}");
        let body = json!({ "title": title, "text": text, "version": 1 });
        let r = c.save(&alice, id, body).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{title:?}");
    }

    // What one person saves in a moment is one version, and the one before it.
    for version in 1..=10 {
        let body = json!({ "title": "Long", "text": version.to_string(), "version": version });
        assert_eq!(c.save(&alice, id, body).await.status(), StatusCode::OK);
    }
    let kept = c.doc_versions(&alice, id).await;
    assert_eq!(kept[..2], [11, 10]);
    // One more if it began just before the clock's next five minutes.
    assert!(kept.len() <= 3, "{kept:?}");

    // Two at once, with room for one: by somebody who doesn't manage the workspace.
    let bob = c.login("bob").await;
    fill(&c.pool, ws, c.s.alice, MAX_DOCS - 2).await;
    let new = json!({ "title": "One more" });
    let (a, b) = tokio::join!(c.new_doc(&bob, ws, new.clone()), c.new_doc(&bob, ws, new));
    let mut answers = [a.status(), b.status()];
    answers.sort();
    assert_eq!(answers, [StatusCode::CREATED, StatusCode::BAD_REQUEST]);
    assert_eq!(c.docs(&alice, ws).await.docs.len(), MAX_DOCS);
}

/// Put `many` empty docs in `ws`.
async fn fill(pool: &PgPool, ws: WorkspaceId, by: UserId, many: usize) {
    for _ in 0..many {
        let doc = DocId::new();
        sqlx::query("INSERT INTO workspace_docs (id, workspace_id) VALUES ($1, $2)")
            .bind(doc.as_uuid())
            .bind(ws.as_uuid())
            .execute(pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO workspace_doc_versions (doc_id, version, title, body, changed_by) \
             VALUES ($1, 1, 'x', '', $2)",
        )
        .bind(doc.as_uuid())
        .bind(by.as_uuid())
        .execute(pool)
        .await
        .unwrap();
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_server_has_docs_only_if_its_operator_says_so(pool: PgPool) {
    let on = Ctx::with_docs(pool).await;
    let alice = on.login("alice").await;
    let id = (on.made(&alice, on.s.ws_a, "Rules", "Be kind").await)
        .summary
        .id;
    let every = |feature: &&&str| feature.starts_with("docs.");
    let every: Vec<&str> = FEATURES.iter().filter(every).copied().collect();
    let listed = async |c: &Ctx| -> Vec<String> {
        let mut features = c.server_lists(&alice, &every).await;
        features.retain(|feature| feature.starts_with("docs."));
        features
    };
    assert_eq!(listed(&on).await, every);

    // A letter that's in no version yet, from long ago, and a picture nothing names.
    for sql in [
        "INSERT INTO workspace_doc_edits (doc_id, number, edit_id, edit, at) \
         SELECT id, n, gen_random_uuid(), '[]', now() - interval '9 days' \
         FROM workspace_docs, generate_series(1, 2) n",
        "INSERT INTO workspace_doc_texts (doc_id, number, body, in_version, since, changed_at) \
         SELECT id, 2, 'Be kinder', 1, now() - interval '1 day', now() - interval '1 day' \
         FROM workspace_docs",
        "INSERT INTO workspace_doc_pictures \
         (id, doc_id, size, content_type, width, height, created_at) \
         SELECT gen_random_uuid(), id, 1, 'image/png', 1, 1, now() - interval '9 days' \
         FROM workspace_docs",
        "INSERT INTO workspace_docs (id, workspace_id, deleted_at, deleted_with) \
         SELECT n.id, d.workspace_id, now() - interval '31 days', n.id \
         FROM workspace_docs d, (SELECT gen_random_uuid() AS id) n",
    ] {
        sqlx::query(sql).execute(&on.pool).await.unwrap();
    }
    let kept = async |c: &Ctx| -> (i64, i64, i64) {
        let sql = "SELECT (SELECT count(*) FROM workspace_doc_versions), \
                   (SELECT count(*) FROM workspace_doc_edits), \
                   (SELECT count(*) FROM workspace_doc_pictures)";
        sqlx::query_as(sql).fetch_one(&c.pool).await.unwrap()
    };

    // Off unless it's said.
    let config = |docs| Config {
        doc_upkeep_every: Duration::from_millis(20),
        docs,
        ..Config::default()
    };
    assert!(!Config::default().docs);
    let off = on.restarted_as(config(false)).await;
    assert_eq!(listed(&off).await, Vec::<String>::new());
    let ask = async |method: &str, path: &str| {
        let asked = off.http.request(method.parse().unwrap(), off.url(path));
        let r = asked.bearer_auth(&alice).json(&json!({})).send();
        let r = r.await.unwrap();
        (r.status(), r.text().await.unwrap())
    };
    let ws = off.s.ws_a;
    let (list, one) = (
        format!("/v1/workspaces/{ws}/docs"),
        format!("/v1/docs/{id}"),
    );
    let picture = DocId::new();
    for (method, path) in [
        ("GET", list.clone()),
        ("POST", list.clone()),
        ("PUT", format!("{list}/watching")),
        ("DELETE", format!("{list}/watching")),
        ("GET", format!("{list}/bin")),
        ("POST", format!("{one}/restore")),
        ("GET", one.clone()),
        ("PUT", one.clone()),
        ("DELETE", one.clone()),
        ("PUT", format!("{one}/place")),
        ("GET", format!("{one}/access")),
        ("PUT", format!("{one}/access")),
        ("GET", format!("{one}/versions")),
        ("GET", format!("{one}/versions/1")),
        ("POST", format!("{one}/pictures")),
        ("GET", format!("{one}/pictures/{picture}")),
        ("PUT", format!("{one}/open")),
        ("DELETE", format!("{one}/open")),
        ("GET", format!("{one}/edits?after=0")),
        ("POST", format!("{one}/edits")),
        ("PUT", format!("{one}/cursor")),
        ("GET", format!("{one}/comments")),
        ("POST", format!("{one}/comments")),
        ("DELETE", format!("{one}/comments/{picture}")),
        ("PUT", format!("{one}/comments/{picture}/done")),
        ("GET", format!("{one}/cant-see?names=bob")),
        ("GET", "/v1/account/doc-mentions".into()),
        ("PUT", format!("/v1/account/doc-mentions/{picture}")),
    ] {
        let answer = ask(method, &path).await;
        let never = ask(method, "/v1/never/was").await;
        assert_eq!(answer, never, "{method} {path}: as an older server");
        assert_eq!(answer.0, StatusCode::NOT_FOUND);
        assert!(answer.1.contains("unknown_endpoint"), "{}", answer.1);
    }
    // What's due to go goes all the same: old edits once they're in a version, pictures nobody
    // saved, and what was in the bin for long enough.
    let swept = yapp_server::attachments::sweep_unsent(off.srv.state()).await;
    assert_eq!(swept.unwrap(), 1);
    let bin = "SELECT count(*) FROM workspace_docs WHERE deleted_at IS NOT NULL";
    let bin: i64 = sqlx::query_scalar(bin).fetch_one(&off.pool).await.unwrap();
    assert_eq!(bin, 0);
    assert!(comes_true(async || kept(&off).await == (2, 0, 0)).await);

    // On again, everything else is there.
    let on = off.restarted_as(config(true)).await;
    assert_eq!(listed(&on).await, every);
    let read = on.get(&alice, &one).await.json::<DocDto>().await.unwrap();
    assert_eq!(read.text, "Be kinder");
}
