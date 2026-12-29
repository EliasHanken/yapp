//! Every member may write in a workspace's docs (docs/plans/2026-12-27-docs.md): make a page at
//! the top, and change those there. What was there before that stays with those who changed it, and
//! nobody deletes what somebody else made but those who manage the workspace.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;
#[path = "support/tree.rs"]
mod tree;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, error_code};
use yapp_domain::{DocId, UserId, WorkspaceId};

/// How many docs a member has made who can't make another.
const EACH: usize = 50;

/// Alice owns the workspace; Bob and Cy are members.
struct Fx {
    c: Ctx,
    ws: WorkspaceId,
    alice: String,
    bob: String,
    cy: (UserId, String),
}

impl Fx {
    async fn new(pool: PgPool) -> Fx {
        let c = Ctx::with_docs(pool).await;
        let ws = c.s.ws_a;
        let (alice, bob) = (c.login("alice").await, c.login("bob").await);
        let cy = c.joined("cy", ws, "member").await;
        Fx {
            c,
            ws,
            alice,
            bob,
            cy,
        }
    }

    async fn new_doc(&self, token: &str, parent: Option<DocId>) -> reqwest::Response {
        let path = format!("/v1/workspaces/{}/docs", self.ws);
        let body = json!({ "title": "New", "parent": parent });
        self.c.post_json(token, &path, &body).await
    }

    async fn saved(&self, token: &str, doc: DocId, version: u32) -> StatusCode {
        let body = json!({ "title": "Changed", "text": token, "version": version });
        let path = format!("/v1/docs/{doc}");
        self.c.put_json(token, &path, &body).await.status()
    }

    /// Let `who` change `doc`.
    async fn changed_by(&self, doc: DocId, who: Value) {
        let path = format!("/v1/docs/{doc}/access");
        let now: Value = self.c.get(&self.alice, &path).await.json().await.unwrap();
        let mut body = json!({ "from": now["version"], "everyone": true });
        body.as_object_mut()
            .unwrap()
            .extend(who.as_object().unwrap().clone());
        let r = self.c.put_json(&self.alice, &path, &body).await;
        assert_eq!(r.status(), StatusCode::OK, "{:?}", r.text().await);
    }

    /// `docs` of the workspace's, by title, with what `token` is told of each.
    async fn told(&self, token: &str, what: &str) -> Vec<(String, Option<bool>)> {
        let path = self.c.url(&format!("/v1/workspaces/{}/docs", self.ws));
        let r = self.c.http.get(path).bearer_auth(token);
        let r = r.header("yapp-features", "docs.v1, docs.tree.v1").send();
        let all: Value = r.await.unwrap().json().await.unwrap();
        let docs = all["docs"].as_array().unwrap().iter();
        docs.map(|d| (d["title"].as_str().unwrap().to_owned(), d[what].as_bool()))
            .collect()
    }

