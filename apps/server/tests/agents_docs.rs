//! What agents change in pages (`agents.write.v1`, docs/plans/2026-12-29-agents-server.md, "Changing
//! a page"): only where they were let in to write and their owner may, never over somebody's words
//! unseen, and always as themselves.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/agents.rs"]
mod agent_support;
#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;
#[path = "support/tree.rs"]
mod tree;

use std::collections::HashMap;
use std::time::Duration;

use agent_support::{Agents, Linked, config, ok, refused};
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, comes_true};
use uuid::Uuid;
use yapp_domain::{DocEdit, DocEditId, DocId, MAX_DOC_VERSIONS_A_DAY, UserId};
use yapp_protocol::agents::{AgentDocResponse, ChangedDocResponse, MadeAgentResponse};
use yapp_protocol::docs::{DocDto, DocVersionsResponse};
use yapp_protocol::docs_live::{DocEditedDto, DocEditsResponse, OpenDocResponse};
use yapp_protocol::http::{AuditAction, AuditLogResponse, ErrorBody, ErrorCode};
use yapp_protocol::making::{LinkCodeDto, TradeCodeResponse};
use yapp_server::app::Config;
use yapp_server::apps::limits::Budget;
use yapp_server::testing::server_pool_of;
use yapp_server::two_factor::totp;

impl Agents {
    /// A page that says `text`, made by Alice.
    async fn plan(&self, text: &str) -> DocId {
        let doc = self.c.page(&self.alice, self.ws(), "Plan", None).await;
        self.types(&self.alice, doc, &DocEdit::between("In Plan", text))
            .await;
        doc
    }

    async fn change_as(&self, agent: &Linked, doc: DocId, id: DocEditId, all: Value) -> Response {
        let body = json!({ "request_id": id, "changes": all });
        let path = format!("/v1/bot/docs/{doc}/edits");
        self.c.post_json(&agent.token, &path, &body).await
    }

    async fn change(&self, agent: &Linked, doc: DocId, all: Value) -> Response {
        self.change_as(agent, doc, DocEditId::new(), all).await
    }

    async fn changed(&self, agent: &Linked, doc: DocId, all: Value) -> u64 {
        let done: ChangedDocResponse = ok(self.change(agent, doc, all).await).await;
        done.number
    }

    async fn open(&self, token: &str, doc: DocId, have: Option<u64>) -> OpenDocResponse {
        let path = format!("/v1/docs/{doc}/open");
        let body = json!({ "have": have });
        ok(self.c.put_json(token, &path, &body).await).await
    }

    async fn types_on(
        &self,
        token: &str,
        doc: DocId,
        on: u64,
        edit: &DocEdit,
    ) -> Vec<DocEditedDto> {
        let body = json!({ "id": DocEditId::new(), "on": on, "edit": edit });
        let path = format!("/v1/docs/{doc}/edits");
        let r: DocEditsResponse = ok(self.c.post_json(token, &path, &body).await).await;
        r.edits
    }

    /// Someone opens `doc` and types.
    async fn types(&self, token: &str, doc: DocId, edit: &DocEdit) {
        let on = self.open(token, doc, None).await.number;
        self.types_on(token, doc, on, edit).await;
    }

    async fn text(&self, doc: DocId) -> String {
        let r = self.c.get(&self.alice, &format!("/v1/docs/{doc}")).await;
        ok::<DocDto>(r).await.text
    }

    async fn versions(&self, doc: DocId) -> DocVersionsResponse {
        let path = format!("/v1/docs/{doc}/versions");
        ok(self.c.get(&self.alice, &path).await).await
    }

    async fn version_text(&self, doc: DocId, version: u32) -> String {
        let path = format!("/v1/docs/{doc}/versions/{version}");
        ok::<DocDto>(self.c.get(&self.alice, &path).await)
            .await
            .text
    }

    /// As if what was typed so far had been an hour ago.
    async fn writing_paused(&self) {
        for sql in [
            "UPDATE workspace_doc_versions SET changed_at = changed_at - interval '1 hour'",
            "UPDATE workspace_doc_texts SET since = since - interval '1 hour', \
             changed_at = changed_at - interval '1 hour'",
            "UPDATE workspace_doc_edits SET at = at - interval '1 hour'",
        ] {
            sqlx::query(sql).execute(&self.c.pool).await.unwrap();
        }
    }

    /// What `agent` is told of `doc`: that it may change it.
    async fn told_it_may(&self, agent: &Linked, doc: DocId) -> bool {
        let path = format!("/v1/bot/docs/{doc}");
        let page: AgentDocResponse = ok(self.c.get(&agent.token, &path).await).await;
        page.doc.may_change
    }
}

/// A server that looks after its pages all the time.
fn looks_often() -> Config {
    Config {
        doc_upkeep_every: Duration::from_millis(50),
        ..config()
    }
}

fn append(text: &str) -> Value {
    json!([{ "append": { "text": text } }])
}

fn replace(old: &str, new: &str) -> Value {
    json!([{ "replace": { "old": old, "new": new } }])
}

fn take(task: &str) -> Value {
    json!([{ "take": { "task": task } }])
}

async fn error(r: Response) -> (StatusCode, ErrorCode, String, Vec<String>) {
    let status = r.status();
    let e = r.json::<ErrorBody>().await.unwrap().error;
    (status, e.code, e.message, e.near)
}

fn name(agent: &Linked) -> &str {
    &agent.dto.bot.username
}

/// Someone at a computer: what their page says, up to which edit.
struct Desk<'a> {
    a: &'a Agents,
    token: &'a str,
    doc: DocId,
    number: u64,
    text: String,
}

