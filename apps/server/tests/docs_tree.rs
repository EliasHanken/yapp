//! Docs in a tree (`docs.tree.v1`, docs/plans/2026-12-27-docs.md, slice 2): what stands in what,
//! moving it, and deleting it with what's inside.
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
use support::{Ctx, error_code};
use yapp_domain::{DocId, DocKind, MAX_DOC_DEPTH, MAX_DOCS_IN_BIN};
use yapp_protocol::docs::DocsResponse;
use yapp_protocol::http::{AuditAction, AuditLogResponse};

#[sqlx::test(migrations = "./migrations")]
async fn pages_and_folders_stand_in_each_other(pool: PgPool) {
    let c = Ctx::with_docs(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ws = c.s.ws_a;
    let raids = c.folder(&alice, ws, "Raids", None).await;
    let bosses = c.page(&alice, ws, "Bosses", Some(raids)).await;
    let first = c.page(&alice, ws, "The first", Some(bosses)).await;
    let rules = c.page(&alice, ws, "Rules", None).await;
    assert_eq!(
        c.tree(&bob, ws).await,
        ["Raids/", "Raids/Bosses", "Raids/Bosses/The first", "Rules"]
    );
    let listed = c.docs_in_a_tree(&bob, ws).await.docs;
    let kind = |id| listed.iter().find(|d| d.id == id).unwrap().kind;
    assert_eq!(
        (kind(raids), kind(bosses)),
        (DocKind::Folder, DocKind::Page)
    );

    // A folder has a name, which can be changed, and no text.
    let text = json!({ "title": "Raids", "text": "words", "version": 1 });
    let path = format!("/v1/docs/{raids}");
    let r = c.put_json(&alice, &path, &text).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let name = json!({ "title": "Raiding", "text": "", "version": 1 });
    assert_eq!(
        c.put_json(&alice, &path, &name).await.status(),
        StatusCode::OK
    );
    let new = json!({ "title": "F", "text": "words", "kind": "folder" });
    let r = c
        .post_json(&alice, &format!("/v1/workspaces/{ws}/docs"), &new)
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    let new = json!({ "title": "F", "kind": "sheet" });
    let r = c
        .post_json(&alice, &format!("/v1/workspaces/{ws}/docs"), &new)
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);

    // Moved with what's in it, to the top and back in.
    assert_eq!(c.moved(&alice, bosses, None).await, StatusCode::NO_CONTENT);
    assert_eq!(
        c.moved(&alice, raids, Some(first)).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        c.tree(&bob, ws).await,
        [
            "Bosses",
            "Bosses/The first",
            "Bosses/The first/Raiding/",
            "Rules"
        ]
    );
    // Where it is already: nothing happens, and nothing is written down.
    assert_eq!(c.moved(&alice, rules, None).await, StatusCode::NO_CONTENT);
    let log = c.get(&alice, &format!("/v1/workspaces/{ws}/audit")).await;
    let log: AuditLogResponse = log.json().await.unwrap();
    let moves = (log.entries.iter()).filter(|e| e.action == AuditAction::DocMoved);
    let moves: Vec<&str> = moves.map(|e| e.detail.as_str()).collect();
    assert_eq!(moves, ["Raiding", "Bosses"], "which, and not where");
}

#[sqlx::test(migrations = "./migrations")]
async fn numbers_in_titles_count_as_numbers(pool: PgPool) {
    let long = |last: &str| format!("Long 1{}{last}", "0".repeat(70));
    let in_order = [
        "01".to_owned(),
        "1".to_owned(),
        "2".to_owned(),
        "10".to_owned(),
        "Day 2 of week 9".to_owned(),
        "Day 2 of week 10".to_owned(),
        "Evening 6".to_owned(),
        "evening 7".to_owned(),
        "Evening 60".to_owned(),
        // Too much for any integer.
        long("8"),
        long("9"),
        long("10"),
        "v1.9.2".to_owned(),
        "v1.10.1".to_owned(),
        // The first four do. More of them would let one name keep the server busy.
        "z1z1z1z1z10".to_owned(),
        "z1z1z1z1z9".to_owned(),
    ];
    let c = Ctx::with_docs(pool).await;
    let alice = c.login("alice").await;
    let ws = c.s.ws_a;
    for title in in_order.iter().rev() {
        c.page(&alice, ws, title, None).await;
    }
    let titles = async || {
        let docs = c.docs_in_a_tree(&alice, ws).await.docs;
        docs.into_iter().map(|d| d.title).collect::<Vec<_>>()
    };
    assert_eq!(titles().await, in_order);

    // The same name in two folders, or in capitals: always in the same order.
    let same = async |title: &str| {
        let docs = c.docs_in_a_tree(&alice, ws).await.docs;
        let same = docs.iter().filter(|d| d.title.to_lowercase() == title);
        same.map(|d| d.id).collect::<Vec<_>>()
    };
    let (one, two) = (
        c.folder(&alice, ws, "One", None).await,
        c.folder(&alice, ws, "Two", None).await,
    );
    c.page(&alice, ws, "Evening 6", Some(two)).await;
    c.page(&alice, ws, "Evening 6", Some(one)).await;
    c.page(&alice, ws, "EVENING 6", None).await;
    let first = same("evening 6").await;
    assert_eq!(first.len(), 4);
    assert!(first.is_sorted(), "by their ids: {first:?}");
}

