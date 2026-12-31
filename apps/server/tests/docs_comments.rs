//! Comments on docs, and mentions in both (`docs.comments.v1`, docs/plans/2026-12-27-docs.md,
//! slices 15 and 16): comments stay on their words, and only who sees a page learns of either.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;
#[path = "support/tree.rs"]
mod tree;

use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, comes_true, next_matching, with_docs};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ClientMessageId, DocCommentId, DocEdit, DocEditId, DocId, UserId, WorkspaceId};
use yapp_protocol::docs_comments::{
    CantSeeResponse, DocCommentsResponse, DocMentionDto, DocMentionsResponse, DocThreadDto,
    NewDocCommentResponse,
};
use yapp_protocol::docs_live::DocSelection;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{AuditEntryDto, AuditLogResponse, UserDto};
use yapp_server::app::Config;

/// Alice owns the workspace, Bob and Cy are members; a page that everyone sees and Alice writes.
struct Fx {
    c: Ctx,
    ws: WorkspaceId,
    alice: String,
    bob: String,
    cy: (UserId, String),
    doc: DocId,
}

impl Fx {
    async fn new(pool: PgPool, text: &str) -> Fx {
        let config = Config {
            doc_upkeep_every: Duration::from_millis(50),
            ..with_docs()
        };
        Fx::on(Ctx::with_config(pool, config).await, text).await
    }

    async fn on(c: Ctx, text: &str) -> Fx {
        let ws = c.s.ws_a;
        let (alice, bob) = (c.login("alice").await, c.login("bob").await);
        let cy = c.joined("cy", ws, "member").await;
        let body = json!({ "title": "Plan", "text": text });
        let path = format!("/v1/workspaces/{ws}/docs");
        let made: Value = c
            .post_json(&alice, &path, &body)
            .await
            .json()
            .await
            .unwrap();
        let doc = serde_json::from_value(made["id"].clone()).unwrap();
        Fx {
            c,
            ws,
            alice,
            bob,
            cy,
            doc,
        }
    }

    fn path(&self, rest: &str) -> String {
        format!("/v1/docs/{}/comments{rest}", self.doc)
    }

    async fn say(&self, token: &str, body: Value) -> reqwest::Response {
        self.c.post_json(token, &self.path(""), &body).await
    }

    /// A comment by `token` on what stands from `from` to `to` after the edit `on`.
    async fn about(
        &self,
        token: &str,
        (on, from, to): (u64, usize, usize),
        text: &str,
    ) -> DocCommentId {
        let id = DocCommentId::new();
        let about = json!({ "on": on, "from": from, "to": to });
        let body = json!({ "id": id, "text": text, "about": about });
        let r = self.say(token, body).await;
        assert_eq!(r.status(), StatusCode::OK, "{:?}", r.text().await);
        id
    }

    async fn threads(&self, token: &str) -> Vec<DocThreadDto> {
        let r = self.c.get(token, &self.path("")).await;
        assert_eq!(r.status(), StatusCode::OK, "{:?}", r.text().await);
        r.json::<DocCommentsResponse>().await.unwrap().threads
    }

    async fn write(&self, on: u64, edit: DocEdit) {
        self.write_as(&self.alice, on, edit).await;
    }

    /// Writing paused after the edit `number`, and whom the page mentions was looked at.
    async fn looked_at(&self, number: i64) {
        let stored = async || {
            let sql = "SELECT count(*) FROM workspace_doc_texts WHERE number = $1";
            let sql = sqlx::query_scalar::<_, i64>(sql).bind(number);
            sql.fetch_one(&self.c.pool).await.unwrap() == 1
        };
        // The first edit after a version is stored at once.
        tokio::time::sleep(Duration::from_millis(5_200)).await;
        assert!(comes_true(stored).await);
        // It's looked at in the same turn: this waits for it.
        let open = format!("/v1/docs/{}/open", self.doc);
        let r = self.c.put_json(&self.alice, &open, &json!({})).await;
        assert_eq!(r.status(), StatusCode::OK);
    }

    async fn write_as(&self, token: &str, on: u64, edit: DocEdit) {
        let path = format!("/v1/docs/{}", self.doc);
        let (open, nothing) = (format!("{path}/open"), json!({}));
        let r = self.c.put_json(token, &open, &nothing).await;
        assert_eq!(r.status(), StatusCode::OK);
        let body = json!({ "id": DocEditId::new(), "on": on, "edit": edit });
        let r = self
            .c
            .post_json(token, &format!("{path}/edits"), &body)
            .await;
        assert_eq!(r.status(), StatusCode::OK, "{:?}", r.text().await);
    }