impl<'a> Desk<'a> {
    async fn at(a: &'a Agents, token: &'a str, doc: DocId) -> Desk<'a> {
        let now = a.open(token, doc, None).await;
        let (number, text) = (now.number, now.text.unwrap());
        Desk {
            a,
            token,
            doc,
            number,
            text,
        }
    }

    fn hear(&mut self, edits: Vec<DocEditedDto>) {
        for edit in edits {
            assert_eq!(edit.number, self.number + 1, "none is missing");
            self.text = edit.edit.apply(&self.text).unwrap();
            self.number = edit.number;
        }
    }

    /// Type `more` at the end of the line that begins with `line`, on what this page says.
    async fn types(&mut self, line: &str, more: &str) {
        let from = self.text.find(line).unwrap();
        let end = self.text[from..].find('\n').unwrap() + from;
        let at = self.text[..end].chars().count();
        let edit = DocEdit::replacing(at, 0, more);
        let edits = self.a.types_on(self.token, self.doc, self.number, &edit);
        let edits = edits.await;
        self.hear(edits);
    }

    async fn catches_up(&mut self) {
        let path = format!("/v1/docs/{}/edits?after={}", self.doc, self.number);
        let missed = self.a.c.get(self.token, &path).await;
        let missed: DocEditsResponse = ok(missed).await;
        self.hear(missed.edits);
    }
}

/// How an agent fared: its changes that were made, and how many tasks somebody else had.
#[derive(Default)]
struct Fared {
    took: Vec<usize>,
    taken: usize,
    first_words: bool,
}

const TASKS: usize = 10;

/// An agent works on the page as fast as it can: it wants the first line and every task, in the
/// same order as the other, ticks off what it gets and writes what it did.
async fn works(a: &Agents, agent: &Linked, doc: DocId) -> Fared {
    let mut fared = Fared::default();
    let me = name(agent);
    let first = a.change(
        agent,
        doc,
        replace("Status: draft", &format!("Status: {me}")),
    );
    match first.await {
        r if r.status() == StatusCode::OK => fared.first_words = true,
        r => {
            let (status, code, _, near) = error(r).await;
            let told = (status, code);
            assert_eq!(told, (StatusCode::CONFLICT, ErrorCode::WordsChanged));
            assert!(near[0].starts_with("Status: "), "{near:?}");
        }
    }
    for n in 0..TASKS {
        let task = format!("Step {n} of it");
        let r = a.change(agent, doc, take(&task)).await;
        if r.status() != StatusCode::OK {
            // Whoever has it may be done with it by now: then no open task says this.
            let (status, code, ..) = error(r).await;
            assert_eq!(status, StatusCode::CONFLICT);
            assert!(matches!(
                code,
                ErrorCode::TaskTaken | ErrorCode::WordsChanged
            ));
            fared.taken += 1;
            continue;
        }
        fared.took.push(n);
        let done = json!([
            { "tick": { "task": task, "proof": format!("test_{n}") } },
            { "append": { "text": format!("{me} did {n}") } },
        ]);
        a.changed(agent, doc, done).await;
    }
    fared
}

/// Two people type and two agents write in one page at the same time, each on what they last saw:
/// every word of everybody is there once, nobody's was overwritten, and each page ends the same.
#[sqlx::test]
async fn two_agents_and_two_people_write_in_one_page_at_once(pool: PgPool) {
    let mut a = Agents::new(pool).await;
    let tasks: String = (0..TASKS)
        .map(|n| format!("- [ ] Step {n} of it\n"))
        .collect();
    let start = format!("Status: draft\nAlice:\nBob:\n{tasks}End\n");
    let doc = a.plan(&start).await;
    let atlas = a.linked(&a.bob, "Atlas").await;
    let forge = a.linked(&a.alice, "Forge").await;
    a.let_in_to_write(&a.bob, &atlas, doc).await;
    a.let_in_to_write(&a.alice, &forge, doc).await;

    const LETTERS: usize = 40;
    let types = async |token, line: &str, mark: &str| {
        let mut desk = Desk::at(&a, token, doc).await;
        for n in 0..LETTERS {
            // One hears of the others now and then, the other only with an answer.
            if mark == "é" && n % 7 == 0 {
                desk.catches_up().await;
            }
            desk.types(line, &format!(" {mark}{n}")).await;
        }
        desk
    };
    let (mut alice, mut bob, atlas_did, forge_did) = tokio::join!(
        types(&a.alice, "Alice:", "a"),
        types(&a.bob, "Bob:", "é"),
        works(&a, &atlas, doc),
        works(&a, &forge, doc),
    );
    alice.catches_up().await;
    bob.catches_up().await;
    let text = a.text(doc).await;
    assert_eq!(alice.text, text);
    assert_eq!(bob.text, text);

    let all = |mark: &str| {
        (0..LETTERS)
            .map(|n| format!(" {mark}{n}"))
            .collect::<String>()
    };
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[1], format!("Alice:{}", all("a")));
    assert_eq!(lines[2], format!("Bob:{}", all("é")));
    // One of them got the first line.
    assert_ne!(atlas_did.first_words, forge_did.first_words);
    let first = if atlas_did.first_words {
        &atlas
    } else {
        &forge
    };
    assert_eq!(lines[0], format!("Status: {}", name(first)));
    // Each task has one name behind it, of whoever was told that they have it.
    let mut whose = HashMap::new();
    for (agent, did) in [(&atlas, &atlas_did), (&forge, &forge_did)] {
        assert_eq!(did.took.len() + did.taken, TASKS);
        for n in &did.took {
            assert!(whose.insert(*n, name(agent)).is_none(), "two have {n}");
        }
    }
    assert_eq!(whose.len(), TASKS);
    for (n, who) in &whose {
        let line = format!("- [x] Step {n} of it @{who} (test_{n})");
        assert_eq!(lines[3 + n], line);
        let did = format!("{who} did {n}");
        assert_eq!(lines.iter().filter(|l| **l == did).count(), 1);
    }
    assert_eq!(lines[3 + TASKS], "End");
    assert_eq!(lines.len(), 4 + 2 * TASKS, "and nothing else: {text}");

    // From the database it's the same, and so is making every edit anew.
    a.c.restart().await;
    assert_eq!(a.text(doc).await, text);
    a.open(&a.alice, doc, None).await;
    let path = format!("/v1/docs/{doc}/edits?after=1");
    let edits: DocEditsResponse = ok(a.c.get(&a.alice, &path).await).await;
    let anew = edits
        .edits
        .iter()
        .fold(start, |text, edit| edit.edit.apply(&text).unwrap());
    assert_eq!(anew, text);
    let by = |who: UserId| {
        edits
            .edits
            .iter()
            .filter(|e| e.user_id == Some(who))
            .count()
    };
    let writes = |did: &Fared| usize::from(did.first_words) + 2 * did.took.len();
    assert_eq!(by(a.c.s.alice), LETTERS);
    assert_eq!(by(a.c.s.bob), LETTERS);
    assert_eq!(by(atlas.bot()), writes(&atlas_did));
    assert_eq!(by(forge.bot()), writes(&forge_did));
}

