//! Search in the text of docs (`docs.search.v1`, docs/plans/2026-12-27-docs.md, slice 20): you
//! find what the pages you see say now, and nothing tells of any other.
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
use support::{Ctx, comes_true, error_code, with_docs};
use yapp_domain::{DocEdit, DocEditId, DocId, MAX_DOC_CHARS, UserId, WorkspaceId};
use yapp_protocol::docs::DocDto;
use yapp_protocol::docs_search::{DocHitDto, DocSearchResponse, MAX_DOC_HITS};
use yapp_server::app::Config;

/// Alice owns the workspace, and Bob is a member like any other.
struct Fx {
    c: Ctx,
    ws: WorkspaceId,
    alice: String,
    bob: String,
}

impl Fx {
    async fn new(pool: PgPool) -> Fx {
        let c = Ctx::with_docs(pool).await;
        let (alice, bob) = (c.login("alice").await, c.login("bob").await);
        let ws = c.s.ws_a;
        Fx { c, ws, alice, bob }
    }

    async fn page(&self, parent: Option<DocId>, title: &str, text: &str) -> DocId {
        let body = json!({ "title": title, "text": text, "parent": parent });
        let path = format!("/v1/workspaces/{}/docs", self.ws);
        let made = self.c.post_json(&self.alice, &path, &body).await;
        assert_eq!(made.status(), StatusCode::CREATED);
        made.json::<DocDto>().await.unwrap().summary.id
    }

    async fn asked(&self, token: &str, ws: WorkspaceId, q: &str) -> reqwest::Response {
        let url = self.c.url(&format!("/v1/workspaces/{ws}/docs/search"));
        let asked = self.c.http.get(url).query(&[("q", q)]).bearer_auth(token);
        asked.send().await.unwrap()
    }

    async fn answer(&self, token: &str, q: &str) -> DocSearchResponse {
        let r = self.asked(token, self.ws, q).await;
        assert_eq!(r.status(), StatusCode::OK, "{q:?}: {:?}", r.text().await);
        r.json().await.unwrap()
    }

    async fn found(&self, token: &str, q: &str) -> Vec<DocId> {
        let hits = self.answer(token, q).await.hits.into_iter();
        hits.map(|hit| hit.doc_id).collect()
    }

    /// Only `people` see `doc`, and those who run the workspace.
    async fn only_for(&self, doc: DocId, people: &[UserId]) {
        let path = format!("/v1/docs/{doc}/access");
        let now: Value = (self.c.get(&self.alice, &path).await.json().await).unwrap();
        let body = json!({
            "from": now["version"], "everyone": false, "people": people, "roles": [],
        });
        let set = self.c.put_json(&self.alice, &path, &body).await;
        assert_eq!(set.status(), StatusCode::OK, "{:?}", set.text().await);
    }

    async fn save(&self, doc: DocId, text: &str) {
        let path = format!("/v1/docs/{doc}");
        let was: DocDto = self.c.get(&self.alice, &path).await.json().await.unwrap();
        let body = json!({
            "title": was.summary.title, "text": text, "version": was.summary.version,
            "number": was.number,
        });
        let saved = self.c.put_json(&self.alice, &path, &body).await;
        assert_eq!(saved.status(), StatusCode::OK);
    }