#[sqlx::test(migrations = "./migrations")]
async fn without_a_number_titles_stand_as_the_database_sorts_words(pool: PgPool) {
    let words = [
        "Évora",
        "evora",
        "Zebra",
        "Ångström",
        "a-b",
        "ab",
        "a b",
        "Ab",
        "_x",
        "٣",
        "٢٠",
        "²",
    ];
    let words = words.map(str::to_owned).to_vec();
    let c = Ctx::with_docs(pool.clone()).await;
    let alice = c.login("alice").await;
    let ws = c.s.ws_a;
    for word in &words {
        c.page(&alice, ws, word, None).await;
    }
    let as_words = "SELECT v.title FROM workspace_docs d \
         JOIN workspace_doc_versions v ON v.doc_id = d.id AND v.version = d.version \
         WHERE d.workspace_id = $1 ORDER BY lower(v.title), d.id";
    let as_words: Vec<String> = sqlx::query_scalar(as_words)
        .bind(ws.as_uuid())
        .fetch_all(&pool)
        .await
        .unwrap();
    let docs = c.docs_in_a_tree(&alice, ws).await.docs;
    let titles: Vec<String> = docs.into_iter().map(|d| d.title).collect();
    assert_eq!(titles, as_words);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_doc_never_goes_inside_itself_or_too_deep(pool: PgPool) {
    let c = Ctx::with_docs(pool).await;
    let alice = c.login("alice").await;
    let ws = c.s.ws_a;
    let mut path: Vec<DocId> = Vec::new();
    for n in 0..MAX_DOC_DEPTH {
        let title = format!("{n}");
        path.push(c.page(&alice, ws, &title, path.last().copied()).await);
    }
    let last = *path.last().unwrap();
    let new = json!({ "title": "too deep", "parent": last });
    let r = c
        .post_json(&alice, &format!("/v1/workspaces/{ws}/docs"), &new)
        .await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    for into in [path[0], path[1], last] {
        assert_eq!(
            c.moved(&alice, path[0], Some(into)).await,
            StatusCode::BAD_REQUEST
        );
    }
    // Two high, where there's room for one.
    let other = c.page(&alice, ws, "other", None).await;
    c.page(&alice, ws, "in other", Some(other)).await;
    let shallow = path[MAX_DOC_DEPTH - 2];
    assert_eq!(
        c.moved(&alice, other, Some(shallow)).await,
        StatusCode::BAD_REQUEST
    );
    let room = path[MAX_DOC_DEPTH - 3];
    assert_eq!(
        c.moved(&alice, other, Some(room)).await,
        StatusCode::NO_CONTENT
    );

    // Each into the other at the same moment: one of them comes too late.
    let (a, b) = (
        c.page(&alice, ws, "a", None).await,
        c.page(&alice, ws, "b", None).await,
    );
    let (one, two) = tokio::join!(c.moved(&alice, a, Some(b)), c.moved(&alice, b, Some(a)));
    let mut answers = [one, two];
    answers.sort();
    assert_eq!(answers, [StatusCode::NO_CONTENT, StatusCode::BAD_REQUEST]);
}

#[sqlx::test(migrations = "./migrations")]
async fn deleting_takes_whats_inside_only_if_you_were_told_how_much(pool: PgPool) {
    let c = Ctx::with_docs(pool).await;
    let alice = c.login("alice").await;
    let ws = c.s.ws_a;
    let raids = c.folder(&alice, ws, "Raids", None).await;
    let bosses = c.page(&alice, ws, "Bosses", Some(raids)).await;
    c.page(&alice, ws, "The first", Some(bosses)).await;
    c.page(&alice, ws, "Rules", None).await;
    // An app from before trees names no number.
    let old = c.delete(&alice, &format!("/v1/docs/{raids}")).await;
    assert_eq!(error_code(old).await, "conflict");
    for wrong in [0, 1, 3] {
        assert_eq!(
            c.deleted(&alice, raids, wrong).await,
            StatusCode::CONFLICT,
            "{wrong}"
        );
    }
    let odd = c
        .delete(&alice, &format!("/v1/docs/{raids}?inside=-1"))
        .await;
    assert_eq!(odd.status(), StatusCode::BAD_REQUEST);
    assert_eq!(c.tree(&alice, ws).await.len(), 4, "nothing went");
    assert_eq!(c.deleted(&alice, raids, 2).await, StatusCode::NO_CONTENT);
    assert_eq!(c.tree(&alice, ws).await, ["Rules"]);
    let log = c.get(&alice, &format!("/v1/workspaces/{ws}/audit")).await;
    let log: AuditLogResponse = log.json().await.unwrap();
    let gone = (log.entries.iter()).filter(|e| e.action == AuditAction::DocDeleted);
    let mut gone: Vec<&str> = gone.map(|e| e.detail.as_str()).collect();
    gone.sort();
    assert_eq!(gone, ["Bosses", "Raids", "The first"]);

    // The whole workspace goes with its tree.
    let raids = c.folder(&alice, ws, "Raids", None).await;
    c.page(&alice, ws, "Bosses", Some(raids)).await;
    let gone = sqlx::query("DELETE FROM workspaces WHERE id = $1");
    gone.bind(ws.as_uuid()).execute(&c.pool).await.unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn whats_deleted_is_in_the_bin_and_nowhere_else(pool: PgPool) {
    let c = Ctx::with_docs(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let ws = c.s.ws_a;
    let raids = c.folder(&alice, ws, "Raids", None).await;
    let bosses = c.page(&alice, ws, "Bosses", Some(raids)).await;
    let first = c.page(&alice, ws, "The first", Some(bosses)).await;
    c.page(&alice, ws, "Rules", None).await;
    let before = c.tree(&bob, ws).await;
    assert_eq!(c.deleted(&alice, bosses, 1).await, StatusCode::NO_CONTENT);
    assert_eq!(c.tree(&alice, ws).await, ["Raids/", "Rules"]);
    for doc in [bosses, first] {
        let one = format!("/v1/docs/{doc}");
        for path in [
            one.clone(),
            format!("{one}/versions"),
            format!("{one}/access"),
        ] {
            let r = c.get(&alice, &path).await;
            assert_eq!(r.status(), StatusCode::NOT_FOUND, "{path}");
        }
        let save = json!({ "title": "Bosses", "text": "mine", "version": 1 });
        let r = c.put_json(&alice, &one, &save).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        assert_eq!(c.moved(&alice, doc, None).await, StatusCode::NOT_FOUND);
        assert_eq!(c.deleted(&alice, doc, 0).await, StatusCode::NOT_FOUND);
    }

    let bin = c.bin(&alice, ws).await;
    assert_eq!(bin.len(), 1, "what went in one go");
    let (doc, by) = (&bin[0].doc, bin[0].deleted_by.as_ref().unwrap().id);
    assert_eq!((doc.id, doc.title.as_str()), (bosses, "Bosses"));
    assert_eq!((doc.parent, bin[0].inside, by), (Some(raids), 1, c.s.alice));
    assert!(!bin[0].place_gone);
    assert!(c.bin(&bob, ws).await.is_empty(), "he couldn't delete it");
    let r = c
        .get(&carol, &format!("/v1/workspaces/{ws}/docs/bin"))
        .await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    assert_eq!(c.restored(&bob, bosses).await, StatusCode::FORBIDDEN);
    assert_eq!(c.restored(&carol, bosses).await, StatusCode::NOT_FOUND);
    assert_eq!(c.restored(&alice, first).await, StatusCode::NOT_FOUND);
    assert_eq!(c.restored(&alice, raids).await, StatusCode::NOT_FOUND);
    assert_eq!(c.restored(&alice, bosses).await, StatusCode::NO_CONTENT);
    assert_eq!(c.tree(&bob, ws).await, before);
    assert!(c.bin(&alice, ws).await.is_empty());
    assert_eq!(c.restored(&alice, bosses).await, StatusCode::NOT_FOUND);
    let log = c.get(&alice, &format!("/v1/workspaces/{ws}/audit")).await;
    let log: AuditLogResponse = log.json().await.unwrap();
    let back = log
        .entries
        .iter()
        .find(|e| e.action == AuditAction::DocRestored);
    assert_eq!(back.unwrap().detail, "Bosses");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_doc_whose_place_is_gone_comes_back_for_admins_only(pool: PgPool) {
    let c = Ctx::with_docs(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let ws = c.s.ws_a;
    let raids = c.folder(&alice, ws, "Raids", None).await;
    let bosses = c.page(&alice, ws, "Bosses", Some(raids)).await;
    assert_eq!(c.deleted(&alice, bosses, 0).await, StatusCode::NO_CONTENT);
    assert_eq!(c.deleted(&alice, raids, 0).await, StatusCode::NO_CONTENT);
    let bin = c.bin(&alice, ws).await;
    let titles: Vec<&str> = bin.iter().map(|b| b.doc.title.as_str()).collect();
    assert_eq!(titles, ["Raids", "Bosses"], "deleted last first");
    assert_eq!(bin[1].doc.parent, None, "it isn't there");
    let gone: Vec<bool> = bin.iter().map(|b| b.place_gone).collect();
    assert_eq!(gone, [false, true], "Raids stood at the top, which stays");
    assert_eq!(c.restored(&alice, bosses).await, StatusCode::NO_CONTENT);
    assert_eq!(c.tree(&alice, ws).await, ["Bosses"]);
    assert!(c.tree(&bob, ws).await.is_empty(), "until it's opened");
    assert_eq!(c.restored(&alice, raids).await, StatusCode::NO_CONTENT);
    assert_eq!(c.tree(&bob, ws).await, ["Raids/"]);

    // Its place got deeper meanwhile than anything may stand.
    let last = c.page(&alice, ws, "Last", Some(raids)).await;
    assert_eq!(c.deleted(&alice, last, 0).await, StatusCode::NO_CONTENT);
    let mut deep: Option<DocId> = None;
    for n in 1..MAX_DOC_DEPTH {
        deep = Some(c.page(&alice, ws, &n.to_string(), deep).await);
    }
    assert_eq!(c.moved(&alice, raids, deep).await, StatusCode::NO_CONTENT);
    let bin = c.bin(&alice, ws).await;
    assert_eq!((bin[0].doc.parent, bin[0].place_gone), (None, true));
    assert_eq!(c.restored(&alice, last).await, StatusCode::NO_CONTENT);
    let there = c.tree(&alice, ws).await;
    assert!(there.contains(&"Last".to_owned()), "{there:?}");
}

#[sqlx::test(migrations = "./migrations")]
async fn the_bin_keeps_a_doc_for_thirty_days(pool: PgPool) {
    let c = Ctx::with_docs(pool).await;
    let alice = c.login("alice").await;
    let ws = c.s.ws_a;
    let raids = c.folder(&alice, ws, "Raids", None).await;
    let bosses = c.page(&alice, ws, "Bosses", Some(raids)).await;
    let rules = c.page(&alice, ws, "Rules", None).await;
    assert_eq!(c.deleted(&alice, bosses, 0).await, StatusCode::NO_CONTENT);
    assert_eq!(c.deleted(&alice, raids, 0).await, StatusCode::NO_CONTENT);
    c.in_the_bin_for(29).await;
    assert_eq!(c.bin(&alice, ws).await.len(), 2);
    assert_eq!(c.deleted(&alice, rules, 0).await, StatusCode::NO_CONTENT);
    c.in_the_bin_for(1).await;
    let left = c.bin(&alice, ws).await;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].doc.id, rules);
    assert_eq!(c.restored(&alice, raids).await, StatusCode::NOT_FOUND);
    // What the log says of it stays, for all who read it.
    let about = "SELECT count(*) FROM audit_log WHERE detail = 'Bosses' AND doc_id IS NULL";
    let about: i64 = sqlx::query_scalar(about).fetch_one(&c.pool).await.unwrap();
    assert_eq!(about, 2, "made and deleted");

    // Nothing in it goes early: when it's full, for her at twice the limit, nothing more is deleted.
    let one = c.page(&alice, ws, "One more", None).await;
    let fill = "INSERT INTO workspace_docs (id, workspace_id, deleted_at, deleted_with) \
                SELECT id, $1, now(), id FROM (SELECT gen_random_uuid() AS id \
                FROM generate_series(1, $2)) new";
    let fill = sqlx::query(fill).bind(ws.as_uuid());
    let fill = fill.bind(i32::try_from(2 * MAX_DOCS_IN_BIN).unwrap() - 1);
    fill.execute(&c.pool).await.unwrap();
    assert_eq!(c.deleted(&alice, one, 0).await, StatusCode::BAD_REQUEST);
    assert_eq!(c.tree(&alice, ws).await, ["One more"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_makes_moves_renames_and_deletes_docs_without_end(pool: PgPool) {
    let c = Ctx::with_docs(pool).await;
    let alice = c.login("alice").await;
    let ws = c.s.ws_a;
    let raids = c.folder(&alice, ws, "Raids", None).await;
    let rules = c.page(&alice, ws, "Rules", None).await;
    let mut moved = 0;
    while c.moved(&alice, rules, Some(raids)).await == StatusCode::NO_CONTENT {
        moved += 1;
        assert!(moved < 200, "more than any person would");
    }
    assert!(moved >= 30, "someone tidying up isn't stopped: {moved}");
    let limited = StatusCode::TOO_MANY_REQUESTS;
    assert_eq!(c.moved(&alice, rules, None).await, limited);
    assert_eq!(c.deleted(&alice, rules, 0).await, limited);
    let name = json!({ "title": "Raiding", "text": "", "version": 1 });
    let r = c
        .put_json(&alice, &format!("/v1/docs/{raids}"), &name)
        .await;
    assert_eq!(r.status(), limited);
    let new = json!({ "title": "Raiding" });
    let r = c
        .post_json(&alice, &format!("/v1/workspaces/{ws}/docs"), &new)
        .await;
    assert_eq!(r.status(), limited);
}

#[sqlx::test(migrations = "./migrations")]
async fn only_those_who_may_change_a_place_arrange_it(pool: PgPool) {
    let c = Ctx::with_docs(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let ws = c.s.ws_a;
    let raids = c.folder(&alice, ws, "Raids", None).await;
    let rules = c.page(&alice, ws, "Rules", None).await;
    c.for_managers(raids).await;
    c.for_managers(rules).await;
    // Bob is a member, Carol is in another workspace.
    for (token, refused) in [
        (&bob, StatusCode::FORBIDDEN),
        (&carol, StatusCode::NOT_FOUND),
    ] {
        assert_eq!(c.moved(token, rules, Some(raids)).await, refused);
        assert_eq!(c.moved(token, rules, None).await, refused);
        assert_eq!(c.deleted(token, raids, 0).await, refused);
    }
    // Nothing goes into a doc of another workspace, or one that was never there.
    let theirs = c.page(&carol, c.s.ws_b, "Theirs", None).await;
    for into in [theirs, DocId::new()] {
        assert_eq!(
            c.moved(&alice, rules, Some(into)).await,
            StatusCode::NOT_FOUND
        );
        let new = json!({ "title": "New", "parent": into });
        let r = c
            .post_json(&alice, &format!("/v1/workspaces/{ws}/docs"), &new)
            .await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
    }
    assert_eq!(c.tree(&alice, ws).await, ["Raids/", "Rules"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_from_before_trees_sees_every_page_and_no_folder(pool: PgPool) {
    let c = Ctx::with_docs(pool).await;
    let alice = c.login("alice").await;
    let ws = c.s.ws_a;
    let raids = c.folder(&alice, ws, "Raids", None).await;
    c.page(&alice, ws, "Bosses", Some(raids)).await;
    let r = c.get(&alice, &format!("/v1/workspaces/{ws}/docs")).await;
    let listed: DocsResponse = r.json().await.unwrap();
    let titles: Vec<&str> = listed.docs.iter().map(|d| d.title.as_str()).collect();
    assert_eq!(titles, ["Bosses"]);
}