/// What somebody types in a page that the agent read before stays, also in the same line; and if
/// it's in the very words, the agent hears that they aren't there any more.
#[sqlx::test]
async fn a_change_joins_what_somebody_types(pool: PgPool) {
    let a = Agents::new(pool).await;
    let doc = a.plan("Bring the map and a rope").await;
    let agent = a.linked(&a.bob, "Atlas").await;
    a.let_in_to_write(&a.bob, &agent, doc).await;
    let mut alice = Desk::at(&a, &a.alice, doc).await;

    a.types(&a.bob, doc, &DocEdit::replacing(0, 0, "Do ")).await;
    a.changed(&agent, doc, replace("a rope", "two ropes")).await;
    assert_eq!(a.text(doc).await, "Do Bring the map and two ropes");
    // Alice hadn't seen either.
    let edit = DocEdit::replacing(9, 0, " big");
    let edits = a.types_on(&a.alice, doc, alice.number, &edit).await;
    alice.hear(edits);
    assert_eq!(a.text(doc).await, "Do Bring the big map and two ropes");
    assert_eq!(alice.text, a.text(doc).await);

    let r = a.change(&agent, doc, replace("the map", "a map")).await;
    let (status, code, message, near) = error(r).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(code, ErrorCode::WordsChanged);
    assert!(message.contains("not any more"), "{message}");
    assert_eq!(near, ["Do Bring the big map and two ropes"]);
}

#[sqlx::test]
async fn words_that_stand_twice_change_nothing(pool: PgPool) {
    let a = Agents::new(pool).await;
    let doc = a.plan("one\ntwo\none").await;
    let agent = a.linked(&a.bob, "Atlas").await;
    a.let_in_to_write(&a.bob, &agent, doc).await;
    let r = a.change(&agent, doc, replace("one", "three")).await;
    let (status, code, message, _) = error(r).await;
    assert_eq!(
        (status, code),
        (StatusCode::CONFLICT, ErrorCode::WordsChanged)
    );
    assert!(message.contains("more than once"), "{message}");
    // One that can't be made undoes those before it.
    let both = json!([
        { "append": { "text": "four" } },
        { "replace": { "old": "five", "new": "six" } },
    ]);
    let r = a.change(&agent, doc, both).await;
    let (_, code, message, _) = error(r).await;
    assert_eq!(code, ErrorCode::WordsChanged);
    assert!(message.starts_with("change 2: "), "{message}");
    // Nor any that's not one.
    for bad in [
        json!([]),
        replace(" ", "x"),
        json!([{ "delete": {} }]),
        json!([{ "append": { "text": "x" }, "take": { "task": "y" } }]),
        json!(vec![append("x")[0].clone(); 21]),
        append(&"x".repeat(20 * 1024 + 1)),
    ] {
        let r = a.change(&agent, doc, bad).await;
        refused(r, StatusCode::BAD_REQUEST, "invalid_request").await;
    }
    let before = a.open(&a.alice, doc, None).await;
    assert_eq!(before.text.as_deref(), Some("one\ntwo\none"));
    // Nothing to change is no edit.
    let number = a.changed(&agent, doc, replace("two", "two")).await;
    assert_eq!(number, before.number);
}

/// An answer that got lost: the same request does it once, also when its words are gone by then.
#[sqlx::test]
async fn a_request_sent_again_is_done_once(pool: PgPool) {
    let a = Agents::new(pool).await;
    let doc = a.plan("one two").await;
    let (atlas, forge) = (
        a.linked(&a.bob, "Atlas").await,
        a.linked(&a.bob, "Forge").await,
    );
    for agent in [&atlas, &forge] {
        a.let_in_to_write(&a.bob, agent, doc).await;
    }
    let id = DocEditId::new();
    let change = replace("one", "1");
    let (first, second) = tokio::join!(
        a.change_as(&atlas, doc, id, change.clone()),
        a.change_as(&atlas, doc, id, change.clone()),
    );
    let first: ChangedDocResponse = ok(first).await;
    assert_eq!(ok::<ChangedDocResponse>(second).await, first);
    a.changed(&atlas, doc, append("more")).await;
    let again = a.change_as(&atlas, doc, id, change.clone()).await;
    assert_eq!(ok::<ChangedDocResponse>(again).await, first);
    assert_eq!(a.text(doc).await, "1 two\nmore");
    // Nobody else gets it as theirs.
    let r = a.change_as(&forge, doc, id, change.clone()).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    // Nor does it itself, once it may not write there.
    ok::<Value>(a.place_to(&a.bob, &atlas, doc, "read").await).await;
    let r = a.change_as(&atlas, doc, id, change).await;
    refused(r, StatusCode::FORBIDDEN, "forbidden").await;
}