    async fn mentions(&self, token: &str) -> Vec<DocMentionDto> {
        let r = self.c.get(token, "/v1/account/doc-mentions").await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<DocMentionsResponse>().await.unwrap().mentions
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

fn at(from: usize, to: usize) -> Option<DocSelection> {
    Some(DocSelection { from, to })
}

#[sqlx::test(migrations = "./migrations")]
async fn a_comment_stays_on_its_words_as_the_page_is_edited(pool: PgPool) {
    let mut f = Fx::new(pool, "Bring bread and jam").await;
    f.c.for_managers(f.doc).await;
    f.about(&f.bob, (0, 6, 11), "Which one?").await;
    let thread = f.threads(&f.alice).await.remove(0);
    assert_eq!((thread.at, thread.words.as_str()), (at(6, 11), "bread"));
    assert_eq!(thread.comments[0].author.as_ref().unwrap().id, f.c.s.bob);

    f.write(0, DocEdit::replacing(0, 0, "Do ")).await;
    // Said about the text before that edit.
    f.about(&f.cy.1, (0, 16, 19), "Yes").await;
    f.write(1, DocEdit::replacing(12, 0, "fresh ")).await;
    let places = async |f: &Fx| -> Vec<_> {
        let threads = f.threads(&f.alice).await;
        threads.into_iter().map(|t| (t.words, t.at)).collect()
    };
    let expected = [
        ("bread".to_owned(), at(9, 20)),
        ("jam".to_owned(), at(25, 28)),
    ];
    assert_eq!(places(&f).await, expected);

    // Also once a version is made and the edits are gone, and the server starts again.
    for sql in [
        "UPDATE workspace_doc_texts SET changed_at = changed_at - interval '1 hour'",
        "UPDATE workspace_doc_edits SET at = at - interval '8 days'",
    ] {
        sqlx::query(sql).execute(&f.c.pool).await.unwrap();
    }
    let left = async || {
        let left = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspace_doc_edits");
        left.fetch_one(&f.c.pool).await.unwrap() == 0
    };
    assert!(comes_true(left).await, "the edits go");
    f.c.restart().await;
    assert_eq!(places(&f).await, expected);

    // Without its words it's about the page.
    f.write(2, DocEdit::replacing(20, 8, "")).await;
    let threads = f.threads(&f.alice).await;
    assert_eq!((threads[1].at, threads[1].words.as_str()), (None, "jam"));
    assert_eq!(threads[0].at, at(9, 20));
    // As in an old version, what was taken out is only there for those who may change the page.
    let threads = f.threads(&f.bob).await;
    assert_eq!((threads[1].at, threads[1].words.as_str()), (None, ""));
    assert_eq!(threads[0].words, "brefresh ad");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_thread_is_answered_closed_and_opened_again(pool: PgPool) {
    let f = Fx::new(pool, "Bring bread").await;
    let c = &f.c;
    let mut alices = c.gateway_with(&f.alice, &["docs.live.v1"]).await;
    let open = format!("/v1/docs/{}/open", f.doc);
    c.put_json(&f.alice, &open, &json!({})).await;
    let first = DocCommentId::new();
    let body = json!({ "id": first, "text": "Who?" });
    assert_eq!(f.say(&f.bob, body.clone()).await.status(), StatusCode::OK);
    let told = |frame| matches!(frame, ServerFrame::DocComments { .. }).then_some(());
    next_matching(&mut alices, "doc.comments", told).await;
    // Sent twice, it's there once; and nobody else's id is theirs.
    assert_eq!(f.say(&f.bob, body.clone()).await.status(), StatusCode::OK);
    assert_eq!(f.say(&f.cy.1, body).await.status(), StatusCode::BAD_REQUEST);
    let answer = DocCommentId::new();
    let body = json!({ "id": answer, "text": "Me", "thread": first });
    assert_eq!(f.say(&f.cy.1, body).await.status(), StatusCode::OK);
    let body = json!({ "id": DocCommentId::new(), "text": "?", "thread": answer });
    let r = f.say(&f.cy.1, body).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "an answer is no thread");

    let done = f.path(&format!("/{first}/done"));
    for (is, by) in [(true, Some(f.cy.0)), (false, None)] {
        let r = c.put_json(&f.cy.1, &done, &json!({ "done": is })).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
        let threads = f.threads(&f.bob).await;
        assert_eq!(threads.len(), 1);
        let said: Vec<&str> = threads[0]
            .comments
            .iter()
            .map(|c| c.text.as_str())
            .collect();
        assert_eq!(said, ["Who?", "Me"]);
        assert_eq!(threads[0].done_at.is_some(), is);
        assert_eq!(threads[0].done_by.as_ref().map(|u| u.id), by);
    }
    for (who, may) in [(&f.bob, [false, false]), (&f.cy.1, [false, true])] {
        let comments = f.threads(who).await.remove(0).comments;
        let said: Vec<bool> = comments.iter().map(|c| c.may_delete).collect();
        assert_eq!(said, may, "with Bob's would go Cy's");
    }

    // Bob's takes nobody's answer along, and Alice's hand is free.
    let r = c.delete(&f.bob, &f.path(&format!("/{answer}"))).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = c.delete(&f.bob, &f.path(&format!("/{first}"))).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    let r = c.delete(&f.cy.1, &f.path(&format!("/{answer}"))).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert!(f.threads(&f.bob).await[0].comments[0].may_delete);
    let r = c.delete(&f.alice, &f.path(&format!("/{first}"))).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert!(f.threads(&f.bob).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn only_who_sees_the_page_reads_or_writes_comments(pool: PgPool) {
    let f = Fx::new(pool, "Secret").await;
    let c = &f.c;
    let first = f.about(&f.bob, (0, 0, 6), "Hm").await;
    f.close_to(&[c.s.alice, f.cy.0]).await;
    let carol = c.login("carol").await;
    let new = || json!({ "id": DocCommentId::new(), "text": "x" });
    for token in [&f.bob, &carol] {
        let answers = [
            c.get(token, &f.path("")).await,
            f.say(token, new()).await,
            c.put_json(
                token,
                &f.path(&format!("/{first}/done")),
                &json!({ "done": true }),
            )
            .await,
            c.delete(token, &f.path(&format!("/{first}"))).await,
            c.get(token, &format!("/v1/docs/{}/cant-see?names=cy", f.doc))
                .await,
        ];
        for r in answers {
            assert_eq!(r.status(), StatusCode::NOT_FOUND);
        }
    }
    assert_eq!(f.threads(&f.cy.1).await.len(), 1);
    c.time_out(&f.alice, f.ws, f.cy.0, 10).await;
    assert_ne!(f.say(&f.cy.1, new()).await.status(), StatusCode::OK);
    assert_eq!(f.threads(&f.cy.1).await.len(), 1, "they still read");

    for (body, why) in [
        (json!({ "id": DocCommentId::new(), "text": " " }), "nothing"),
        (
            json!({ "id": DocCommentId::new(), "text": "x".repeat(2001) }),
            "long",
        ),
    ] {
        let r = f.say(&f.alice, body).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{why}");
    }
    let about = json!({ "on": 0, "from": 3, "to": 99 });
    let body = json!({ "id": DocCommentId::new(), "text": "x", "about": about });
    assert_eq!(f.say(&f.alice, body).await.status(), StatusCode::CONFLICT);
}

#[sqlx::test(migrations = "./migrations")]
async fn someone_mentioned_in_a_page_is_told_once_and_only_if_they_see_it(pool: PgPool) {
    let f = Fx::new(pool, "Plan").await;
    let c = &f.c;
    let mut bobs = c.gateway_with(&f.bob, &["docs.live.v1"]).await;
    f.write(0, DocEdit::replacing(4, 0, "\nBread: @bo")).await;
    f.write(1, DocEdit::replacing(15, 0, "b, soon. @alice too"))
        .await;
    let told = |frame| matches!(frame, ServerFrame::DocMentions).then_some(());
    // Writing has to pause first.
    let listed = comes_true(async || f.mentions(&f.bob).await.len() == 1).await;
    assert!(listed);
    next_matching(&mut bobs, "doc.mentions", told).await;
    let mention = f.mentions(&f.bob).await.remove(0);
    assert_eq!(mention.line, "Bread: @bob, soon. @alice too");
    assert_eq!((mention.doc_id, mention.title.as_str()), (f.doc, "Plan"));
    assert_eq!(mention.by.as_ref().unwrap().id, c.s.alice);
    assert_eq!((mention.thread, mention.done), (None, false));
    assert!(f.mentions(&f.alice).await.is_empty(), "not of one's own");

    let done = format!("/v1/account/doc-mentions/{}", mention.id);
    let r = c.put_json(&f.cy.1, &done, &json!({ "done": true })).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "somebody else's");
    let r = c.put_json(&f.bob, &done, &json!({ "done": true })).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert!(f.mentions(&f.bob).await[0].done);

    // Bob can't see it any more: it's gone from his list, and Cy is told when he may see it.
    f.close_to(&[c.s.alice]).await;
    assert!(f.mentions(&f.bob).await.is_empty());
    let cant = c
        .get(
            &f.alice,
            &format!("/v1/docs/{}/cant-see?names=bob,alice,CY,nobody", f.doc),
        )
        .await;
    let cant: CantSeeResponse = cant.json().await.unwrap();
    let cant: Vec<UserId> = cant.people.iter().map(|person| person.id).collect();
    assert_eq!(cant, [c.s.bob, f.cy.0]);
    f.write(2, DocEdit::replacing(0, 0, "@cy @bob\n")).await;
    let looked = "SELECT count(*) FROM workspace_doc_texts WHERE number = 3";
    let looked = async || {
        let looked = sqlx::query_scalar::<_, i64>(looked);
        looked.fetch_one(&c.pool).await.unwrap() == 1
    };
    assert!(comes_true(looked).await);
    assert!(f.mentions(&f.cy.1).await.is_empty());
    f.close_to(&[c.s.alice, f.cy.0]).await;
    assert!(f.mentions(&f.cy.1).await.is_empty(), "not by that alone");
    f.write(3, DocEdit::replacing(0, 0, "x ")).await;
    assert!(comes_true(async || f.mentions(&f.cy.1).await.len() == 1).await);
    f.close_to(&[c.s.alice, c.s.bob]).await;
    let bobs = f.mentions(&f.bob).await;
    assert_eq!((bobs.len(), bobs[0].done), (1, true), "once a page");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_block_holds_however_often_a_page_is_looked_at(pool: PgPool) {
    let mut f = Fx::new(pool, "Plan").await;
    let block = format!("/v1/account/blocks/{}", f.c.s.alice);
    f.c.put_json(&f.bob, &block, &json!({})).await;
    let none = async |f: &Fx, when: &str| {
        assert!(f.mentions(&f.bob).await.is_empty(), "{when}: blocked");
        assert!(f.mentions(&f.alice).await.is_empty(), "{when}: their own");
    };
    f.write(0, DocEdit::replacing(4, 0, "\n@bob @alice")).await;
    f.looked_at(1).await;
    none(&f, "written").await;
    // Whoever wrote the names isn't in what was written since.
    f.write(1, DocEdit::replacing(0, 0, "x")).await;
    f.looked_at(2).await;
    none(&f, "looked at again").await;
    f.c.restart().await;
    f.write(2, DocEdit::replacing(0, 0, "x")).await;
    f.looked_at(3).await;
    none(&f, "read again").await;

    // It's still known who wrote them, and where they stand by now.
    f.c.delete(&f.bob, &block).await;
    f.write(3, DocEdit::replacing(0, 0, "x")).await;
    f.looked_at(4).await;
    let bobs = f.mentions(&f.bob).await;
    assert_eq!((bobs.len(), bobs[0].line.as_str()), (1, "@bob @alice"));
    assert_eq!(bobs[0].by.as_ref().unwrap().id, f.c.s.alice);
    assert!(f.mentions(&f.alice).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_is_told_of_a_name_when_it_isnt_known_who_wrote_it(pool: PgPool) {
    let mut f = Fx::new(pool, "Plan").await;
    let c = &f.c;
    let mo = c.joined("mo", f.ws, "admin").await;
    let block = format!("/v1/account/blocks/{}", c.s.alice);
    c.put_json(&f.bob, &block, &json!({})).await;
    // Mo's stands first. Then only Alice's is left, which was never looked at by itself.
    f.close_to(&[c.s.alice, mo.0]).await;
    f.write_as(&mo.1, 0, DocEdit::replacing(0, 0, "@bob mo\n"))
        .await;
    f.write(1, DocEdit::replacing(12, 0, "\n@bob alice")).await;
    f.looked_at(2).await;
    f.close_to(&[c.s.alice, mo.0, c.s.bob]).await;
    f.write(2, DocEdit::replacing(0, 8, "")).await;
    f.looked_at(3).await;
    assert!(f.mentions(&f.bob).await.is_empty(), "not as Mo's");

    // The edits that would say it are gone.
    f.write(3, DocEdit::replacing(0, 0, "@cy ")).await;
    let stored = "SELECT count(*) FROM workspace_doc_texts WHERE number = 4";
    // The server before would look as well, and knows.
    f.c.srv.state().shutdown.cancel();
    f.c.restart().await;
    for gone in [
        "DELETE FROM doc_names",
        "DELETE FROM workspace_doc_edits WHERE number = 4",
    ] {
        sqlx::query(gone).execute(&f.c.pool).await.unwrap();
    }
    let kept = "UPDATE workspace_doc_texts SET number = 4, body = '@cy ' || body WHERE number = 3";
    sqlx::query(kept).execute(&f.c.pool).await.unwrap();
    let there: i64 = sqlx::query_scalar(stored)
        .fetch_one(&f.c.pool)
        .await
        .unwrap();
    assert_eq!(there, 1);
    f.close_to(&[f.c.s.alice, mo.0, f.cy.0, f.c.s.bob]).await;
    f.write(4, DocEdit::replacing(0, 0, "x ")).await;
    f.looked_at(5).await;
    for who in [&f.cy.1, &f.bob] {
        assert!(f.mentions(who).await.is_empty());
    }
    // One of those that were written down before that was so.
    let old = "INSERT INTO doc_mentions (id, doc_id, user_id, line) \
               VALUES (gen_random_uuid(), $1, $2, '@cy')";
    let old = sqlx::query(old).bind(f.doc.as_uuid());
    let old = old.bind(f.cy.0.as_uuid()).execute(&f.c.pool).await;
    assert_eq!(old.unwrap().rows_affected(), 1);
    assert!(f.mentions(&f.cy.1).await.is_empty());
}

/// Reading what's said of a page with much written since takes a while, and nobody waits for it.
/// Long enough to see that, and far from the 10 seconds a request may take, on a slow machine too.
#[sqlx::test(migrations = "./migrations")]
async fn finding_where_many_comments_stand_holds_nobody_up(pool: PgPool) {
    let f = Fx::new(pool, "hello").await;
    for sql in [
        "INSERT INTO workspace_doc_edits (doc_id, number, user_id, edit_id, edit) \
         SELECT $1, n, $2, gen_random_uuid(), '[{\"at\": 0, \"removed\": 1, \"text\": \"h\"}]' \
         FROM generate_series(1, 4000) n",
        "INSERT INTO workspace_doc_texts (doc_id, number, body, in_version, since) \
         SELECT $1, 4000, 'hello', 0, now() WHERE $2::uuid IS NOT NULL",
        "INSERT INTO doc_comments (id, doc_id, author_id, text, words, from_char, to_char, as_of) \
         SELECT gen_random_uuid(), $1, $2, 'Which?', 'llo', 2, 5, 0 FROM generate_series(1, 499)",
    ] {
        let sql = sqlx::query(sql).bind(f.doc.as_uuid());
        let sql = sql.bind(f.c.s.alice.as_uuid());
        sql.execute(&f.c.pool).await.unwrap();
    }
    // The server is on this thread as well: what it does there lets no tick through. A busy
    // machine may hold up one try, but work on this thread holds up every one.
    let mut tries = Vec::new();
    for _ in 0..3 {
        let (mut longest, mut last) = (Duration::ZERO, Instant::now());
        let began = last;
        let threads = f.threads(&f.bob);
        tokio::pin!(threads);
        let threads = loop {
            tokio::select! {
                threads = &mut threads => break threads,
                () = tokio::time::sleep(Duration::from_millis(5)) => {}
            }
            longest = longest.max(last.elapsed());
            last = Instant::now();
        };
        let took = began.elapsed();
        longest = longest.max(last.elapsed());
        println!("read in {took:?}, held up for {longest:?}");
        assert_eq!((threads.len(), threads[0].at), (499, at(2, 5)));
        if longest < took / 2 {
            return;
        }
        tries.push((took, longest));
    }
    panic!("held up each time (took, longest): {tries:?}");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_mention_in_a_comment_goes_with_it(pool: PgPool) {
    let f = Fx::new(pool, "@bob @cy").await;
    let c = &f.c;
    // One that's made with the page.
    assert_eq!(f.mentions(&f.bob).await.len(), 1);
    f.close_to(&[c.s.alice, c.s.bob]).await;
    let first = DocCommentId::new();
    let body = json!({ "id": first, "text": "@bob and @cy, look" });
    let r = f.say(&f.alice, body).await;
    let answer: NewDocCommentResponse = r.json().await.unwrap();
    let cant: Vec<UserId> = answer.cant_see.iter().map(|person| person.id).collect();
    assert_eq!(cant, [f.cy.0]);
    let bobs = f.mentions(&f.bob).await;
    assert_eq!((bobs.len(), bobs[0].thread), (2, Some(first)));
    assert!(f.mentions(&f.cy.1).await.is_empty());

    c.delete(&f.alice, &f.path(&format!("/{first}"))).await;
    assert_eq!(f.mentions(&f.bob).await.len(), 1);
    c.put_json(
        &f.bob,
        &format!("/v1/account/blocks/{}", c.s.alice),
        &json!({}),
    )
    .await;
    assert!(f.mentions(&f.bob).await.is_empty(), "blocked");
    let body = json!({ "id": DocCommentId::new(), "text": "@bob" });
    f.say(&f.alice, body).await;
    c.delete(&f.bob, &format!("/v1/account/blocks/{}", c.s.alice))
        .await;
    assert_eq!(f.mentions(&f.bob).await.len(), 1, "nor was he told of that");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_comment_is_found_past_more_edits_than_are_in_memory(pool: PgPool) {
    let mut f = Fx::new(pool, "Bring bread").await;
    f.about(&f.bob, (0, 6, 11), "Which one?").await;
    f.write(0, DocEdit::replacing(0, 0, "x")).await;
    let edits = format!("/v1/docs/{}/edits", f.doc);
    for on in 1..230 {
        let edit = DocEdit::replacing(0, 0, "x");
        let body = json!({ "id": DocEditId::new(), "on": on, "edit": edit });
        let r = f.c.post_json(&f.alice, &edits, &body).await;
        assert_eq!(r.status(), StatusCode::OK, "{:?}", r.text().await);
    }
    assert_eq!(f.threads(&f.cy.1).await[0].at, at(236, 241));
    // The version that's made takes it along, and the edits may go then.
    let sql = "UPDATE workspace_doc_texts SET changed_at = changed_at - interval '1 hour'";
    sqlx::query(sql).execute(&f.c.pool).await.unwrap();
    let taken = async || {
        let as_of = sqlx::query_scalar::<_, i64>("SELECT as_of FROM doc_comments");
        as_of.fetch_one(&f.c.pool).await.unwrap() == 230
    };
    assert!(comes_true(taken).await, "it's as of the newest edit");
    assert_eq!(f.threads(&f.cy.1).await[0].at, at(236, 241));
    f.c.restart().await;
    assert_eq!(f.threads(&f.cy.1).await[0].at, at(236, 241));
}

#[sqlx::test(migrations = "./migrations")]
async fn whats_said_about_a_page_has_a_limit(pool: PgPool) {
    let f = Fx::new(pool, "Plan").await;
    let full = async |count: i32, chars: i32| {
        let sql = "DELETE FROM doc_comments";
        sqlx::query(sql).execute(&f.c.pool).await.unwrap();
        sqlx::query(
            "INSERT INTO doc_comments (id, doc_id, author_id, text) \
             SELECT gen_random_uuid(), $1, $2, repeat('x', $4) FROM generate_series(1, $3)",
        )
        .bind(f.doc.as_uuid())
        .bind(f.c.s.bob.as_uuid())
        .bind(count)
        .bind(chars)
        .execute(&f.c.pool)
        .await
        .unwrap();
    };
    let say = async || {
        let body = json!({ "id": DocCommentId::new(), "text": "x" });
        f.say(&f.cy.1, body).await.status()
    };
    for (count, chars) in [(499, 1), (99, 2000)] {
        full(count, chars).await;
        assert_eq!(say().await, StatusCode::OK, "{count} of {chars}");
    }
    for (count, chars) in [(500, 1), (100, 2000)] {
        full(count, chars).await;
        assert_eq!(say().await, StatusCode::BAD_REQUEST, "{count} of {chars}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn what_was_said_about_a_deleted_page_is_gone_until_its_back(pool: PgPool) {
    let f = Fx::new(pool, "Plan, @bob").await;
    let c = &f.c;
    let first = f.about(&f.bob, (0, 0, 4), "Which one?").await;
    let body = json!({ "id": DocCommentId::new(), "text": "@bob @cy that", "thread": first });
    assert_eq!(f.say(&f.alice, body).await.status(), StatusCode::OK);
    let (said, bobs) = (f.threads(&f.bob).await, f.mentions(&f.bob).await);
    assert_eq!((said.len(), bobs.len()), (1, 2));

    let mut bob = c.gateway_with(&f.bob, &["docs.live.v1"]).await;
    let told = |frame| matches!(frame, ServerFrame::DocMentions).then_some(());
    assert_eq!(c.deleted(&f.alice, f.doc, 0).await, StatusCode::NO_CONTENT);
    next_matching(&mut bob, "doc.mentions", told).await;
    for token in [&f.alice, &f.bob] {
        let done = json!({ "done": true });
        let new = json!({ "id": DocCommentId::new(), "text": "x", "thread": first });
        let one = f.path(&format!("/{first}"));
        let answers = [
            c.get(token, &f.path("")).await,
            f.say(token, new).await,
            c.put_json(token, &format!("{one}/done"), &done).await,
            c.delete(token, &one).await,
            c.get(token, &format!("/v1/docs/{}/cant-see?names=cy", f.doc))
                .await,
        ];
        for r in answers {
            assert_eq!(r.status(), StatusCode::NOT_FOUND);
        }
    }
    assert!(f.mentions(&f.bob).await.is_empty());
    assert!(f.mentions(&f.cy.1).await.is_empty());

    assert_eq!(c.restored(&f.alice, f.doc).await, StatusCode::NO_CONTENT);
    next_matching(&mut bob, "doc.mentions", told).await;
    assert_eq!(f.threads(&f.bob).await, said);
    assert_eq!(f.mentions(&f.bob).await, bobs);
    assert_eq!(f.mentions(&f.cy.1).await.len(), 1);

    assert_eq!(c.deleted(&f.alice, f.doc, 0).await, StatusCode::NO_CONTENT);
    c.in_the_bin_for(31).await;
    let left = "SELECT (SELECT count(*) FROM doc_comments) + (SELECT count(*) FROM doc_mentions)";
    let left: i64 = sqlx::query_scalar(left).fetch_one(&c.pool).await.unwrap();
    assert_eq!(left, 0, "gone for good with the page");
}

#[sqlx::test(migrations = "./migrations")]
async fn who_loses_a_page_while_they_wait_says_nothing_about_it(pool: PgPool) {
    let f = Fx::new(pool, "Plan").await;
    let c = &f.c;
    let first = f.about(&f.bob, (0, 0, 4), "Which one?").await;
    for change in [
        "UPDATE workspace_docs SET seen_by_some = true WHERE id = $1",
        "UPDATE workspace_docs SET seen_by_some = false, deleted_at = now(), deleted_with = id \
         WHERE id = $1",
    ] {
        // Somebody closes the page, or deletes it, just as Bob writes.
        let mut tx = c.pool.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM workspace_docs WHERE id = $1 FOR UPDATE")
            .bind(f.doc.as_uuid())
            .execute(&mut *tx)
            .await
            .unwrap();
        let one = f.path(&format!("/{first}"));
        let (new, done) = (
            json!({ "id": DocCommentId::new(), "text": "x" }),
            json!({ "done": true }),
        );
        let done_path = format!("{one}/done");
        let closes = async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            sqlx::query(change)
                .bind(f.doc.as_uuid())
                .execute(&mut *tx)
                .await
                .unwrap();
            tx.commit().await.unwrap();
        };
        let (said, closed, deleted, ()) = tokio::join!(
            f.say(&f.bob, new),
            c.put_json(&f.bob, &done_path, &done),
            c.delete(&f.bob, &one),
            closes
        );
        for r in [said, closed, deleted] {
            assert_eq!(r.status(), StatusCode::NOT_FOUND, "{change}");
        }
        let now = "SELECT count(*), count(done_at) FROM doc_comments";
        let now: (i64, i64) = sqlx::query_as(now).fetch_one(&c.pool).await.unwrap();
        assert_eq!(now, (1, 0), "{change}");
        sqlx::query("UPDATE workspace_docs SET seen_by_some = false")
            .execute(&c.pool)
            .await
            .unwrap();
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn mentions_in_a_page_you_lost_dont_push_out_the_others(pool: PgPool) {
    let f = Fx::new(pool, "Plan").await;
    let c = &f.c;
    let other = c.page(&f.alice, f.ws, "Other", None).await;
    let many = "WITH said AS (INSERT INTO doc_comments (id, doc_id, author_id, text) \
                SELECT gen_random_uuid(), $1, $2, '@bob' FROM generate_series(1, $4) RETURNING id) \
                INSERT INTO doc_mentions (id, doc_id, user_id, comment_id, by_id, line, at) \
                SELECT gen_random_uuid(), $1, $3, id, $2, '@bob', \
                now() - make_interval(hours => $5) FROM said";
    for (doc, count, hours) in [(other, 1, 1), (f.doc, 200, 0)] {
        sqlx::query(many)
            .bind(doc.as_uuid())
            .bind(c.s.alice.as_uuid())
            .bind(c.s.bob.as_uuid())
            .bind(count)
            .bind(hours)
            .execute(&c.pool)
            .await
            .unwrap();
    }
    assert_eq!(f.mentions(&f.bob).await.len(), 200, "the newest");
    f.close_to(&[c.s.alice]).await;
    let left = f.mentions(&f.bob).await;
    assert_eq!((left.len(), left[0].doc_id), (1, other));
}

#[sqlx::test(migrations = "./migrations")]
async fn whats_said_is_read_as_often_as_its_size_allows(pool: PgPool) {
    let config = Config {
        // 8 MB.
        doc_catch_ups_per_user: (2, Duration::from_secs(60)),
        ..with_docs()
    };
    let f = Fx::on(Ctx::with_config(pool, config).await, "Plan").await;
    let c = &f.c;
    // 600 kB.
    sqlx::query(
        "INSERT INTO doc_comments (id, doc_id, author_id, text) \
         SELECT gen_random_uuid(), $1, $2, repeat('漢', 2000) FROM generate_series(1, 100)",
    )
    .bind(f.doc.as_uuid())
    .bind(c.s.bob.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    let mut read = 0;
    let limited = loop {
        let r = c.get(&f.bob, &f.path("")).await;
        if r.status() != StatusCode::OK {
            break r;
        }
        read += 1;
        assert!(read < 20, "it has an end");
    };
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(limited.headers().contains_key("retry-after"));
    assert!(read >= 5, "a few times is fine: {read}");
    assert_eq!(f.threads(&f.cy.1).await.len(), 100, "nobody else waits");

    // Each name that's asked about counts.
    let names: Vec<String> = (0..50).map(|n| format!("nobody{n}")).collect();
    let path = format!("/v1/docs/{}/cant-see?names={}", f.doc, names.join(","));
    let mut asked = 0;
    while c.get(&f.cy.1, &path).await.status() == StatusCode::OK {
        asked += 1;
        assert!(asked < 20, "it has an end");
    }
    assert!(asked >= 5, "a few times is fine: {asked}");
}

#[sqlx::test(migrations = "./migrations")]
async fn whats_said_can_be_read_when_the_edits_since_are_gone(pool: PgPool) {
    let mut f = Fx::new(pool, "Bring bread").await;
    f.about(&f.bob, (0, 6, 11), "Which one?").await;
    f.write(0, DocEdit::replacing(0, 0, "x")).await;
    let stored = async || {
        let stored = sqlx::query_scalar::<_, i64>("SELECT max(number) FROM workspace_doc_texts");
        stored.fetch_optional(&f.c.pool).await.unwrap_or_default() == Some(1)
    };
    assert!(comes_true(stored).await);
    sqlx::query("DELETE FROM workspace_doc_edits")
        .execute(&f.c.pool)
        .await
        .unwrap();
    f.c.restart().await;
    let thread = f.threads(&f.cy.1).await.remove(0);
    assert_eq!((thread.at, thread.comments.len()), (None, 1));
}

#[sqlx::test(migrations = "./migrations")]
async fn the_log_says_whose_comment_somebody_else_deleted_and_never_what_it_said(pool: PgPool) {
    let f = Fx::new(pool, "Plan").await;
    let c = &f.c;
    let path = format!("/v1/workspaces/{}/audit?action=doc_comment_deleted", f.ws);
    let log = async || {
        let said = c.get(&f.alice, &path).await.text().await.unwrap();
        assert!(!said.contains("hush"), "{said}");
        let log: AuditLogResponse = serde_json::from_str(&said).unwrap();
        let id = |user: Option<UserDto>| user.unwrap().id;
        let entry = |e: AuditEntryDto| (id(e.actor), id(e.target), e.detail);
        log.entries.into_iter().map(entry).collect::<Vec<_>>()
    };
    let say = async |token: &str, thread: Option<DocCommentId>| {
        let id = DocCommentId::new();
        let body = json!({ "id": id, "text": "hush", "thread": thread });
        assert_eq!(f.say(token, body).await.status(), StatusCode::OK);
        id
    };
    let delete = async |token: &str, comment: DocCommentId| {
        let r = c.delete(token, &f.path(&format!("/{comment}"))).await;
        r.status()
    };
    // Your own says nothing, whoever you are.
    for token in [&f.bob, &f.alice] {
        let own = say(token, None).await;
        assert_eq!(delete(token, own).await, StatusCode::NO_CONTENT);
    }
    // Nor does what's refused, or gone already.
    let bobs = say(&f.bob, None).await;
    assert_eq!(delete(&f.cy.1, bobs).await, StatusCode::FORBIDDEN);
    assert_eq!(log().await, []);
    assert_eq!(delete(&f.alice, bobs).await, StatusCode::NO_CONTENT);
    assert_eq!(delete(&f.alice, bobs).await, StatusCode::NOT_FOUND);
    let of_bob = (c.s.alice, c.s.bob, "Plan".to_owned());
    assert_eq!(log().await, std::slice::from_ref(&of_bob));

    // The answers that go with a first comment are others' too, but for one's own.
    let first = say(&f.alice, None).await;
    for token in [&f.cy.1, &f.alice, &f.bob] {
        say(token, Some(first)).await;
    }
    assert_eq!(delete(&f.alice, first).await, StatusCode::NO_CONTENT);
    let of_cy = (c.s.alice, f.cy.0, "Plan".to_owned());
    assert_eq!(log().await, [of_bob.clone(), of_cy, of_bob]);

    // Someone whose account is gone has no name to say.
    let left = say(&f.bob, None).await;
    sqlx::query("UPDATE doc_comments SET author_id = NULL")
        .execute(&c.pool)
        .await
        .unwrap();
    assert_eq!(delete(&f.alice, left).await, StatusCode::NO_CONTENT);
    let last: AuditLogResponse = c.get(&f.alice, &path).await.json().await.unwrap();
    assert_eq!((last.entries.len(), &last.entries[0].target), (4, &None));
}

impl Fx {
    /// How often each of those at `all` was told until now that their mentions are others. Nothing
    /// they're told may name a doc.
    async fn told<const N: usize>(&self, all: [&mut Ws; N]) -> [usize; N] {
        // Everything before this came before it.
        let marker = format!("marker {}", ClientMessageId::new());
        let body = json!({ "client_message_id": ClientMessageId::new(), "body": marker });
        let r = self.c.post(&self.alice, self.c.s.a_general, body).await;
        assert!(r.status().is_success(), "{:?}", r.text().await);
        let mut told = [0; N];
        for (ws, told) in all.into_iter().zip(&mut told) {
            loop {
                let frame = tokio::time::timeout(Duration::from_secs(5), ws.next()).await;
                let Message::Text(text) = frame.unwrap().unwrap().unwrap() else {
                    continue;
                };
                if text.contains(&marker) {
                    break;
                }
                assert!(!text.contains(&self.doc.to_string()), "{text}");
                assert!(!text.contains("Plan") && !text.contains("Raids"), "{text}");
                *told += usize::from(text.as_str() == r#"{"t":"doc.mentions"}"#);
            }
        }
        told
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn who_loses_a_page_that_mentions_them_or_sees_it_again_is_told_and_nobody_else(
    pool: PgPool,
) {
    let f = Fx::new(pool, "@bob @cy").await;
    let c = &f.c;
    // Twice, and told once.
    let body = json!({ "id": DocCommentId::new(), "text": "@bob too" });
    assert_eq!(f.say(&f.alice, body).await.status(), StatusCode::OK);
    let (_, dans) = c.joined("dan", f.ws, "member").await;
    let live = ["docs.live.v1"];
    let mut bob = c.gateway_with(&f.bob, &live).await;
    let mut cy = c.gateway_with(&f.cy.1, &live).await;
    let mut dan = c.gateway_with(&dans, &live).await;
    let mut now = async |bobs: (usize, usize), cys: (usize, usize), after: &str| {
        let told = f.told([&mut bob, &mut cy, &mut dan]).await;
        let listed = [f.mentions(&f.bob).await, f.mentions(&f.cy.1).await].map(|m| m.len());
        assert_eq!((told[0], listed[0]), bobs, "Bob: {after}");
        assert_eq!((told[1], listed[1]), cys, "Cy: {after}");
        assert_eq!(told[2], 0, "Dan, who's in none: {after}");
    };
    let (alice, bobs, cys) = (c.s.alice, c.s.bob, f.cy.0);
    now((0, 2), (0, 1), "nothing").await;
    f.close_to(&[alice, cys]).await;
    now((1, 0), (0, 1), "closed to Bob").await;
    f.close_to(&[alice]).await;
    now((0, 0), (1, 0), "closed to Cy too").await;

    // Whatever happens to it now is nothing to either of them.
    let raids = c.folder(&f.alice, f.ws, "Raids", None).await;
    let done = StatusCode::NO_CONTENT;
    assert_eq!(c.moved(&f.alice, f.doc, Some(raids)).await, done);
    assert_eq!(c.deleted(&f.alice, f.doc, 0).await, done);
    assert_eq!(c.restored(&f.alice, f.doc).await, done);
    now((0, 0), (0, 0), "moved, deleted and restored unseen").await;
    f.close_to(&[alice, bobs, cys]).await;
    now((1, 2), (1, 1), "open to both again").await;

    // What it stands in counts as much.
    let raids_to = async |people: &[UserId], from: i32| {
        let body = json!({ "everyone": false, "people": people, "from": from });
        let path = format!("/v1/docs/{raids}/access");
        let r = c.put_json(&f.alice, &path, &body).await;
        assert_eq!(r.status(), StatusCode::OK, "{:?}", r.text().await);
    };
    raids_to(&[alice, cys], 1).await;
    now((1, 0), (0, 1), "its folder closed to Bob").await;
    assert_eq!(c.moved(&f.alice, f.doc, None).await, done);
    now((1, 2), (0, 1), "moved out of there").await;
    assert_eq!(c.moved(&f.alice, f.doc, Some(raids)).await, done);
    now((1, 0), (0, 1), "and back").await;
    assert_eq!(c.deleted(&f.alice, raids, 1).await, done);
    now((0, 0), (1, 0), "deleted with its folder").await;
    assert_eq!(c.restored(&f.alice, raids).await, done);
    now((0, 0), (1, 1), "restored with it").await;

    // Nobody needs to be told of what they're done with.
    let mention = f.mentions(&f.cy.1).await.remove(0).id;
    let path = format!("/v1/account/doc-mentions/{mention}");
    let r = c.put_json(&f.cy.1, &path, &json!({ "done": true })).await;
    assert_eq!(r.status(), done);
    now((0, 0), (1, 1), "Cy is done with it").await;
    raids_to(&[alice], 2).await;
    now((0, 0), (0, 0), "the folder closed to Cy").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_mention_by_someone_blocked_says_nothing_when_the_page_goes(pool: PgPool) {
    let f = Fx::new(pool, "@bob").await;
    let path = format!("/v1/account/blocks/{}", f.c.s.alice);
    f.c.put_json(&f.bob, &path, &json!({})).await;
    let mut bob = f.c.gateway_with(&f.bob, &["docs.live.v1"]).await;
    f.close_to(&[f.c.s.alice]).await;
    assert_eq!(f.told([&mut bob]).await, [0]);
}

#[sqlx::test(migrations = "./migrations")]
async fn who_makes_a_word_a_name_is_who_names_somebody(pool: PgPool) {
    let f = Fx::new(pool, "Plan").await;
    let c = &f.c;
    let mo = c.joined("mo", f.ws, "admin").await;
    let block = format!("/v1/account/blocks/{}", c.s.alice);
    c.put_json(&f.bob, &block, &json!({})).await;
    // Mo only wrote a word. Alice, whom Bob blocked, made it his name.
    f.write_as(&mo.1, 0, DocEdit::replacing(4, 0, "\nbob"))
        .await;
    f.write(1, DocEdit::replacing(5, 0, "@")).await;
    f.looked_at(2).await;
    assert!(f.mentions(&f.bob).await.is_empty(), "blocked");
    // And one that had been there for long.
    f.write(2, DocEdit::replacing(0, 0, "cy ")).await;
    f.looked_at(3).await;
    f.write_as(&mo.1, 3, DocEdit::replacing(0, 0, "@")).await;
    f.looked_at(4).await;
    let cys = f.mentions(&f.cy.1).await;
    assert_eq!(cys.len(), 1);
    assert_eq!(cys[0].by.as_ref().unwrap().id, mo.0);
    // So does somebody who takes away what stood between.
    let di = c.joined("di", f.ws, "admin").await;
    f.write_as(&mo.1, 4, DocEdit::replacing(0, 0, "@ di "))
        .await;
    f.looked_at(5).await;
    f.write(5, DocEdit::replacing(1, 1, "")).await;
    f.looked_at(6).await;
    let dis = f.mentions(&di.1).await;
    assert_eq!(dis.len(), 1);
    assert_eq!(dis[0].by.as_ref().unwrap().id, c.s.alice);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_name_is_looked_for_everywhere_in_the_page(pool: PgPool) {
    let f = Fx::new(pool, "Plan").await;
    let c = &f.c;
    let (mo, di) = (
        c.joined("mo", f.ws, "admin").await,
        c.joined("di", f.ws, "admin").await,
    );
    let block = format!("/v1/account/blocks/{}", c.s.alice);
    c.put_json(&mo.1, &block, &json!({})).await;
    f.write_as(&mo.1, 0, DocEdit::replacing(0, 4, "@mo I do it\n"))
        .await;
    f.write(1, DocEdit::replacing(12, 0, "@mo no\n")).await;
    f.looked_at(2).await;
    assert!(f.mentions(&mo.1).await.is_empty(), "their own, and blocked");
    f.write_as(&di.1, 2, DocEdit::replacing(19, 0, "Bread: @mo"))
        .await;
    f.looked_at(3).await;
    let mos = f.mentions(&mo.1).await;
    assert_eq!(mos.len(), 1);
    assert_eq!(mos[0].line, "Bread: @mo");
    assert_eq!(mos[0].by.as_ref().unwrap().id, di.0);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_word_cut_to_a_name_is_nobodys_unless_one_person_did_it(pool: PgPool) {
    let f = Fx::new(pool, "Plan").await;
    let c = &f.c;
    let mo = c.joined("mo", f.ws, "admin").await;
    let block = format!("/v1/account/blocks/{}", c.s.alice);
    c.put_json(&f.bob, &block, &json!({})).await;
    // Alice, whom Bob blocked, cuts another's word down to his name.
    f.write_as(&mo.1, 0, DocEdit::replacing(4, 0, "\n@bobby"))
        .await;
    f.write(1, DocEdit::replacing(9, 2, "")).await;
    f.looked_at(2).await;
    assert!(f.mentions(&f.bob).await.is_empty(), "blocked, or not known");
    // Mo does so with their own.
    f.write_as(&mo.1, 2, DocEdit::replacing(9, 0, "\n@cyx"))
        .await;
    f.write_as(&mo.1, 3, DocEdit::replacing(13, 1, "")).await;
    f.looked_at(4).await;
    let cys = f.mentions(&f.cy.1).await;
    assert_eq!(cys.len(), 1);
    assert_eq!(cys[0].by.as_ref().unwrap().id, mo.0);
}
