//! Who sees and who changes a doc (`docs.access.v1`, docs/plans/2026-12-27-docs.md, slice 3):
//! whoever doesn't see one is told nothing of it, by any route, and nobody locks themselves out.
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
use sqlx::types::Uuid;
use support::{Ctx, error_code};
use yapp_domain::{DocChangers, DocId, RoleId, UserId, WorkspaceId};
use yapp_protocol::docs::{DocAccessResponse, DocDto};
use yapp_protocol::http::{AuditAction, AuditLogResponse};

/// Alice owns the workspace. Bob, Cy and Eve are members; Mo has a role that may change the
/// workspace's settings and read its log, and Raiders is a role that does nothing.
struct Fx {
    c: Ctx,
    ws: WorkspaceId,
    alice: String,
    bob: String,
    cy: (UserId, String),
    mo: (UserId, String),
    raiders: RoleId,
}

impl Fx {
    async fn new(pool: PgPool) -> Fx {
        let c = Ctx::new(pool).await;
        let ws = c.s.ws_a;
        let (alice, bob) = (c.login("alice").await, c.login("bob").await);
        let (cy, mo) = (
            c.joined("cy", ws, "member").await,
            c.joined("mo", ws, "member").await,
        );
        let staff = c
            .role(
                ws,
                "Staff",
                &["manage_workspace", "read_audit_log", "manage_roles"],
            )
            .await;
        c.give(ws, staff, mo.0).await;
        let raiders = c.role(ws, "Raiders", &[]).await;
        Fx {
            c,
            ws,
            alice,
            bob,
            cy,
            mo,
            raiders,
        }
    }

    /// Let only `roles` and `people` see `doc`, as `token`.
    async fn close(&self, token: &str, doc: DocId, roles: &[RoleId], people: &[UserId]) {
        let body = json!({ "everyone": false, "roles": roles, "people": people });
        let r = self.set(token, doc, body).await;
        assert_eq!(r.status(), StatusCode::OK, "{:?}", r.text().await);
    }

    /// `body`, on the version there is.
    async fn set(&self, token: &str, doc: DocId, mut body: Value) -> reqwest::Response {
        let now = sqlx::query_scalar("SELECT access_version FROM workspace_docs WHERE id = $1");
        let now: i32 = now
            .bind(doc.as_uuid())
            .fetch_one(&self.c.pool)
            .await
            .unwrap();
        body["from"] = json!(now);
        if body.get("everyone").is_none() {
            body["everyone"] = json!(true);
        }
        let path = format!("/v1/docs/{doc}/access");
        self.c.put_json(token, &path, &body).await
    }

    async fn tree(&self, token: &str) -> Vec<String> {
        self.c.tree(token, self.ws).await
    }

    /// What the log says of docs to `token`, sorted.
    async fn log(&self, token: &str) -> Vec<String> {
        let r = self
            .c
            .get(token, &format!("/v1/workspaces/{}/audit", self.ws))
            .await;
        let log: AuditLogResponse = r.json().await.unwrap();
        let of_docs = |a: AuditAction| serde_json::to_string(&a).unwrap().contains("doc_");
        let entries = log.entries.into_iter().filter(|e| of_docs(e.action));
        let mut said: Vec<String> = entries.map(|e| e.detail).collect();
        said.sort();
        said
    }
}