#[sqlx::test]
async fn one_task_goes_to_one_agent(pool: PgPool) {
    let a = Agents::new(pool).await;
    let doc = a.plan("- [ ] Write the tests\n- [ ] Colours @bob").await;
    let (atlas, forge) = (
        a.linked(&a.bob, "Atlas").await,
        a.linked(&a.alice, "Forge").await,
    );
    a.let_in_to_write(&a.bob, &atlas, doc).await;
    a.let_in_to_write(&a.alice, &forge, doc).await;
    let (one, other) = tokio::join!(
        a.change(&atlas, doc, take("Write the tests")),
        a.change(&forge, doc, take("Write the tests")),
    );
    let (has, late, hasnt) = match one.status() {
        StatusCode::OK => (&atlas, other, &forge),
        _ => (&forge, one, &atlas),
    };
    let (status, code, message, _) = error(late).await;
    assert_eq!((status, code), (StatusCode::CONFLICT, ErrorCode::TaskTaken));
    assert!(
        message.contains(&format!("@{} has", name(has))),
        "{message}"
    );
    let tick = json!([{ "tick": { "task": "Write the tests" } }]);
    let r = a.change(hasnt, doc, tick.clone()).await;
    refused(r, StatusCode::CONFLICT, "task_taken").await;
    refused(
        a.change(has, doc, take("Colours")).await,
        StatusCode::CONFLICT,
        "task_taken",
    )
    .await;
    a.changed(has, doc, tick).await;
    let now = format!("- [x] Write the tests @{}\n- [ ] Colours @bob", name(has));
    assert_eq!(a.text(doc).await, now);
}

/// What somebody typed is a version of its own before an agent changes it, and that names who
/// wrote what.
#[sqlx::test]
async fn a_version_is_kept_before_its_first_change(pool: PgPool) {
    let a = Agents::new(pool).await;
    let doc = a.plan("Written by Alice").await;
    let agent = a.linked(&a.bob, "Atlas").await;
    a.let_in_to_write(&a.bob, &agent, doc).await;
    let before = a.versions(doc).await;
    assert!(before.changed_since, "in no version yet");
    a.changed(&agent, doc, replace("Alice", "Atlas")).await;
    a.changed(&agent, doc, append("and more")).await;
    let kept = a.versions(doc).await;
    assert_eq!(kept.versions.len(), before.versions.len() + 1);
    let newest = &kept.versions[0];
    assert_eq!(newest.changed_by.as_ref().unwrap().id, a.c.s.alice);
    assert_eq!(
        a.version_text(doc, newest.version).await,
        "Written by Alice"
    );
    // Once somebody typed after it, there's one more before it goes on.
    a.types(&a.bob, doc, &DocEdit::replacing(0, 0, "Not "))
        .await;
    a.changed(&agent, doc, append("and on")).await;
    let kept = a.versions(doc).await;
    assert_eq!(kept.versions.len(), before.versions.len() + 2);
    let newest = &kept.versions[0];
    let text = a.version_text(doc, newest.version).await;
    assert_eq!(text, "Not Written by Atlas\nand more");
}

/// Somebody saves a page every few minutes after an agent changed it, more often than versions are
/// kept: the one from before the agent is there, for a week. Then it's one like the others.
#[sqlx::test]
async fn the_version_before_an_agents_first_change_survives(pool: PgPool) {
    let a = Agents::new(pool).await;
    let agent = a.linked(&a.bob, "Atlas").await;
    for (days_ago, stays) in [(6, true), (8, false)] {
        let doc = a.plan("The first plan").await;
        a.let_in_to_write(&a.bob, &agent, doc).await;
        a.changed(&agent, doc, append("and more")).await;
        let older = "UPDATE workspace_doc_versions \
                     SET before_agent_at = before_agent_at - make_interval(days => $1)";
        let older = sqlx::query(older).bind(days_ago);
        older.execute(&a.c.pool).await.unwrap();
        for n in 0..MAX_DOC_VERSIONS_A_DAY + 10 {
            let path = format!("/v1/docs/{doc}");
            let now: DocDto = ok(a.c.get(&a.alice, &path).await).await;
            let body = json!({
                "title": "Plan", "text": format!("Her own {n}"),
                "version": now.summary.version, "number": now.number,
            });
            let _: Value = ok(a.c.put_json(&a.alice, &path, &body).await).await;
            let older = "UPDATE workspace_doc_versions \
                         SET changed_at = changed_at - interval '6 minutes'";
            sqlx::query(older).execute(&a.c.pool).await.unwrap();
        }
        let mut there = false;
        for version in a.versions(doc).await.versions {
            there |= a.version_text(doc, version.version).await == "The first plan";
        }
        assert_eq!(there, stays, "{days_ago} days ago");
    }
}

#[sqlx::test]
async fn history_names_the_agent(pool: PgPool) {
    let a = Agents::with(pool, looks_often()).await;
    let doc = a.plan("Plan").await;
    let agent = a.linked(&a.bob, "Atlas").await;
    a.let_in_to_write(&a.bob, &agent, doc).await;
    assert_eq!(
        a.log(AuditAction::AgentLetIn).await,
        ["Atlas (may write): Plan"]
    );
    a.changed(&agent, doc, append("by me")).await;
    // Somebody else's version ends what it wrote.
    let now: DocDto = ok(a.c.get(&a.alice, &format!("/v1/docs/{doc}")).await).await;
    assert_eq!(now.summary.changed_by.as_ref().unwrap().id, agent.bot());
    assert!(now.summary.changed_by.as_ref().unwrap().bot);
    let edits = format!("/v1/docs/{doc}/edits?after=1");
    let edits: DocEditsResponse = ok(a.c.get(&a.alice, &edits).await).await;
    assert_eq!(edits.edits[0].user_id, Some(agent.bot()));
    a.writing_paused().await;
    let logged = async || {
        let path = format!("/v1/workspaces/{}/audit", a.ws());
        let log: AuditLogResponse = ok(a.c.get(&a.alice, &path).await).await;
        log.entries.iter().any(|e| {
            e.action == AuditAction::DocChanged
                && e.actor.as_ref().is_some_and(|by| by.id == agent.bot())
        })
    };
    assert!(comes_true(logged).await);
    let newest = a.versions(doc).await.versions.remove(0);
    assert_eq!(newest.changed_by.unwrap().id, agent.bot());
}