    /// `many` pages at the top, as if `user` had made them.
    async fn has_made(&self, user: UserId, many: usize) {
        let made = "WITH new AS (INSERT INTO workspace_docs (id, workspace_id, made_by) \
                    SELECT gen_random_uuid(), $1, $2 FROM generate_series(1, $3) RETURNING id) \
                    INSERT INTO workspace_doc_versions (doc_id, version, title, body) \
                    SELECT id, 1, 'One of many', '' FROM new";
        let made = sqlx::query(made)
            .bind(self.ws.as_uuid())
            .bind(user.as_uuid());
        let made = made.bind(i32::try_from(many).unwrap());
        made.execute(&self.c.pool).await.unwrap();
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_member_makes_a_page_at_the_top_and_everyone_writes_in_it(pool: PgPool) {
    let f = Fx::new(pool).await;
    let told = f.c.docs_in_a_tree(&f.bob, f.ws).await;
    assert!(told.may_write, "from the start");
    let notes = f.c.page(&f.bob, f.ws, "Notes", None).await;
    assert_eq!(f.saved(&f.cy.1, notes, 1).await, StatusCode::OK);
    let raids = f.c.folder(&f.cy.1, f.ws, "Raids", None).await;
    f.c.page(&f.bob, f.ws, "Bosses", Some(raids)).await;
    assert_eq!(
        f.c.moved(&f.bob, notes, Some(raids)).await,
        StatusCode::NO_CONTENT
    );
    // Who sees and changes it is still said by those who manage the workspace.
    let path = format!("/v1/docs/{notes}/access");
    let body = json!({ "from": 1, "everyone": false, "changers": "managers" });
    let r = f.c.put_json(&f.bob, &path, &body).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    // And what they say holds.
    f.changed_by(raids, json!({ "changers": "managers" })).await;
    assert_eq!(f.saved(&f.bob, notes, 2).await, StatusCode::FORBIDDEN);
    let r = f.new_doc(&f.bob, Some(raids)).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    // Someone from another workspace is told nothing.
    let carol = f.c.login("carol").await;
    assert_eq!(
        f.new_doc(&carol, None).await.status(),
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn who_is_timed_out_or_came_just_before_a_lockdown_makes_none(pool: PgPool) {
    let f = Fx::new(pool).await;
    let notes = f.c.page(&f.bob, f.ws, "Notes", None).await;
    f.c.time_out(&f.alice, f.ws, f.c.s.bob, 60).await;
    assert_eq!(error_code(f.new_doc(&f.bob, None).await).await, "timed_out");
    assert_eq!(f.c.deleted(&f.bob, notes, 0).await, StatusCode::FORBIDDEN);
    assert!(!f.c.docs_in_a_tree(&f.bob, f.ws).await.may_write);
    let r = f.c.lock_down(&f.alice, f.ws).await;
    assert!(r.status().is_success());
    let r = f.new_doc(&f.cy.1, None).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(f.saved(&f.cy.1, notes, 1).await, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "./migrations")]
async fn only_who_made_a_page_or_manages_the_workspace_deletes_it(pool: PgPool) {
    let f = Fx::new(pool).await;
    let notes = f.c.page(&f.bob, f.ws, "Notes", None).await;
    assert_eq!(f.c.deleted(&f.cy.1, notes, 0).await, StatusCode::FORBIDDEN);
    // Not by way of a place that's theirs, either.
    let mine = f.c.folder(&f.cy.1, f.ws, "Mine", None).await;
    let only_cy = json!({ "changers": "some", "change_people": [f.cy.0] });
    f.changed_by(mine, only_cy).await;
    assert_eq!(
        f.c.moved(&f.cy.1, notes, Some(mine)).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(f.c.deleted(&f.cy.1, notes, 0).await, StatusCode::FORBIDDEN);
    assert_eq!(f.c.deleted(&f.cy.1, mine, 1).await, StatusCode::FORBIDDEN);
    let mut told = f.told(&f.cy.1, "may_delete").await;
    told.sort();
    assert_eq!(
        told,
        [
            ("Mine".to_owned(), Some(true)),
            ("Notes".to_owned(), Some(false))
        ]
    );
    // It's changed as before, and its versions keep what it was.
    assert_eq!(f.saved(&f.cy.1, notes, 1).await, StatusCode::OK);
    assert_eq!(
        f.c.moved(&f.alice, notes, None).await,
        StatusCode::NO_CONTENT
    );
    // Changing it doesn't make it theirs.
    assert_eq!(f.c.deleted(&f.cy.1, notes, 0).await, StatusCode::FORBIDDEN);
    assert_eq!(f.c.deleted(&f.bob, notes, 0).await, StatusCode::NO_CONTENT);
    assert_eq!(f.c.deleted(&f.cy.1, mine, 0).await, StatusCode::NO_CONTENT);
    let left = f.c.page(&f.bob, f.ws, "Left lying about", None).await;
    assert_eq!(f.c.deleted(&f.alice, left, 0).await, StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "./migrations")]
async fn what_someone_else_deleted_is_restored_by_those_who_manage(pool: PgPool) {
    let f = Fx::new(pool).await;
    let one = f.c.page(&f.bob, f.ws, "One", None).await;
    let two = f.c.page(&f.bob, f.ws, "Two", None).await;
    assert_eq!(f.c.deleted(&f.bob, one, 0).await, StatusCode::NO_CONTENT);
    // Alice took this one down: Bob, who made it, doesn't bring it back.
    assert_eq!(f.c.deleted(&f.alice, two, 0).await, StatusCode::NO_CONTENT);
    let titles = async |token: &str| {
        let bin = f.c.bin(token, f.ws).await;
        bin.into_iter().map(|d| d.doc.title).collect::<Vec<_>>()
    };
    assert_eq!(titles(&f.bob).await, ["One"]);
    assert!(titles(&f.cy.1).await.is_empty());
    assert_eq!(titles(&f.alice).await, ["Two", "One"]);
    assert_eq!(f.c.restored(&f.bob, two).await, StatusCode::FORBIDDEN);
    assert_eq!(f.c.restored(&f.cy.1, one).await, StatusCode::FORBIDDEN);
    assert_eq!(f.c.restored(&f.bob, one).await, StatusCode::NO_CONTENT);
    assert_eq!(f.c.restored(&f.alice, two).await, StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "./migrations")]
async fn one_member_doesnt_fill_a_workspaces_docs(pool: PgPool) {
    let f = Fx::new(pool).await;
    let kept = f.c.page(&f.bob, f.ws, "Kept", None).await;
    f.has_made(f.c.s.bob, EACH - 1).await;
    let full = f.new_doc(&f.bob, None).await;
    assert_eq!(full.status(), StatusCode::BAD_REQUEST);
    let said = full.text().await.unwrap();
    assert!(said.contains("you've made a lot of docs here"), "{said}");
    // The others go on, and so do those who manage the workspace.
    assert_eq!(f.new_doc(&f.cy.1, None).await.status(), StatusCode::CREATED);
    f.has_made(f.c.s.alice, EACH).await;
    assert_eq!(
        f.new_doc(&f.alice, None).await.status(),
        StatusCode::CREATED
    );
    // Deleting makes room, and what's restored takes it again.
    assert_eq!(f.c.deleted(&f.bob, kept, 0).await, StatusCode::NO_CONTENT);
    let other = f.c.page(&f.bob, f.ws, "Other", None).await;
    assert_eq!(f.c.restored(&f.bob, kept).await, StatusCode::BAD_REQUEST);
    assert_eq!(f.c.deleted(&f.bob, other, 0).await, StatusCode::NO_CONTENT);
    assert_eq!(f.c.restored(&f.bob, kept).await, StatusCode::NO_CONTENT);
    // Where someone who manages the workspace named them, they're trusted with more.
    let wiki = f.c.folder(&f.alice, f.ws, "Wiki", None).await;
    let only_bob = json!({ "changers": "some", "change_people": [f.c.s.bob] });
    f.changed_by(wiki, only_bob).await;
    let r = f.new_doc(&f.bob, Some(wiki)).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    // That takes no room from what they make elsewhere.
    assert_eq!(f.c.deleted(&f.bob, kept, 0).await, StatusCode::NO_CONTENT);
    let r = f.new_doc(&f.bob, None).await;
    assert_eq!(r.status(), StatusCode::CREATED);
}

#[sqlx::test(migrations = "./migrations")]
async fn pages_from_before_stay_with_those_who_changed_them(pool: PgPool) {
    let f = Fx::new(pool).await;
    let rules = f.c.folder(&f.alice, f.ws, "Rules", None).await;
    let inside = f.c.page(&f.alice, f.ws, "Inside", Some(rules)).await;
    let open = f.c.page(&f.alice, f.ws, "Open", None).await;
    f.changed_by(open, json!({ "changers": "everyone" })).await;
    let gone = f.c.page(&f.alice, f.ws, "Gone", None).await;
    let bobs = f.c.page(&f.bob, f.ws, "Bobs", None).await;
    assert_eq!(f.c.deleted(&f.alice, gone, 0).await, StatusCode::NO_CONTENT);
    // As they were before: who made them wasn't known, and the top said nothing.
    let before = "UPDATE workspace_docs SET made_by = NULL";
    sqlx::query(before).execute(&f.c.pool).await.unwrap();
    // One whose first version is gone, as old ones go: the log still knows.
    let thinned = "UPDATE workspace_doc_versions SET version = 2 WHERE doc_id = $1";
    let thinned = sqlx::query(thinned).bind(bobs.as_uuid());
    thinned.execute(&f.c.pool).await.unwrap();
    let thinned = "UPDATE workspace_docs SET version = 2 WHERE id = $1";
    let thinned = sqlx::query(thinned).bind(bobs.as_uuid());
    thinned.execute(&f.c.pool).await.unwrap();

    let migration = include_str!("../migrations/0105_docs_for_everyone.sql");
    let fill_in = &migration[migration.find("UPDATE").unwrap()..];
    sqlx::raw_sql(fill_in).execute(&f.c.pool).await.unwrap();

    assert_eq!(f.c.restored(&f.alice, gone).await, StatusCode::NO_CONTENT);
    let mut told = f.told(&f.cy.1, "may_change").await;
    told.sort();
    let may: Vec<(&str, bool)> = told.iter().map(|(t, may)| (&t[..], may.unwrap())).collect();
    assert_eq!(
        may,
        [
            ("Bobs", false),
            ("Gone", false),
            ("Inside", false),
            ("Open", true),
            ("Rules", false)
        ]
    );
    assert_eq!(f.saved(&f.bob, inside, 1).await, StatusCode::FORBIDDEN);
    let made: Vec<Option<sqlx::types::Uuid>> = sqlx::query_scalar(
        "SELECT made_by FROM workspace_docs WHERE id = ANY($1) ORDER BY made_by = $2",
    )
    .bind([rules.as_uuid(), bobs.as_uuid()])
    .bind(f.c.s.bob.as_uuid())
    .fetch_all(&f.c.pool)
    .await
    .unwrap();
    assert_eq!(
        made,
        [Some(f.c.s.alice.as_uuid()), Some(f.c.s.bob.as_uuid())]
    );
    // What's new is everyone's.
    let new = f.c.page(&f.bob, f.ws, "New", None).await;
    assert_eq!(f.saved(&f.cy.1, new, 1).await, StatusCode::OK);
}