impl Ctx {
    async fn role(&self, ws: WorkspaceId, name: &str, on: &[&str]) -> RoleId {
        let role = RoleId::new();
        sqlx::query(
            "INSERT INTO workspace_roles (id, workspace_id, name, switches, staff) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(role.as_uuid())
        .bind(ws.as_uuid())
        .bind(name)
        .bind(on)
        .bind(!on.is_empty())
        .execute(&self.pool)
        .await
        .unwrap();
        role
    }

    async fn give(&self, ws: WorkspaceId, role: RoleId, to: UserId) {
        let give = "INSERT INTO member_roles (workspace_id, user_id, role_id) VALUES ($1, $2, $3)";
        let give = sqlx::query(give).bind(ws.as_uuid()).bind(to.as_uuid());
        give.bind(role.as_uuid()).execute(&self.pool).await.unwrap();
    }
}

/// Every route about one doc, asked by `token`: how each is answered.
async fn every_door(c: &Ctx, token: &str, doc: DocId, other: DocId) -> Vec<(String, String)> {
    let one = format!("/v1/docs/{doc}");
    let save = json!({ "title": "x", "text": "", "version": 1 });
    let access = json!({ "from": 1, "everyone": true });
    let mut said = Vec::new();
    let picture = "/pictures/01900000-0000-7000-8000-00000000000a";
    for path in ["", "/versions", "/versions/1", "/access", picture] {
        let r = c.get(token, &format!("{one}{path}")).await;
        said.push((format!("GET {path}"), r));
    }
    let pictures = format!("{one}/pictures");
    said.push((
        "POST /pictures".into(),
        c.post_json(token, &pictures, &json!({})).await,
    ));
    said.push(("PUT".into(), c.put_json(token, &one, &save).await));
    let r = c.put_json(token, &format!("{one}/access"), &access).await;
    said.push(("PUT /access".into(), r));
    for (what, moved, to) in [("out", doc, None), ("into", other, Some(doc))] {
        let path = format!("/v1/docs/{moved}/place");
        let r = c.put_json(token, &path, &json!({ "parent": to })).await;
        said.push((format!("PUT /place {what}"), r));
    }
    let new = json!({ "title": "New", "parent": doc });
    let path = format!("/v1/workspaces/{}/docs", c.s.ws_a);
    said.push(("POST".into(), c.post_json(token, &path, &new).await));
    for inside in [0, 1] {
        let r = c.delete(token, &format!("{one}?inside={inside}")).await;
        said.push((format!("DELETE {inside}"), r));
    }
    let mut answers = Vec::new();
    for (what, r) in said {
        let status = r.status();
        answers.push((what, format!("{status} {}", r.text().await.unwrap())));
    }
    answers
}

#[sqlx::test(migrations = "./migrations")]
async fn every_door_answers_as_if_a_closed_doc_werent_there(pool: PgPool) {
    let f = Fx::new(pool).await;
    let secret = f.c.page(&f.alice, f.ws, "Secret", None).await;
    let inside = f.c.page(&f.alice, f.ws, "In secret", Some(secret)).await;
    f.close(&f.alice, secret, &[], &[f.cy.0]).await;
    // Mo manages the workspace, and is asked first: what they may do elsewhere is no way in.
    for token in [&f.mo.1, &f.bob] {
        let mine = f.c.page(&f.alice, f.ws, "Other", None).await;
        let never = every_door(&f.c, token, DocId::new(), mine).await;
        for doc in [secret, inside] {
            assert_eq!(every_door(&f.c, token, doc, mine).await, never);
        }
        // Bob may not take the other page anywhere, whatever is asked for.
        let told = |(what, said): &&(String, String)| {
            !said.starts_with("404") && what != "PUT /place into"
        };
        assert_eq!(never.iter().find(told), None);
        assert!(f.tree(token).await.iter().all(|path| path == "Other"));
    }
    assert_eq!(
        f.tree(&f.cy.1).await.len(),
        4,
        "those let in see what's in it too"
    );
    let read = f.c.get(&f.cy.1, &format!("/v1/docs/{inside}")).await;
    assert_eq!(read.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn nothing_counts_or_names_whats_hidden_in_a_page(pool: PgPool) {
    let f = Fx::new(pool).await;
    let raids = f.c.folder(&f.alice, f.ws, "Raids", None).await;
    let plans = f.c.page(&f.alice, f.ws, "Plans", Some(raids)).await;
    let secret = f.c.page(&f.alice, f.ws, "Secret", Some(plans)).await;
    let deeper = f.c.page(&f.alice, f.ws, "Deeper", Some(secret)).await;
    f.close(&f.alice, secret, &[f.raiders], &[]).await;
    assert_eq!(f.tree(&f.mo.1).await, ["Raids/", "Raids/Plans"]);

    // Too deep only for what they don't see: it isn't said, and goes.
    let mut at = f.c.page(&f.alice, f.ws, "1", None).await;
    for n in 2..=5 {
        at = f.c.page(&f.alice, f.ws, &n.to_string(), Some(at)).await;
    }
    let to_there = f.c.moved(&f.mo.1, plans, Some(at)).await;
    assert_eq!(to_there, StatusCode::NO_CONTENT);
    let back = f.c.moved(&f.mo.1, plans, Some(raids)).await;
    assert_eq!(back, StatusCode::NO_CONTENT);

    // One page is inside, as far as Mo is told. The other isn't deleted.
    assert_eq!(f.c.deleted(&f.mo.1, raids, 3).await, StatusCode::CONFLICT);
    assert_eq!(f.c.deleted(&f.mo.1, raids, 1).await, StatusCode::NO_CONTENT);
    let left = |paths: Vec<String>| -> Vec<String> {
        paths.into_iter().filter(|p| !p.starts_with('1')).collect()
    };
    assert_eq!(left(f.tree(&f.mo.1).await), [""; 0]);
    assert_eq!(left(f.tree(&f.alice).await), ["Secret", "Secret/Deeper"]);
    f.c.give(f.ws, f.raiders, f.cy.0).await;
    assert_eq!(left(f.tree(&f.cy.1).await), ["Secret", "Secret/Deeper"]);
    assert_eq!(
        f.c.get(&f.bob, &format!("/v1/docs/{deeper}"))
            .await
            .status(),
        404
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn whats_in_a_closed_doc_is_closed_whatever_it_says_itself(pool: PgPool) {
    let f = Fx::new(pool).await;
    let raids = f.c.folder(&f.alice, f.ws, "Raids", None).await;
    let plans = f.c.page(&f.alice, f.ws, "Plans", Some(raids)).await;
    f.close(&f.alice, raids, &[f.raiders], &[]).await;
    f.close(&f.alice, plans, &[], &[f.cy.0]).await;
    assert_eq!(
        f.tree(&f.cy.1).await,
        [""; 0],
        "let into one, and not the other"
    );
    f.c.give(f.ws, f.raiders, f.cy.0).await;
    assert_eq!(f.tree(&f.cy.1).await, ["Raids/", "Raids/Plans"]);
    f.c.give(f.ws, f.raiders, f.c.s.bob).await;
    assert_eq!(f.tree(&f.bob).await, ["Raids/"]);

    // Moved out of it, its own setting goes on holding.
    assert_eq!(
        f.c.moved(&f.alice, plans, None).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(f.tree(&f.bob).await, ["Raids/"]);
    let taken = sqlx::query("DELETE FROM member_roles WHERE user_id = $1");
    taken
        .bind(f.cy.0.as_uuid())
        .execute(&f.c.pool)
        .await
        .unwrap();
    assert_eq!(f.tree(&f.cy.1).await, ["Plans"]);

    // A role that is deleted leaves the doc closed, and so does leaving.
    let gone = sqlx::query("DELETE FROM workspace_roles WHERE id = $1");
    gone.bind(f.raiders.as_uuid())
        .execute(&f.c.pool)
        .await
        .unwrap();
    assert_eq!(f.tree(&f.bob).await, [""; 0]);
    let left = "DELETE FROM memberships WHERE user_id = $1";
    sqlx::query(left)
        .bind(f.cy.0.as_uuid())
        .execute(&f.c.pool)
        .await
        .unwrap();
    yapp_server::testing::add_member(&f.c.pool, f.ws, f.cy.0, "member").await;
    assert_eq!(f.tree(&f.cy.1).await, [""; 0], "back, and named nowhere");
    assert_eq!(f.tree(&f.alice).await, ["Plans", "Raids/"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn who_changes_a_doc_goes_by_the_nearest_setting(pool: PgPool) {
    let f = Fx::new(pool).await;
    let raids = f.c.folder(&f.alice, f.ws, "Raids", None).await;
    let plans = f.c.page(&f.alice, f.ws, "Plans", Some(raids)).await;
    let open = f.c.page(&f.alice, f.ws, "Open", None).await;
    f.c.give(f.ws, f.raiders, f.cy.0).await;
    let by_raiders = json!({ "changers": "some", "change_roles": [f.raiders] });
    let r = f.set(&f.alice, raids, by_raiders).await;
    assert_eq!(r.status(), StatusCode::OK);
    let everyone = json!({ "changers": "everyone" });
    assert_eq!(
        f.set(&f.alice, open, everyone).await.status(),
        StatusCode::OK
    );

    let save = |v: u32| json!({ "title": "Plans", "text": format!("{v}"), "version": v });
    let saved = async |token: &str, doc: DocId, v| {
        let r =
            f.c.put_json(token, &format!("/v1/docs/{doc}"), &save(v))
                .await;
        r.status()
    };
    assert_eq!(saved(&f.cy.1, plans, 1).await, StatusCode::OK);
    assert_eq!(saved(&f.bob, plans, 2).await, StatusCode::FORBIDDEN);
    assert_eq!(
        saved(&f.mo.1, plans, 2).await,
        StatusCode::FORBIDDEN,
        "not named there"
    );
    assert_eq!(saved(&f.bob, open, 1).await, StatusCode::OK);
    let told = f.c.docs_in_a_tree(&f.cy.1, f.ws).await;
    assert!(!told.may_write);
    let mut may: Vec<_> = told
        .docs
        .iter()
        .map(|d| (&d.title[..], d.may_change))
        .collect();
    may.sort();
    assert_eq!(
        may,
        [
            ("Plans", Some(true)),
            ("Plans", Some(true)),
            ("Raids", Some(true))
        ]
    );

    // Making, moving and deleting change the place, too: the top isn't theirs.
    let new = f.c.page(&f.cy.1, f.ws, "Mine", Some(raids)).await;
    assert_eq!(
        f.c.moved(&f.cy.1, new, Some(plans)).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(f.c.moved(&f.cy.1, new, None).await, StatusCode::FORBIDDEN);
    assert_eq!(
        f.c.moved(&f.cy.1, raids, Some(open)).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(f.c.deleted(&f.cy.1, raids, 2).await, StatusCode::FORBIDDEN);
    assert_eq!(f.c.deleted(&f.cy.1, new, 0).await, StatusCode::NO_CONTENT);
    // Who sees it is for those who manage the workspace, and can change it.
    for token in [&f.cy.1, &f.mo.1] {
        let r = f.set(token, plans, json!({})).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
    }
    // Something in it that they can't change stays, and so does what it's in.
    let managers = json!({ "changers": "managers" });
    assert_eq!(
        f.set(&f.alice, plans, managers).await.status(),
        StatusCode::OK
    );
    let over = f.c.folder(&f.cy.1, f.ws, "Over", Some(raids)).await;
    assert_eq!(
        f.c.moved(&f.alice, plans, Some(over)).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(f.c.deleted(&f.cy.1, over, 1).await, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "./migrations")]
async fn someone_timed_out_changes_nothing(pool: PgPool) {
    let f = Fx::new(pool).await;
    let open = f.c.page(&f.alice, f.ws, "Open", None).await;
    let r = f
        .set(&f.alice, open, json!({ "changers": "everyone" }))
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let named = f.c.page(&f.alice, f.ws, "Named", None).await;
    let body = json!({ "changers": "some", "change_people": [f.cy.0] });
    assert_eq!(f.set(&f.alice, named, body).await.status(), StatusCode::OK);
    f.c.time_out(&f.alice, f.ws, f.cy.0, 60).await;
    let save = json!({ "title": "Mine", "text": "", "version": 1 });
    for doc in [open, named] {
        let r =
            f.c.put_json(&f.cy.1, &format!("/v1/docs/{doc}"), &save)
                .await;
        assert_eq!(error_code(r).await, "timed_out");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_locks_themselves_or_the_admins_out(pool: PgPool) {
    let f = Fx::new(pool).await;
    let (_, ann) = f.c.joined("ann", f.ws, "admin").await;
    let doc = f.c.page(&f.mo.1, f.ws, "Mine", None).await;
    // Mo names nobody, and stays in both by name.
    let nobody = json!({ "everyone": false, "changers": "some" });
    let r = f.set(&f.mo.1, doc, nobody).await;
    assert_eq!(r.status(), StatusCode::OK);
    let now: DocAccessResponse = r.json().await.unwrap();
    let names = |people: &[yapp_protocol::http::UserDto]| -> Vec<UserId> {
        people.iter().map(|p| p.id).collect()
    };
    assert_eq!(names(&now.people), [f.mo.0]);
    assert_eq!(names(&now.change_people), [f.mo.0]);
    assert_eq!((now.everyone, now.changers), (false, DocChangers::Some));
    assert_eq!(f.tree(&f.bob).await, [""; 0]);
    // Admins and the owner are in, and don't have to be named.
    for token in [&ann, &f.alice] {
        assert_eq!(f.tree(token).await, ["Mine"]);
        let save = json!({ "title": "Mine", "text": token, "version": 1 });
        let r = f.c.put_json(token, &format!("/v1/docs/{doc}"), &save).await;
        assert_ne!(r.status(), StatusCode::FORBIDDEN);
        let r = f.set(token, doc, json!({ "everyone": false })).await;
        assert_eq!(r.status(), StatusCode::OK);
        let now: DocAccessResponse = r.json().await.unwrap();
        assert_eq!(names(&now.people), [], "now it's only theirs");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_setting_names_who_is_there_and_the_version_it_was_made_on(pool: PgPool) {
    let f = Fx::new(pool).await;
    let doc = f.c.page(&f.alice, f.ws, "Rules", None).await;
    let everyones: Uuid = sqlx::query_scalar(
        "SELECT id FROM workspace_roles WHERE workspace_id = $1 AND builtin = 'everyone'",
    )
    .bind(f.ws.as_uuid())
    .fetch_one(&f.c.pool)
    .await
    .unwrap();
    let theirs = f.c.role(f.c.s.ws_b, "Theirs", &[]).await;
    for (body, refused) in [
        (json!({ "everyone": false, "roles": [everyones] }), 400),
        (json!({ "everyone": false, "roles": [theirs] }), 404),
        (json!({ "everyone": false, "people": [f.c.s.carol] }), 404),
        (json!({ "everyone": true, "people": [f.cy.0] }), 400),
        (
            json!({ "changers": "managers", "change_people": [f.cy.0] }),
            400,
        ),
        (json!({ "changers": "the_moon" }), 400),
        (
            json!({ "everyone": false, "people": vec![f.cy.0; 1], "x": 1 }),
            400,
        ),
    ] {
        let r = f.set(&f.alice, doc, body.clone()).await;
        assert_eq!(r.status().as_u16(), refused, "{body}");
    }
    let path = format!("/v1/docs/{doc}/access");
    let r = f.c.get(&f.alice, &path).await;
    let now: DocAccessResponse = r.json().await.unwrap();
    assert!(now.everyone && now.changers == DocChangers::AsAbove);
    // Two on the same version: one of them is told.
    let (a, b) = (
        json!({ "from": now.version, "everyone": false }),
        json!({ "from": now.version, "everyone": true, "changers": "everyone" }),
    );
    let (a, b) = tokio::join!(
        f.c.put_json(&f.alice, &path, &a),
        f.c.put_json(&f.alice, &path, &b)
    );
    let mut answers = [a.status(), b.status()];
    answers.sort();
    assert_eq!(answers, [StatusCode::OK, StatusCode::CONFLICT]);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_log_names_a_doc_only_to_those_who_see_it(pool: PgPool) {
    let f = Fx::new(pool).await;
    let secret = f.c.page(&f.alice, f.ws, "Secret", None).await;
    let rules = f.c.page(&f.alice, f.ws, "Rules", None).await;
    assert_eq!(f.log(&f.mo.1).await, ["Rules", "Secret"]);
    f.close(&f.alice, secret, &[], &[f.cy.0]).await;
    assert_eq!(f.log(&f.mo.1).await, ["Rules"]);
    let closed = "Secret: seen by 1 person added; changed by the same as what it's in";
    assert_eq!(f.log(&f.alice).await, ["Rules", "Secret", closed]);
    // A page with a hidden one in it is deleted: the log says no more of that than the list.
    assert_eq!(
        f.c.moved(&f.alice, secret, Some(rules)).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(f.c.deleted(&f.mo.1, rules, 0).await, StatusCode::NO_CONTENT);
    assert_eq!(f.log(&f.mo.1).await, ["Rules", "Rules"]);
    let all = f.log(&f.alice).await;
    assert_eq!(
        all.iter().filter(|s| *s == "Secret").count(),
        3,
        "made, and moved twice"
    );
    // Gone too, it stays with those who always saw it.
    assert_eq!(
        f.c.deleted(&f.alice, secret, 0).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(f.log(&f.mo.1).await, ["Rules", "Rules"]);
    assert_eq!(f.log(&f.alice).await.len(), all.len() + 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_role_that_opens_a_doc_is_given_by_someone_who_sees_it(pool: PgPool) {
    let f = Fx::new(pool).await;
    let doc = f.c.page(&f.alice, f.ws, "Secret", None).await;
    f.close(&f.alice, doc, &[f.raiders], &[]).await;
    let give = async |token: &str, to: UserId| {
        let path = format!("/v1/workspaces/{}/members/{to}/roles/{}", f.ws, f.raiders);
        let r = f.c.http.put(f.c.url(&path)).bearer_auth(token);
        let r = r.header("yapp-features", yapp_protocol::version::ROLES);
        r.send().await.unwrap()
    };
    // Mo manages roles, and isn't in it: not for someone else, nor for themselves.
    for to in [f.c.s.bob, f.mo.0] {
        let r = give(&f.mo.1, to).await;
        assert_eq!(r.status(), StatusCode::CONFLICT);
        assert!(!r.text().await.unwrap().contains("Secret"));
    }
    let r = give(&f.alice, f.mo.0).await;
    assert!(r.status().is_success(), "{}", r.status());
    let r = give(&f.mo.1, f.c.s.bob).await;
    assert!(r.status().is_success(), "{}", r.status());
    let read = f.c.get(&f.bob, &format!("/v1/docs/{doc}")).await;
    assert_eq!(read.json::<DocDto>().await.unwrap().text, "In Secret");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_doc_closed_meanwhile_isnt_saved_moved_or_deleted(pool: PgPool) {
    let f = Fx::new(pool).await;
    let doc = f.c.page(&f.alice, f.ws, "Rules", None).await;
    let raids = f.c.folder(&f.alice, f.ws, "Raids", None).await;
    let save = json!({ "title": "Mine", "text": "", "version": 1 });
    let one = format!("/v1/docs/{doc}");
    let into = json!({ "parent": raids });
    let place = format!("{one}/place");
    for n in 0..3 {
        // Each waits for its turn while the doc is closed to Mo.
        let lock = match n {
            0 => "SELECT 1 FROM workspace_docs WHERE id = ANY($1) FOR UPDATE",
            _ => {
                "SELECT 1 FROM workspaces w JOIN workspace_docs d ON d.workspace_id = w.id \
                  WHERE d.id = ANY($1) FOR UPDATE OF w"
            }
        };
        let mut tx = f.c.hold(lock, &[doc.as_uuid()]).await;
        let asked = async {
            match n {
                0 => f.c.put_json(&f.mo.1, &one, &save).await,
                1 => f.c.put_json(&f.mo.1, &place, &into).await,
                _ => f.c.delete(&f.mo.1, &one).await,
            }
        };
        let close = async {
            f.c.someone_waits().await;
            let close = "UPDATE workspace_docs SET seen_by_some = true WHERE id = $1";
            let close = sqlx::query(close).bind(doc.as_uuid());
            close.execute(&mut *tx).await.unwrap();
            tx.commit().await.unwrap();
        };
        let (r, ()) = tokio::join!(asked, close);
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{n}");
        let open = "UPDATE workspace_docs SET seen_by_some = false WHERE id = $1";
        sqlx::query(open)
            .bind(doc.as_uuid())
            .execute(&f.c.pool)
            .await
            .unwrap();
    }
    assert_eq!(f.tree(&f.bob).await, ["Raids/", "Rules"]);
}