/// The scope, the place, and the owner's own right, each of them.
#[sqlx::test]
async fn an_agent_writes_only_where_it_was_let_in_to(pool: PgPool) {
    let a = Agents::new(pool).await;
    let ws = a.ws();
    let doc = a.c.page(&a.alice, ws, "Plan", None).await;
    let inside = a.c.page(&a.alice, ws, "Inside", Some(doc)).await;
    let other = a.c.page(&a.alice, ws, "Other", None).await;
    let agent = a.linked(&a.bob, "Atlas").await;
    let may = async |doc| {
        let r = a.change(&agent, doc, append("x")).await;
        let status = r.status();
        if status != StatusCode::NOT_FOUND {
            assert_eq!(a.told_it_may(&agent, doc).await, status == StatusCode::OK);
        }
        status
    };
    // Not there at all, and said word for word like a page that never was.
    for nowhere in [doc, DocId::new()] {
        a.is_not_there(a.change(&agent, nowhere, append("x")).await)
            .await;
    }
    a.let_in(&a.bob, &agent, doc).await;
    assert_eq!(may(doc).await, StatusCode::FORBIDDEN);
    let now = a.let_in_to_write(&a.bob, &agent, doc).await;
    assert_eq!(
        serde_json::to_value(&now.places).unwrap()[0]["may"],
        json!("write")
    );
    assert_eq!(
        (may(doc).await, may(inside).await),
        (StatusCode::OK, StatusCode::OK)
    );
    assert_eq!(may(other).await, StatusCode::NOT_FOUND);
    // The nearest place says it: to read, inside one to write.
    a.let_in(&a.bob, &agent, inside).await;
    assert_eq!(may(inside).await, StatusCode::FORBIDDEN);
    assert_eq!(may(doc).await, StatusCode::OK);
    // And the other way round.
    a.let_in(&a.bob, &agent, doc).await;
    a.let_in_to_write(&a.bob, &agent, inside).await;
    assert_eq!(may(doc).await, StatusCode::FORBIDDEN);
    assert_eq!(may(inside).await, StatusCode::OK);
    assert_eq!(
        a.log(AuditAction::AgentLetIn).await.len(),
        5,
        "each time it changed"
    );
    // Its owner loses the right to change it.
    a.bob_is_staff(&["manage_apps"]).await;
    assert_eq!(may(inside).await, StatusCode::OK);
    a.c.for_managers(inside).await;
    assert_eq!(may(inside).await, StatusCode::FORBIDDEN);
    let r = a.place_to(&a.bob, &agent, inside, "write").await;
    refused(r, StatusCode::FORBIDDEN, "forbidden").await;
    // And to see it.
    a.close(inside, &[]).await;
    assert_eq!(may(inside).await, StatusCode::NOT_FOUND);
}

/// Who holds its owner back holds it back.
#[sqlx::test]
async fn an_agent_writes_nothing_while_its_owner_is_timed_out(pool: PgPool) {
    let a = Agents::new(pool).await;
    let doc = a.plan("Plan").await;
    a.bob_is_staff(&["manage_apps"]).await;
    let agent = a.linked(&a.bob, "Atlas").await;
    a.let_in_to_write(&a.bob, &agent, doc).await;
    a.changed(&agent, doc, append("x")).await;
    let status = a.c.time_out(&a.alice, a.ws(), a.c.s.bob, 10).await;
    assert!(status.is_success());
    let r = a.change(&agent, doc, append("y")).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(a.text(doc).await, "Plan\nx");
}

#[sqlx::test]
async fn only_its_owner_lets_an_agent_write(pool: PgPool) {
    let a = Agents::new(pool).await;
    let doc = a.plan("Plan").await;
    let agent = a.linked(&a.bob, "Atlas").await;
    let r = a.place_to(&a.alice, &agent, doc, "write").await;
    refused(r, StatusCode::FORBIDDEN, "forbidden").await;
    let r = a.place_to(&a.bob, &agent, doc, "suggest").await;
    refused(r, StatusCode::BAD_REQUEST, "invalid_request").await;
    assert!(a.seen(&a.bob, agent.bot()).await.places.is_empty());

    // One made to read: it's said, and it isn't let in to read instead.
    let body = json!({ "name": "Reader", "scopes": ["docs:read"] });
    let made: MadeAgentResponse = ok(a.make(&a.bob, body).await).await;
    assert_eq!(made.agent.scopes, ["docs:read"]);
    let traded: TradeCodeResponse = ok(a.trade(&made.link.code).await).await;
    let reader = Linked {
        dto: made.agent,
        token: traded.token,
    };
    let (status, code, message, _) = error(a.place_to(&a.bob, &reader, doc, "write").await).await;
    assert_eq!((status, code), (StatusCode::CONFLICT, ErrorCode::Conflict));
    assert!(message.contains("make a new one"), "{message}");
    assert!(a.seen(&a.bob, reader.bot()).await.places.is_empty());
    let r = a.change(&reader, doc, append("x")).await;
    refused(r, StatusCode::FORBIDDEN, "missing_scope").await;
    // And writing alone is nothing: it would write in what it can't see.
    let body = json!({ "name": "Blind", "scopes": ["docs:write"] });
    refused(
        a.make(&a.bob, body).await,
        StatusCode::BAD_REQUEST,
        "invalid_request",
    )
    .await;
}