    /// Alice has `doc` open, and types: `edit` on the text after the edit `on`.
    async fn types(&self, doc: DocId, on: u64, edit: DocEdit) {
        let body = json!({ "id": DocEditId::new(), "on": on, "edit": edit });
        let path = format!("/v1/docs/{doc}/edits");
        let typed = self.c.post_json(&self.alice, &path, &body).await;
        assert_eq!(typed.status(), StatusCode::OK, "{:?}", typed.text().await);
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn words_are_found_in_pages_those_changed_last_first(pool: PgPool) {
    let f = Fx::new(pool).await;
    let text = "# Plan\n\nBring blåbær and the **old** saves.";
    let plan = f.page(None, "Friday", text).await;
    let food = f
        .page(None, "Food", "Blåbærsyltetøy, og ærlig talt øl")
        .await;
    f.page(None, "Blåbær", "Only its name has it").await;

    assert_eq!(f.found(&f.bob, "blåbær").await, [food, plan], "not by name");
    assert_eq!(f.found(&f.bob, "SAVE old").await, [plan], "in any order");
    assert_eq!(f.found(&f.bob, "ØL ærlig").await, [food]);
    assert_eq!(f.found(&f.bob, "bær").await, [], "only where words begin");
    assert_eq!(f.found(&f.bob, "old blåbærsyltetøy").await, []);
    let hit = DocHitDto {
        doc_id: plan,
        at: 37,
        piece: "Bring blåbær and the **old** saves.".into(),
    };
    let answer = f.answer(&f.bob, "saves").await;
    assert_eq!((answer.hits, answer.has_more), (vec![hit], false));

    // Food was changed last until now.
    f.save(plan, "Bring blåbær.").await;
    assert_eq!(f.found(&f.bob, "blåbær").await, [plan, food]);
    assert_eq!(f.found(&f.alice, "saves").await, [], "no old version");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_page_you_dont_see_leaves_no_trace(pool: PgPool) {
    let f = Fx::new(pool).await;
    let open = f.page(None, "Open", "the needle is here").await;
    let before = f.answer(&f.bob, "needle").await;
    let nothing = f.answer(&f.bob, "secret").await;

    let place = f.c.folder(&f.alice, f.ws, "Staff", None).await;
    let shut = f.page(Some(place), "In it", "a secret needle").await;
    f.only_for(place, &[]).await;
    // More than fit into an answer, and changed later than what he sees.
    for n in 0..=MAX_DOC_HITS {
        f.page(Some(place), &format!("More {n}"), "a secret needle")
            .await;
    }
    assert_eq!(f.answer(&f.bob, "needle").await, before);
    assert_eq!(f.answer(&f.bob, "secret").await, nothing);
    assert_eq!(f.found(&f.bob, "needle").await, [open]);
    let hers = f.answer(&f.alice, "needle").await;
    assert_eq!((hers.hits.len(), hers.has_more), (MAX_DOC_HITS, true));

    // For him from now on, and then not any more.
    f.only_for(place, &[f.c.s.bob]).await;
    assert!(f.answer(&f.bob, "needle").await.has_more);
    f.only_for(shut, &[]).await;
    let his = f.answer(&f.bob, "secret").await;
    assert_eq!((his.hits.len(), his.has_more), (MAX_DOC_HITS, true));
    f.only_for(place, &[]).await;
    assert_eq!(f.answer(&f.bob, "needle").await, before);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_workspace_you_arent_in_is_as_one_that_isnt_there(pool: PgPool) {
    let f = Fx::new(pool).await;
    f.page(None, "Open", "the needle is here").await;
    let (_, eve) = f.c.joined("eve", f.c.s.ws_b, "admin").await;
    let there = f.asked(&eve, f.ws, "needle").await;
    let nowhere = f.asked(&eve, WorkspaceId::new(), "needle").await;
    for r in [&there, &nowhere] {
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
    }
    let (there, nowhere) = (there.text().await.unwrap(), nowhere.text().await.unwrap());
    assert_eq!(there, nowhere);
    // Her own says nothing of it either.
    let own = f.asked(&eve, f.c.s.ws_b, "needle").await;
    let own: DocSearchResponse = own.json().await.unwrap();
    assert_eq!(own, DocSearchResponse::default());
    let gone = "DELETE FROM memberships WHERE workspace_id = $1 AND user_id = $2";
    let gone = sqlx::query(gone).bind(f.ws.as_uuid());
    let gone = gone.bind(f.c.s.bob.as_uuid()).execute(&f.c.pool);
    gone.await.unwrap();
    let his = f.asked(&f.bob, f.ws, "needle").await;
    assert_eq!(his.status(), StatusCode::NOT_FOUND, "he was in it");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_deleted_page_isnt_found_until_its_back(pool: PgPool) {
    let f = Fx::new(pool).await;
    let page = f.page(None, "Old", "the needle").await;
    assert_eq!(f.c.deleted(&f.alice, page, 0).await, StatusCode::NO_CONTENT);
    assert_eq!(f.answer(&f.alice, "needle").await, Default::default());
    assert_eq!(f.c.restored(&f.alice, page).await, StatusCode::NO_CONTENT);
    assert_eq!(f.found(&f.alice, "needle").await, [page]);
}

#[sqlx::test(migrations = "./migrations")]
async fn whats_typed_is_found_soon_and_whats_taken_out_never(pool: PgPool) {
    let f = Fx::new(pool).await;
    let page = f.page(None, "Plan", "the password is hunter").await;
    let open = format!("/v1/docs/{page}/open");
    let opened =
        f.c.put_json(&f.alice, &open, &json!({ "have": null }))
            .await;
    assert_eq!(opened.status(), StatusCode::OK);

    // The first letters are kept at once, and those after them once she pauses.
    f.types(page, 0, DocEdit::replacing(0, 0, "raid ")).await;
    assert_eq!(f.found(&f.bob, "raid hunter").await, [page]);
    f.types(page, 1, DocEdit::replacing(5, 22, "gone")).await;
    let words = "SELECT words @@ to_tsquery('simple', 'hunter') FROM workspace_doc_words";
    let still: bool = sqlx::query_scalar(words)
        .fetch_one(&f.c.pool)
        .await
        .unwrap();
    assert!(still, "or the next line shows nothing");
    assert_eq!(f.answer(&f.bob, "hunter").await, Default::default());
    let shown = f.answer(&f.bob, "raid").await.hits;
    assert_eq!(shown[0].piece, "raid gone", "as it is now");
    // Not by searching again and again, of which there's only so much.
    let kept = async || {
        let words = "SELECT words @@ to_tsquery('simple', 'gone') FROM workspace_doc_words";
        let kept = sqlx::query_scalar::<_, bool>(words);
        kept.fetch_one(&f.c.pool).await.unwrap()
    };
    assert!(comes_true(kept).await);
    assert_eq!(f.found(&f.bob, "gone").await, [page]);
}

#[sqlx::test(migrations = "./migrations")]
async fn what_isnt_a_search_is_refused_and_searching_a_lot_too(pool: PgPool) {
    let f = Fx::new(pool).await;
    let page = f.page(None, "Plan", "fine dandy").await;
    let long = "x".repeat(201);
    let many = "ab cd ef gh ij kl mn op qr";
    for q in ["", " ", "a", "&|!()", &long, many] {
        let r = f.asked(&f.bob, f.ws, q).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{q:?}");
        assert_eq!(error_code(r).await, "invalid_request");
    }
    let path = format!("/v1/workspaces/{}/docs/search", f.ws);
    let without = f.c.get(&f.bob, &path).await;
    assert_eq!(without.status(), StatusCode::BAD_REQUEST);
    for q in ["fine & !dandy | x", "'fine':* <-> (dandy)", "fine:B\\"] {
        assert_eq!(f.found(&f.alice, q).await, [page], "{q:?}");
    }
    // Counted together with the search for messages.
    let mut last = StatusCode::OK;
    for _ in 0..40 {
        last = f.c.get(&f.alice, "/v1/search?q=fine").await.status();
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
    let hers = f.asked(&f.alice, f.ws, "fine").await;
    assert_eq!(hers.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_server_without_docs_has_no_such_search(pool: PgPool) {
    let f = Fx::new(pool).await;
    let asks = ["docs.v1", "docs.search.v1"];
    assert_eq!(f.c.server_lists(&f.bob, &asks).await, asks);
    let c = f.c.restarted_as(Config::default()).await;
    let bob = c.login("bob").await;
    assert_eq!(c.server_lists(&bob, &asks).await, [""; 0]);
    let path = format!("/v1/workspaces/{}/docs/search?q=fine", f.ws);
    assert_eq!(c.get(&bob, &path).await.status(), StatusCode::NOT_FOUND);
}

/// What a database would split otherwise than we do, or not at all, each with words to find it by.
const ODD: [(&str, &str); 9] = [
    ("Due 2026-12-30.", "2026-12-30"),
    ("the raid/boss room", "boss"),
    ("Zul-12 is open", "zul-12"),
    ("see <boss list>", "boss"),
    ("a <b and more c>", "more"),
    (
        "https://docs.example.com/plans?raid=1",
        "example plans raid",
    ),
    ("før–etter «ØL»", "etter øl"),
    ("BLÅBÆR og Ærlig", "blåb ærl"),
    ("Bla\u{30a}bær caf\u{e9}", "bla\u{30a}bær café"),
];

#[sqlx::test(migrations = "./migrations")]
async fn a_word_is_found_whatever_stands_beside_it(pool: PgPool) {
    let f = Fx::new(pool).await;
    for (text, q) in ODD {
        let page = f.page(None, "Odd", text).await;
        assert!(
            f.found(&f.bob, q).await.contains(&page),
            "{q:?} in {text:?}"
        );
    }
    // Longer than the database holds.
    let long = "å".repeat(5_000);
    let page = f.page(None, "Long", &long).await;
    assert_eq!(f.found(&f.alice, &long[..400]).await, [page]);
}

/// A server that has pages gets search: one page as it was made, one that was typed in since its
/// newest version, and odd ones.
#[sqlx::test(migrations = "./migrations")]
async fn pages_from_before_are_found(pool: PgPool) {
    let f = Fx::new(pool).await;
    let made = f.page(None, "Made", "old needle").await;
    f.save(made, "a needle").await;
    let typed = f.page(None, "Typed", "nothing").await;
    let now = "INSERT INTO workspace_doc_texts (doc_id, number, body, in_version, since) \
               VALUES ($1, 0, 'typed needle', 0, now())";
    let now = sqlx::query(now).bind(typed.as_uuid());
    now.execute(&f.c.pool).await.unwrap();
    let mut odd = Vec::new();
    for (text, q) in ODD {
        odd.push((f.page(None, "Odd", text).await, q));
    }
    let before = "DELETE FROM workspace_doc_words";
    sqlx::query(before).execute(&f.c.pool).await.unwrap();
    assert_eq!(f.found(&f.bob, "needle").await, []);

    let c = f.c.restarted_as(with_docs()).await;
    let f = Fx { c, ..f };
    let all = i64::try_from(odd.len() + 2).unwrap();
    let filled = async || {
        let kept = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspace_doc_words");
        kept.fetch_one(&f.c.pool).await.unwrap() == all
    };
    assert!(comes_true(filled).await);
    assert_eq!(f.found(&f.bob, "needle").await, [typed, made]);
    assert_eq!(f.found(&f.bob, "old").await, []);
    for (page, q) in odd {
        assert!(f.found(&f.bob, q).await.contains(&page), "{q:?}");
    }
}

/// As many of the longest pages as a workspace has, every word another one.
#[sqlx::test(migrations = "./migrations")]
#[ignore = "takes a while: run it to see what the largest search costs"]
async fn the_largest_search_is_answered_in_time(pool: PgPool) {
    let f = Fx::new(pool).await;
    let page = f.page(None, "One", "needle").await;
    let words: Vec<String> = (0..).map(|n| format!("w{n:x}")).take(10_000).collect();
    let text: String = words.join(" ").chars().take(MAX_DOC_CHARS - 7).collect();
    f.save(page, &format!("{text} needle")).await;
    for sql in [
        "INSERT INTO workspace_docs (id, workspace_id, version) \
         SELECT gen_random_uuid(), workspace_id, 1 FROM workspace_docs, generate_series(1, 999)",
        "INSERT INTO workspace_doc_versions (doc_id, version, title, body) \
         SELECT d.id, 1, 'Many', (SELECT body FROM workspace_doc_versions ORDER BY version DESC \
         LIMIT 1) FROM workspace_docs d WHERE d.version = 1",
        "INSERT INTO workspace_doc_words SELECT d.id, w.words FROM workspace_docs d, \
         workspace_doc_words w WHERE d.version = 1",
    ] {
        sqlx::query(sql).execute(&f.c.pool).await.unwrap();
    }
    for q in ["needle", "w1 w2 w3 w4 w5 w6 w7 needle", "nowhere"] {
        let since = std::time::Instant::now();
        let hits = f.answer(&f.alice, q).await.hits.len();
        println!("{q}: {hits} hits in {:?}", since.elapsed());
    }
}