/// Taking it out, letting it only read and removing it wait for what it's writing, so nothing of it
/// lands after they were answered.
#[sqlx::test]
async fn nothing_lands_after_it_was_taken_out(pool: PgPool) {
    let a = Agents::new(pool).await;
    for way in ["out", "read", "read inside", "off", "gone"] {
        let outer = a.plan("Outer").await;
        let body = json!({ "title": "Inside", "text": "Inside", "parent": outer });
        let path = format!("/v1/workspaces/{}/docs", a.ws());
        let doc: Value =
            a.c.post_json(&a.bob, &path, &body)
                .await
                .json()
                .await
                .unwrap();
        let doc: DocId = serde_json::from_value(doc["id"].clone()).unwrap();
        let agent = a.linked(&a.bob, &format!("Atlas {way}")).await;
        let place = if way == "read inside" { outer } else { doc };
        a.let_in_to_write(&a.bob, &agent, place).await;
        let bot = agent.bot();
        // Its change may be made, and waits for the database.
        let mut tx = a.c.pool.begin().await.unwrap();
        sqlx::query("LOCK TABLE workspace_doc_edits IN EXCLUSIVE MODE")
            .execute(&mut *tx)
            .await
            .unwrap();
        let ends = async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let r = match way {
                "out" => a.place(Method::DELETE, &a.bob, bot, doc).await,
                "read" | "read inside" => a.place_to(&a.bob, &agent, doc, "read").await,
                "off" => {
                    let installation = agent.dto.installation_id;
                    let path = format!("/v1/installations/{installation}/disable");
                    a.c.post_json(&a.bob, &path, &json!({})).await
                }
                _ => {
                    let installation = agent.dto.installation_id;
                    let path = format!("/v1/installations/{installation}");
                    a.c.delete(&a.bob, &path).await
                }
            };
            assert!(r.status().is_success(), "{way}: {:?}", r.text().await);
            a.text(doc).await
        };
        let goes_on = async {
            tokio::time::sleep(Duration::from_millis(900)).await;
            tx.rollback().await.unwrap();
        };
        let (wrote, then, ()) =
            tokio::join!(a.change(&agent, doc, append("in time")), ends, goes_on);
        assert_eq!(wrote.status(), StatusCode::OK, "{way}");
        assert_eq!(
            then, "Inside\nin time",
            "{way}: answered before it was there"
        );
        let r = a.change(&agent, doc, append("late")).await;
        assert_ne!(r.status(), StatusCode::OK, "{way}");
        assert_eq!(a.text(doc).await, then, "{way}");
    }
}

/// A change that waits for its turn is asked again when it comes: what let it write may be gone.
#[sqlx::test]
async fn a_change_is_asked_again_when_its_turn_comes(pool: PgPool) {
    let a = Agents::new(pool).await;
    a.bob_is_staff(&["manage_apps"]).await;
    for (way, says) in [
        ("read", "forbidden"),
        ("managers", "forbidden"),
        ("linked anew", "unauthorized"),
        ("no AI tools", "app_disabled"),
        ("no apps", "app_disabled"),
    ] {
        let doc = a.plan("Plan").await;
        let agent = a.linked(&a.bob, &format!("Atlas {way}")).await;
        a.let_in_to_write(&a.bob, &agent, doc).await;
        let on = a.open(&a.alice, doc, None).await.number;
        // Alice's next letter waits for the database, and the agent for her.
        let mut tx = a.c.pool.begin().await.unwrap();
        sqlx::query("LOCK TABLE workspace_doc_edits IN EXCLUSIVE MODE")
            .execute(&mut *tx)
            .await
            .unwrap();
        let late = async {
            a.c.someone_waits().await;
            a.change(&agent, doc, append("late")).await
        };
        let ends = async {
            a.c.someone_waits().await;
            // It was let through by now, and waits behind her.
            tokio::time::sleep(Duration::from_millis(500)).await;
            match way {
                "read" => drop(a.let_in(&a.bob, &agent, doc).await),
                "managers" => a.c.for_managers(doc).await,
                "linked anew" => {
                    let code = a.code_for(&a.bob, agent.bot(), support::PW).await;
                    let code: LinkCodeDto = ok(code).await;
                    let _: TradeCodeResponse = ok(a.trade(&code.code).await).await;
                }
                "no AI tools" => a.ai_tools(false).await,
                _ => {
                    let none = "UPDATE workspace_roles SET switches = '{}' WHERE name = 'Staff'";
                    sqlx::query(none).execute(&a.c.pool).await.unwrap();
                }
            }
            tx.rollback().await.unwrap();
        };
        let edit = DocEdit::replacing(4, 0, "!");
        let (_, late, ()) = tokio::join!(a.types_on(&a.alice, doc, on, &edit), late, ends);
        let (status, code, ..) = error(late).await;
        let code = serde_json::to_value(code).unwrap();
        assert_eq!(code, json!(says), "{way}");
        let is = match says {
            "unauthorized" => StatusCode::UNAUTHORIZED,
            _ => StatusCode::FORBIDDEN,
        };
        assert_eq!(status, is, "{way}");
        assert_eq!(a.text(doc).await, "Plan!", "{way}");
        a.ai_tools(true).await;
    }
}

/// Whoever changes their password while their agent writes waits for it, and it for nobody who
/// waits: what's typed last in the page is theirs, or of somebody whose own agent writes elsewhere
/// at that moment and who changes their password, too.
#[sqlx::test]
async fn an_agent_that_writes_never_stops_a_new_password(pool: PgPool) {
    // Four wait for the database at once, while others look.
    let pool = server_pool_of(&pool, 12);
    let a = Agents::on(Ctx::on_pool(pool, config()).await).await;
    for (n, each_others) in [false, true].into_iter().enumerate() {
        let (_, cy) = a.c.joined(&format!("cy{n}"), a.ws(), "admin").await;
        let (_, di) = a.c.joined(&format!("di{n}"), a.ws(), "admin").await;
        let mut writes = Vec::new();
        for (owner, other) in [(&cy, &di), (&di, &cy)] {
            let doc = a.plan("Plan").await;
            let agent = a.linked(owner, "Atlas").await;
            a.let_in_to_write(owner, &agent, doc).await;
            let types = if each_others { other } else { owner };
            a.types(types, doc, &DocEdit::replacing(4, 0, "!")).await;
            writes.push((agent, doc));
        }
        // Both have what they need of the agent, and wait to make a version of what was typed.
        let mut held = a.c.pool.begin().await.unwrap();
        sqlx::query("LOCK TABLE workspace_doc_versions IN EXCLUSIVE MODE")
            .execute(&mut *held)
            .await
            .unwrap();
        let new_password = async |token| {
            a.c.so_many_wait(2).await;
            let body =
                json!({ "current_password": support::PW, "new_password": "another long one" });
            a.c.post_json(token, "/v1/account/password", &body).await
        };
        let go = async {
            a.c.so_many_wait(4).await;
            held.rollback().await.unwrap();
        };
        let (cys, dis, one, other, ()) = tokio::join!(
            a.change(&writes[0].0, writes[0].1, append("x")),
            a.change(&writes[1].0, writes[1].1, append("x")),
            new_password(&cy),
            new_password(&di),
            go,
        );
        for r in [one, other] {
            assert_eq!(r.status(), StatusCode::NO_CONTENT, "{each_others}");
        }
        for (r, (agent, doc)) in [cys, dis].into_iter().zip(&writes) {
            assert_eq!(r.status(), StatusCode::OK, "{each_others}");
            assert_eq!(a.text(*doc).await, "Plan!\nx");
            let r = a.change(agent, *doc, append("late")).await;
            refused(r, StatusCode::UNAUTHORIZED, "unauthorized").await;
        }
    }
}

/// Somebody who typed asks for their account to be deleted, and the agent's owner runs the server;
/// or its owner turns their two-step sign-in off. Neither is stopped by its change, nor stops it.
#[sqlx::test]
async fn an_agent_that_writes_stops_nobodys_account(pool: PgPool) {
    let pool = server_pool_of(&pool, 12);
    let a = Agents::on(Ctx::on_pool(pool, config()).await).await;
    let (cy, cys) = a.c.joined("cy", a.ws(), "admin").await;
    let (_, dis) = a.c.joined("di", a.ws(), "admin").await;
    let agent = a.linked(&cys, "Atlas").await;
    let runs_it = "UPDATE users SET instance_admin = true WHERE id = $1";
    let runs_it = sqlx::query(runs_it).bind(cy.as_uuid());
    runs_it.execute(&a.c.pool).await.unwrap();
    let ask = async |token: &str, path: &str, feature: &str, body: Value| {
        let ask = a.c.http.post(a.c.url(path)).bearer_auth(token);
        let ask = ask.header("yapp-features", feature).json(&body);
        ask.send().await.unwrap()
    };
    let factor = |path: &str| format!("/v1/account/two-factor/{path}");
    let password = json!({ "password": support::PW });
    let secret = ask(&cys, &factor("setup"), "two_factor.v1", password).await;
    let secret = ok::<Value>(secret).await["secret"].take();
    let secret = totp::decode_secret(secret.as_str().unwrap()).unwrap();
    let code = |later: u64| {
        let now = time::OffsetDateTime::now_utc().unix_timestamp();
        totp::code_at(&secret, u64::try_from(now).unwrap() + later)
    };
    let on = json!({ "code": code(0) });
    let _: Value = ok(ask(&cys, &factor("enable"), "two_factor.v1", on).await).await;

    for way in ["two-step off", "deleted"] {
        let doc = a.plan("Plan").await;
        a.let_in_to_write(&cys, &agent, doc).await;
        let types = if way == "deleted" { &dis } else { &cys };
        a.types(types, doc, &DocEdit::replacing(4, 0, "!")).await;
        // It has what it needs of the agent, and waits to make a version of what was typed.
        let mut held = a.c.pool.begin().await.unwrap();
        sqlx::query("LOCK TABLE workspace_doc_versions IN EXCLUSIVE MODE")
            .execute(&mut *held)
            .await
            .unwrap();
        let meanwhile = async {
            a.c.someone_waits().await;
            match way {
                "deleted" => {
                    let body = json!({ "password": support::PW, "username": "di" });
                    ask(&dis, "/v1/account/delete", "account.v1", body).await
                }
                _ => {
                    // The next one: a code is good once.
                    let body = json!({ "password": support::PW, "code": code(30) });
                    ask(&cys, &factor("disable"), "two_factor.v1", body).await
                }
            }
        };
        let go = async {
            a.c.someone_waits().await;
            // It has asked for whatever it asks for by then.
            tokio::time::sleep(Duration::from_millis(800)).await;
            held.rollback().await.unwrap();
        };
        let (wrote, done, ()) = tokio::join!(a.change(&agent, doc, append("x")), meanwhile, go);
        assert!(done.status().is_success(), "{way}: {:?}", done.text().await);
        assert_eq!(wrote.status(), StatusCode::OK, "{way}");
        assert_eq!(a.text(doc).await, "Plan!\nx", "{way}");
        // The agent goes on: nothing of its own was touched.
        a.changed(&agent, doc, append("y")).await;
    }
}

/// Its owner gets their account back in the moment it writes. What came first is whole, and once
/// the account is back nothing more lands; neither waits for the other for ever.
#[sqlx::test]
async fn getting_the_account_back_as_its_agent_writes(pool: PgPool) {
    let pool = server_pool_of(&pool, 12);
    let a = Agents::on(Ctx::on_pool(pool, config()).await).await;
    for change_first in [true, false] {
        let name = if change_first { "cy" } else { "di" };
        let (owner, token) = a.c.joined(name, a.ws(), "admin").await;
        let doc = a.plan("Plan").await;
        let agent = a.linked(&token, "Atlas").await;
        a.let_in_to_write(&token, &agent, doc).await;
        let ask = async |path: &str, body: Value| {
            let ask = a.c.http.post(a.c.url(path)).bearer_auth(&token);
            let ask = ask.header("yapp-features", "onboarding.v1").json(&body);
            ask.send().await.unwrap()
        };
        let codes = json!({ "password": support::PW });
        let codes: Value = ok(ask("/v1/account/recovery-codes", codes).await).await;
        let batch = json!({ "batch": codes["batch"] });
        let r = ask("/v1/account/recovery-codes/confirm", batch).await;
        assert!(r.status().is_success());
        let back = json!({
            "username": name, "recovery_code": codes["recovery_codes"][0],
            "new_password": "another long one",
        });
        let back = ask("/v1/account/recover", back);
        let account = "SELECT 1 FROM users WHERE id = ANY($1) FOR UPDATE";
        let held = a.c.hold(account, &[owner.as_uuid()]).await;
        let change = a.change(&agent, doc, append("x"));
        let (wrote, back) = if change_first {
            a.c.one_behind_the_other(held, change, back).await
        } else {
            let (back, wrote) = a.c.one_behind_the_other(held, back, change).await;
            (wrote, back)
        };
        assert!(back.status().is_success(), "{:?}", back.text().await);
        let (status, text) = match change_first {
            true => (StatusCode::OK, "Plan\nx"),
            false => (StatusCode::UNAUTHORIZED, "Plan"),
        };
        assert_eq!(wrote.status(), status);
        assert_eq!(a.text(doc).await, text);
        let late = a.change(&agent, doc, append("late")).await;
        refused(late, StatusCode::UNAUTHORIZED, "unauthorized").await;
        assert_eq!(a.text(doc).await, text);
    }
}

/// Its right to change what a page says is no right to anything else about it.
#[sqlx::test]
async fn an_agent_that_writes_can_do_nothing_else(pool: PgPool) {
    let a = Agents::new(pool).await;
    let ws = a.ws();
    let doc = a.plan("Plan").await;
    let agent = a.linked(&a.bob, "Atlas").await;
    a.let_in_to_write(&a.bob, &agent, doc).await;
    let (put, post, delete) = (Method::PUT, Method::POST, Method::DELETE);
    let (path, edit) = (format!("/v1/docs/{doc}"), DocEdit::replacing(0, 0, "x"));
    let edit = json!({ "id": DocEditId::new(), "on": 1, "edit": edit });
    let saved = json!({ "title": "x", "text": "", "version": 1 });
    for (method, path, body) in [
        (&put, path.clone(), saved.clone()),
        (&put, format!("{path}/open"), json!({})),
        (&post, format!("{path}/edits"), edit),
        (&put, format!("{path}/place"), json!({ "parent": null })),
        (&delete, format!("{path}?inside=0"), json!({})),
        (&post, format!("{path}/comments"), json!({ "text": "x" })),
        (&post, format!("/v1/workspaces/{ws}/docs"), saved.clone()),
    ] {
        let r = a.ask(method.clone(), &agent.token, &path, Some(body)).await;
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "{method} {path}");
    }
    // Nor does the bot API have any of it.
    let path = format!("/v1/bot/docs/{doc}");
    for method in [&put, &post, &delete, &Method::PATCH] {
        let r = a.ask(method.clone(), &agent.token, &path, Some(saved.clone()));
        assert_eq!(r.await.status(), StatusCode::METHOD_NOT_ALLOWED, "{method}");
    }
    let r = a.c.get(&agent.token, &format!("{path}/versions")).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert_eq!(a.text(doc).await, "Plan");
}

#[sqlx::test]
async fn an_agent_out_of_changes_hears_when_to_go_on(pool: PgPool) {
    let own = Budget {
        doc_changes_per_hour: 2,
        ..config().bot_limits
    };
    let config = Config {
        bot_limits: own,
        ..config()
    };
    let a = Agents::with(pool, config).await;
    let doc = a.plan("Plan").await;
    let agent = a.linked(&a.bob, "Atlas").await;
    a.let_in_to_write(&a.bob, &agent, doc).await;
    a.changed(&agent, doc, append("x")).await;
    // One that fails is one too, or looking for words would be free.
    a.change(&agent, doc, replace("nowhere", "y")).await;
    let r = a.change(&agent, doc, append("z")).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    let wait = r.headers()["retry-after"].to_str().unwrap().to_owned();
    assert!((3_500..=3_600).contains(&wait.parse::<u32>().unwrap()));
    let (_, _, message, _) = error(r).await;
    assert!(message.contains("changes to pages an hour"), "{message}");
    assert_eq!(a.text(doc).await, "Plan\nx");
    // Reading goes on.
    assert!(a.told_it_may(&agent, doc).await);
}

/// Whom an agent names in a page is told by it, ten a day; nobody who blocked it or its owner is.
#[sqlx::test]
async fn an_agent_tells_ten_people_a_day(pool: PgPool) {
    let a = Agents::with(pool, looks_often()).await;
    let doc = a.plan("Plan").await;
    let agent = a.linked(&a.bob, "Atlas").await;
    a.let_in_to_write(&a.bob, &agent, doc).await;
    let mut people = Vec::new();
    for n in 0..14 {
        people.push(a.c.joined(&format!("person{n}"), a.ws(), "member").await);
    }
    // The first blocked its owner, and its owner the second.
    let block = |by: UserId, whom: UserId| {
        let sql = "INSERT INTO user_blocks (blocker_id, blocked_id) VALUES ($1, $2)";
        let sql = sqlx::query(sql).bind(by.as_uuid()).bind(whom.as_uuid());
        sql.execute(&a.c.pool)
    };
    block(people[0].0, a.c.s.bob).await.unwrap();
    block(a.c.s.bob, people[1].0).await.unwrap();
    let names: String = (0..14).map(|n| format!("@person{n}\n")).collect();
    a.changed(&agent, doc, append(&names)).await;
    let told = async || -> Vec<Uuid> {
        let sql = "SELECT user_id FROM doc_mentions WHERE by_id = $1";
        let sql = sqlx::query_scalar(sql).bind(agent.bot().as_uuid());
        sql.fetch_all(&a.c.pool).await.unwrap()
    };
    // Looked at once writing paused.
    a.writing_paused().await;
    assert!(comes_true(async || told().await.len() == 10).await);
    let told = told().await;
    for (blocked, _) in &people[..2] {
        assert!(!told.contains(&blocked.as_uuid()));
    }
}

/// A server says that agents write there, and only where there are agents; and so does what the
/// agent asks about itself.
#[sqlx::test]
async fn writing_is_a_feature_of_its_own(pool: PgPool) {
    let a = Agents::new(pool).await;
    let agent = a.linked(&a.bob, "Atlas").await;
    let me: Value = ok(a.c.get(&agent.token, "/v1/bot/me").await).await;
    let write = json!("agents.write.v1");
    assert!(me["features"].as_array().unwrap().contains(&write));
    assert!(
        me["scopes"]
            .as_array()
            .unwrap()
            .contains(&json!("docs:write"))
    );
}
