//! Pages that agents make and pictures they add (`agents.pages.v1`,
//! docs/plans/2026-12-29-agents-server.md, "Making a page"): only inside a page they may change, seen
//! by whoever sees that one, and never more than their owner could.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/agents.rs"]
mod agent_support;
#[path = "support/apps.rs"]
mod app_support;
#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;
#[path = "support/tree.rs"]
mod tree;

use std::time::Duration;

use agent_support::{Agents, Linked, config, ok, refused};
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use uuid::Uuid;
use yapp_domain::{DocId, MAX_DOC_DEPTH, MAX_DOCS, MAX_DOCS_EACH, UserId};
use yapp_picture_notes::Kind;
use yapp_picture_notes::samples::{PLACE, plain, with_notes};
use yapp_protocol::agents::{AgentDocDto, AgentReadersDto, MAX_AGENT_PICTURE_BYTES};
use yapp_protocol::docs::{DocDto, DocPictureDto, picture_address};
use yapp_protocol::http::{AuditAction, ErrorBody};
use yapp_server::app::Config;
use yapp_server::apps::limits::Budget;

impl Agents {
    async fn asks_for_page(&self, agent: &Linked, body: Value) -> Response {
        self.c.post_json(&agent.token, "/v1/bot/docs", &body).await
    }

    /// Ask for a page in `parent`, by a request of its own: how that's answered.
    async fn makes(&self, agent: &Linked, parent: DocId, text: &str) -> Response {
        self.asks_for_page(agent, a_page(parent, text)).await
    }

    async fn made_page(&self, agent: &Linked, parent: DocId, text: &str) -> DocId {
        made::<AgentDocDto>(self.makes(agent, parent, text).await)
            .await
            .id
    }

    async fn sends_picture(&self, agent: &Linked, doc: DocId, file: &[u8]) -> Response {
        let url = self.c.url(&format!("/v1/bot/docs/{doc}/pictures"));
        let ask = self.c.http.post(url).bearer_auth(&agent.token);
        ask.body(file.to_vec()).send().await.unwrap()
    }

    async fn sees(&self, token: &str, doc: DocId) -> bool {
        let r = self.c.get(token, &format!("/v1/docs/{doc}")).await;
        r.status() == StatusCode::OK
    }

    /// `many` docs at the top that `user` made.
    async fn has_made(&self, user: UserId, many: usize) {
        let made = "WITH new AS (INSERT INTO workspace_docs (id, workspace_id, made_by) \
                    SELECT gen_random_uuid(), $1, $2 FROM generate_series(1, $3) RETURNING id) \
                    INSERT INTO workspace_doc_versions (doc_id, version, title, body) \
                    SELECT id, 1, 'One of many', '' FROM new";
        let made = sqlx::query(made).bind(self.ws().as_uuid());
        let made = made.bind(user.as_uuid()).bind(i32::try_from(many).unwrap());
        made.execute(&self.c.pool).await.unwrap();
    }

    async fn pages_made(&self) -> i64 {
        let made = "SELECT count(*) FROM workspace_docs WHERE made_by_request IS NOT NULL";
        let made = sqlx::query_scalar(made).fetch_one(&self.c.pool);
        made.await.unwrap()
    }

    async fn pictures_kept(&self) -> i64 {
        let kept = sqlx::query_scalar("SELECT count(*) FROM workspace_doc_pictures");
        kept.fetch_one(&self.c.pool).await.unwrap()
    }

    /// What lets `agent` write in `doc` ends, in one `way`. None of them waits for the workspace.
    async fn ends(&self, way: &str, agent: &Linked, doc: DocId) {
        let sql = match way {
            "out" => {
                let r = self.place(Method::DELETE, &self.bob, agent.bot(), doc);
                assert_eq!(r.await.status(), StatusCode::OK);
                return;
            }
            "managers" => return self.c.for_managers(doc).await,
            "read" => "UPDATE agent_places SET may = 'read' WHERE doc_id = $1",
            "closed" => "UPDATE workspace_docs SET seen_by_some = true WHERE id = $1",
            "no token" => {
                "DELETE FROM bot_tokens t USING agents g, agent_places p \
                 WHERE t.installation_id = g.installation_id AND p.bot_id = g.bot_id \
                 AND p.doc_id = $1"
            }
            // The role that `bob_is_staff` gave him.
            _ => {
                "UPDATE workspace_roles r SET switches = '{}' FROM workspace_docs d \
                 WHERE d.id = $1 AND r.workspace_id = d.workspace_id AND r.name = 'Staff'"
            }
        };
        let ended = sqlx::query(sql).bind(doc.as_uuid()).execute(&self.c.pool);
        assert_eq!(ended.await.unwrap().rows_affected(), 1, "{way}");
    }
}

/// How each of [`Agents::ends`] is answered.
const WAYS: [(&str, StatusCode, &str); 6] = [
    ("out", StatusCode::NOT_FOUND, "not_found"),
    ("read", StatusCode::FORBIDDEN, "forbidden"),
    ("managers", StatusCode::FORBIDDEN, "forbidden"),
    ("closed", StatusCode::NOT_FOUND, "not_found"),
    ("no token", StatusCode::UNAUTHORIZED, "unauthorized"),
    // The last, as it holds for all of Bob's agents.
    ("no apps", StatusCode::FORBIDDEN, "app_disabled"),
];

fn a_page(parent: DocId, text: &str) -> Value {
    json!({ "request_id": Uuid::now_v7(), "parent": parent, "title": "A weekend", "text": text })
}

async fn made<T: serde::de::DeserializeOwned>(r: Response) -> T {
    let (status, text) = (r.status(), r.text().await.unwrap());
    assert_eq!(status, StatusCode::CREATED, "{text}");
    serde_json::from_str(&text).unwrap()
}

/// `r` is refused, and says `words`.
async fn says(r: Response, status: StatusCode, words: &str) {
    assert_eq!(r.status(), status);
    let message = r.json::<ErrorBody>().await.unwrap().error.message;
    assert!(message.contains(words), "{message}");
}

/// It's the agent's by name and its owner's to delete, and the agent goes on in it.
#[sqlx::test]
async fn an_agent_makes_a_page_in_one_it_writes_in(pool: PgPool) {
    let a = Agents::new(pool).await;
    a.bob_is_staff(&["manage_apps"]).await;
    let trips = a.c.page(&a.alice, a.ws(), "Trips", None).await;
    let agent = a.linked(&a.bob, "Atlas").await;
    a.let_in_to_write(&a.bob, &agent, trips).await;
    let page: AgentDocDto = made(a.makes(&agent, trips, "- [ ] Find a train").await).await;
    assert_eq!((page.title.as_str(), page.may_change), ("A weekend", true));
    let path = format!("/v1/docs/{}", page.id);
    let seen: DocDto = ok(a.c.get(&a.alice, &path).await).await;
    assert_eq!(seen.text, "- [ ] Find a train");
    assert_eq!(seen.summary.parent, Some(trips));
    assert_eq!(seen.summary.changed_by.unwrap().id, agent.bot());
    assert!(!seen.summary.closed);
    assert!(
        (a.log(AuditAction::DocAdded).await).contains(&"A weekend".to_owned()),
        "it's in the log"
    );

    let tick = json!({ "request_id": Uuid::now_v7(),
        "changes": [{ "tick": { "task": "Find a train" } }] });
    let edits = format!("/v1/bot/docs/{}/edits", page.id);
    let _: Value = ok(a.c.post_json(&agent.token, &edits, &tick).await).await;
    // And another in that.
    let inner = a.made_page(&agent, page.id, "Saturday").await;
    // Bob isn't an admin: it's his as if he had made it himself.
    assert_eq!(a.c.deleted(&a.bob, inner, 0).await, StatusCode::NO_CONTENT);
}

/// Whoever doesn't see the page it's made in sees nothing of it, and isn't told that it names them.
#[sqlx::test]
async fn a_page_it_makes_reaches_nobody_who_couldnt_see_the_parent(pool: PgPool) {
    let a = Agents::new(pool).await;
    let (_, mira) = a.c.joined("mira", a.ws(), "member").await;
    let (iris_id, iris) = a.c.joined("iris", a.ws(), "member").await;
    let plans = a.c.page(&a.alice, a.ws(), "Plans", None).await;
    a.close(plans, &[a.c.s.bob, iris_id]).await;
    let agent = a.linked(&a.bob, "Atlas").await;
    a.let_in_to_write(&a.bob, &agent, plans).await;
    let page = a.made_page(&agent, plans, "@mira and @iris").await;
    let inner = a.made_page(&agent, page, "More").await;
    for doc in [page, inner] {
        assert!(a.sees(&a.bob, doc).await && a.sees(&iris, doc).await);
        assert!(!a.sees(&mira, doc).await);
    }
    let list = a.c.docs_in_a_tree(&mira, a.ws()).await;
    assert!(list.docs.is_empty(), "{list:?}");
    let told: Vec<Uuid> = sqlx::query_scalar("SELECT user_id FROM doc_mentions")
        .fetch_all(&a.c.pool)
        .await
        .unwrap();
    assert_eq!(told, [iris_id.as_uuid()]);

    // Closing the parent further takes everything in it along.
    a.close(plans, &[a.c.s.bob]).await;
    assert!(!a.sees(&iris, page).await && !a.sees(&iris, inner).await);
    // And another agent, let in elsewhere, sees none of it.
    let other = a.linked(&a.alice, "Forge").await;
    let path = format!("/v1/bot/docs/{page}");
    a.is_not_there(a.c.get(&other.token, &path).await).await;
}

/// What an owner is told before their agent's pages go somewhere: how many people see that, and
/// whether it's open to all. Only of what the agent sees itself.
#[sqlx::test]
async fn it_hears_how_many_people_would_read_it(pool: PgPool) {
    let a = Agents::new(pool).await;
    let (iris, _) = a.c.joined("iris", a.ws(), "member").await;
    let plans = a.c.page(&a.alice, a.ws(), "Plans", None).await;
    let agent = a.linked(&a.bob, "Atlas").await;
    let page = format!("/v1/bot/docs/{plans}/readers");
    a.is_not_there(a.c.get(&agent.token, &page).await).await;
    a.let_in(&a.bob, &agent, plans).await;
    let all: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM memberships m JOIN users u ON u.id = m.user_id \
         WHERE m.workspace_id = $1 AND u.kind <> 'bot'",
    )
    .bind(a.ws().as_uuid())
    .fetch_one(&a.c.pool)
    .await
    .unwrap();
    let general = format!("/v1/bot/channels/{}/readers", a.c.s.a_general);
    let readers = async |path: &str| {
        let told: AgentReadersDto = ok(a.c.get(&agent.token, path).await).await;
        assert_eq!(told.digest.len(), 32);
        (i64::from(told.people), told.everyone)
    };
    assert_eq!(readers(&page).await, (all, true));
    assert_eq!(readers(&general).await, (all, true));

    // Alice owns the place and bob is an admin; iris is named. What's in it goes by that, too.
    a.close(plans, &[iris]).await;
    assert_eq!(readers(&page).await, (3, false));
    let inner = a.c.page(&a.alice, a.ws(), "Inner", Some(plans)).await;
    let inner = format!("/v1/bot/docs/{inner}/readers");
    assert_eq!(readers(&inner).await, (3, false));

    // A closed channel says so, whoever is in it, and one it isn't in says nothing.
    let private = a.c.s.a_private;
    let closed = format!("/v1/bot/channels/{private}/readers");
    a.is_not_there(a.c.get(&agent.token, &closed).await).await;
    let let_in = "INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2)";
    let let_in = sqlx::query(let_in).bind(private.as_uuid());
    let let_in = let_in.bind(agent.bot().as_uuid()).execute(&a.c.pool);
    let_in.await.unwrap();
    let people = "SELECT count(*) FROM channel_members m JOIN users u ON u.id = m.user_id \
        WHERE m.channel_id = $1 AND u.kind <> 'bot'";
    let people = sqlx::query_scalar(people).bind(private.as_uuid());
    let people: i64 = people.fetch_one(&a.c.pool).await.unwrap();
    assert_eq!(readers(&closed).await, (people, false));
}

/// The same number of people isn't the same people.
#[sqlx::test]
async fn it_hears_when_other_people_would_read_it(pool: PgPool) {
    let a = Agents::new(pool).await;
    let (iris, _) = a.c.joined("iris", a.ws(), "member").await;
    let (noor, _) = a.c.joined("noor", a.ws(), "member").await;
    let plans = a.c.page(&a.alice, a.ws(), "Plans", None).await;
    let inner = a.c.page(&a.alice, a.ws(), "Inner", Some(plans)).await;
    let (atlas, forge) = (
        a.linked(&a.bob, "Atlas").await,
        a.linked(&a.bob, "Forge").await,
    );
    a.let_in(&a.bob, &atlas, plans).await;
    a.let_in(&a.bob, &forge, plans).await;
    let readers = async |agent: &Linked, page: DocId| -> AgentReadersDto {
        let path = format!("/v1/bot/docs/{page}/readers");
        ok(a.c.get(&agent.token, &path).await).await
    };
    a.close(plans, &[iris]).await;
    let one = readers(&atlas, plans).await;
    assert_eq!(readers(&atlas, plans).await, one);
    // What's in it is read by the same, and it says what it's in. Nobody can tell from the digests
    // that the people are the same: not for two pages, nor another agent for one.
    let within = readers(&atlas, inner).await;
    assert_eq!((within.people, within.above), (one.people, vec![plans]));
    assert_ne!(within.digest, one.digest);
    assert!(one.above.is_empty());
    assert_ne!(readers(&forge, plans).await.digest, one.digest);
    a.close(plans, &[noor]).await;
    let other = readers(&atlas, plans).await;
    assert_eq!((other.people, other.everyone), (one.people, false));
    assert_ne!(other.digest, one.digest);
    // Only what it's in that the agent sees: it's let into this one alone.
    let deep = a.c.page(&a.alice, a.ws(), "Deep", Some(inner)).await;
    a.let_in(&a.bob, &forge, deep).await;
    let outer = a.c.page(&a.alice, a.ws(), "Outer", None).await;
    let within = a.c.page(&a.alice, a.ws(), "Within", Some(outer)).await;
    a.let_in(&a.bob, &forge, within).await;
    assert_eq!(readers(&forge, deep).await.above, [inner, plans]);
    assert!(readers(&forge, within).await.above.is_empty());
}

/// Whoever reads all of a community's pages and channels would know then who's in a closed one.
#[sqlx::test]
async fn a_page_and_a_channel_of_the_same_people_look_different(pool: PgPool) {
    let a = Agents::new(pool).await;
    let plans = a.c.page(&a.alice, a.ws(), "Plans", None).await;
    let agent = a.linked(&a.bob, "Atlas").await;
    a.let_in(&a.bob, &agent, plans).await;
    let readers =
        async |path: String| -> AgentReadersDto { ok(a.c.get(&agent.token, &path).await).await };
    let page = readers(format!("/v1/bot/docs/{plans}/readers")).await;
    let channel = readers(format!("/v1/bot/channels/{}/readers", a.c.s.a_general)).await;
    assert_eq!(
        (page.people, page.everyone),
        (channel.people, channel.everyone)
    );
    assert_ne!(page.digest, channel.digest);
}

/// A public channel isn't everybody's while somebody is kept out of it.
#[sqlx::test]
async fn a_channel_somebody_is_kept_out_of_isnt_for_everyone(pool: PgPool) {
    let a = Agents::new(pool).await;
    let (iris, _) = a.c.joined("iris", a.ws(), "member").await;
    let agent = a.linked(&a.bob, "Atlas").await;
    let general = a.c.s.a_general;
    let everyone = async || {
        let path = format!("/v1/bot/channels/{general}/readers");
        let told: AgentReadersDto = ok(a.c.get(&agent.token, &path).await).await;
        told.everyone
    };
    assert!(everyone().await);
    let ban = "INSERT INTO channel_bans (channel_id, user_id) VALUES ($1, $2)";
    let ban = sqlx::query(ban)
        .bind(general.as_uuid())
        .bind(iris.as_uuid());
    ban.execute(&a.c.pool).await.unwrap();
    assert!(!everyone().await);
    let over = "UPDATE channel_bans SET until = now() - interval '1 minute'";
    sqlx::query(over).execute(&a.c.pool).await.unwrap();
    assert!(everyone().await);
}

/// The place, the owner's own right and the scope, for pages and pictures alike.
#[sqlx::test]
async fn it_makes_and_adds_only_where_it_may_write(pool: PgPool) {
    let a = Agents::new(pool).await;
    let ws = a.ws();
    a.bob_is_staff(&["manage_apps"]).await;
    let agent = a.linked(&a.bob, "Atlas").await;
    let plan = a.c.page(&a.alice, ws, "Plan", None).await;
    let png = plain(Kind::Png);
    // One it wasn't let into is answered word for word like one that never was.
    for nowhere in [plan, DocId::new()] {
        a.is_not_there(a.makes(&agent, nowhere, "x").await).await;
        a.is_not_there(a.sends_picture(&agent, nowhere, png).await)
            .await;
    }
    a.let_in(&a.bob, &agent, plan).await;
    let forbidden = async || {
        for r in [
            a.makes(&agent, plan, "x").await,
            a.sends_picture(&agent, plan, png).await,
        ] {
            refused(r, StatusCode::FORBIDDEN, "forbidden").await;
        }
    };
    forbidden().await;
    a.let_in_to_write(&a.bob, &agent, plan).await;
    // Inside it: a page that's closed, one it only reads, and a folder, which it isn't told of.
    let closed = a.c.page(&a.alice, ws, "Closed", Some(plan)).await;
    a.close(closed, &[a.c.s.bob]).await;
    let folder = a.c.folder(&a.alice, ws, "Folder", Some(plan)).await;
    for hidden in [closed, folder] {
        a.is_not_there(a.makes(&agent, hidden, "x").await).await;
        a.is_not_there(a.sends_picture(&agent, hidden, png).await)
            .await;
    }
    let read = a.c.page(&a.alice, ws, "Read", Some(plan)).await;
    a.let_in(&a.bob, &agent, read).await;
    let r = a.makes(&agent, read, "x").await;
    refused(r, StatusCode::FORBIDDEN, "forbidden").await;
    // Its owner may not write there, or runs no agents for now.
    a.c.for_managers(plan).await;
    forbidden().await;
    let open = a.c.page(&a.alice, ws, "Open", None).await;
    a.let_in_to_write(&a.bob, &agent, open).await;
    let status = a.c.time_out(&a.alice, ws, a.c.s.bob, 10).await;
    assert!(status.is_success());
    for r in [
        a.makes(&agent, open, "x").await,
        a.sends_picture(&agent, open, png).await,
    ] {
        refused(r, StatusCode::FORBIDDEN, "app_disabled").await;
    }
    assert_eq!((a.pages_made().await, a.pictures_kept().await), (0, 0));
}

#[sqlx::test]
async fn a_page_that_says_too_little_or_too_much_isnt_made(pool: PgPool) {
    let a = Agents::new(pool).await;
    let plan = a.c.page(&a.alice, a.ws(), "Plan", None).await;
    let agent = a.linked(&a.bob, "Atlas").await;
    a.let_in_to_write(&a.bob, &agent, plan).await;
    // Never at the top, and never with a word on who sees it.
    for (field, value) in [
        ("parent", Value::Null),
        ("title", json!("")),
        ("everyone", json!(true)),
        ("kind", json!("folder")),
    ] {
        let mut body = a_page(plan, "x");
        body[field] = value;
        let r = a.asks_for_page(&agent, body).await;
        refused(r, StatusCode::BAD_REQUEST, "invalid_request").await;
    }
    // Plan is the first, and so many fit in it, one in the other.
    let mut deepest = plan;
    for _ in 1..MAX_DOC_DEPTH {
        deepest = a.made_page(&agent, deepest, "x").await;
    }
    let r = a.makes(&agent, deepest, "x").await;
    says(r, StatusCode::BAD_REQUEST, "deep").await;
}

/// After a lost answer the same request finds what it made, also two at once.
#[sqlx::test]
async fn a_page_asked_for_twice_is_made_once(pool: PgPool) {
    let a = Agents::new(pool).await;
    let plan = a.c.page(&a.alice, a.ws(), "Plan", None).await;
    let agent = a.linked(&a.bob, "Atlas").await;
    a.let_in_to_write(&a.bob, &agent, plan).await;
    let body = a_page(plan, "x");
    let (one, two) = tokio::join!(
        a.asks_for_page(&agent, body.clone()),
        a.asks_for_page(&agent, body.clone())
    );
    let (one, two): (AgentDocDto, AgentDocDto) = (made(one).await, made(two).await);
    assert_eq!(one, two);
    assert_eq!(a.pages_made().await, 1);
    // Somebody else's request is another one, whatever its id.
    let forge = a.linked(&a.alice, "Forge").await;
    a.let_in_to_write(&a.alice, &forge, plan).await;
    let theirs: AgentDocDto = made(a.asks_for_page(&forge, body.clone()).await).await;
    assert_ne!(theirs.id, one.id);
    // Another agent of Bob's isn't told of a page it doesn't see.
    let elsewhere = a.c.page(&a.alice, a.ws(), "Elsewhere", None).await;
    let quill = a.linked(&a.bob, "Quill").await;
    a.let_in_to_write(&a.bob, &quill, elsewhere).await;
    let mut there = body.clone();
    there["parent"] = json!(elsewhere);
    let r = a.asks_for_page(&quill, there).await;
    says(r, StatusCode::CONFLICT, "gone since, or closed").await;
    // What a person deleted doesn't come back by itself.
    let gone = a.c.deleted(&a.alice, one.id, 0).await;
    assert_eq!(gone, StatusCode::NO_CONTENT);
    let r = a.asks_for_page(&agent, body).await;
    says(r, StatusCode::CONFLICT, "gone since, or closed").await;
    assert_eq!(a.pages_made().await, 2);
}

/// Several agents are no way around what one person may make, nor to the room that's kept for those
/// who manage the workspace.
#[sqlx::test]
async fn its_pages_count_among_its_owners(pool: PgPool) {
    let a = Agents::new(pool).await;
    let plan = a.c.page(&a.alice, a.ws(), "Plan", None).await;
    let (atlas, quill) = (
        a.linked(&a.bob, "Atlas").await,
        a.linked(&a.bob, "Quill").await,
    );
    for agent in [&atlas, &quill] {
        a.let_in_to_write(&a.bob, agent, plan).await;
    }
    a.bob_is_staff(&["manage_apps"]).await;
    a.has_made(a.c.s.bob, MAX_DOCS_EACH - 2).await;
    a.made_page(&atlas, plan, "x").await;
    a.made_page(&quill, plan, "x").await;
    for agent in [&atlas, &quill] {
        let r = a.makes(agent, plan, "x").await;
        says(r, StatusCode::BAD_REQUEST, "a lot of docs").await;
    }
    // An admin goes on by themselves, and their agent doesn't.
    a.role(a.c.s.bob, "admin").await;
    a.made_page(&atlas, plan, "x").await;
    a.has_made(a.c.s.alice, MAX_DOCS - MAX_DOCS_EACH).await;
    let r = a.makes(&atlas, plan, "x").await;
    says(r, StatusCode::BAD_REQUEST, "too many docs").await;
    a.c.page(&a.bob, a.ws(), "By hand", None).await;
}

#[sqlx::test]
async fn an_agent_out_of_pages_or_pictures_hears_when_to_go_on(pool: PgPool) {
    let config = Config {
        bot_limits: Budget {
            new_pages_per_day: 2,
            doc_pictures_per_day: 2,
            ..config().bot_limits
        },
        ..config()
    };
    let a = Agents::with(pool, config).await;
    let plan = a.c.page(&a.alice, a.ws(), "Plan", None).await;
    let agent = a.linked(&a.bob, "Atlas").await;
    a.let_in_to_write(&a.bob, &agent, plan).await;
    a.made_page(&agent, plan, "x").await;
    let _: DocPictureDto = made(a.sends_picture(&agent, plan, plain(Kind::Png)).await).await;
    // One that's refused is one too.
    a.is_not_there(a.makes(&agent, DocId::new(), "x").await)
        .await;
    a.is_not_there(
        a.sends_picture(&agent, DocId::new(), plain(Kind::Png))
            .await,
    )
    .await;
    for (r, limit) in [
        (a.makes(&agent, plan, "x").await, "new pages a day"),
        (
            a.sends_picture(&agent, plan, plain(Kind::Png)).await,
            "pictures in pages a day",
        ),
    ] {
        assert!(r.headers().contains_key("retry-after"));
        says(r, StatusCode::TOO_MANY_REQUESTS, limit).await;
    }
}

/// A page that waits for its turn is asked again when it comes: what let the agent make it may be
/// gone.
#[sqlx::test]
async fn a_page_is_asked_again_when_its_turn_comes(pool: PgPool) {
    let a = Agents::new(pool).await;
    a.bob_is_staff(&["manage_apps"]).await;
    // The first one's token is taken before the last way.
    let atlas = a.linked(&a.bob, "Atlas").await;
    let quill = a.linked(&a.bob, "Quill").await;
    for (way, status, code) in WAYS {
        let plan = a.c.page(&a.alice, a.ws(), "Plan", None).await;
        let agent = if way == "no apps" { &quill } else { &atlas };
        a.let_in_to_write(&a.bob, agent, plan).await;
        let mut tx = a.c.pool.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM workspaces WHERE id = $1 FOR NO KEY UPDATE")
            .bind(a.ws().as_uuid())
            .execute(&mut *tx)
            .await
            .unwrap();
        let ends = async {
            a.c.someone_waits().await;
            a.ends(way, agent, plan).await;
            tx.rollback().await.unwrap();
        };
        let (late, ()) = tokio::join!(a.makes(agent, plan, "late"), ends);
        let (said, text) = (late.status(), late.text().await.unwrap());
        assert_eq!(said, status, "{way}: {text}");
        assert!(text.contains(&format!("\"{code}\"")), "{way}: {text}");
        assert_eq!(a.pages_made().await, 0, "{way}");
    }
}

/// Nothing is kept of a picture whose agent may not add it any more once it's all there.
#[sqlx::test]
async fn a_picture_is_asked_again_once_its_there(pool: PgPool) {
    let a = Agents::new(pool).await;
    a.bob_is_staff(&["manage_apps"]).await;
    let png = plain(Kind::Png);
    // The first one's token is taken before the last way.
    let atlas = a.linked(&a.bob, "Atlas").await;
    let quill = a.linked(&a.bob, "Quill").await;
    for (way, _, code) in WAYS {
        let plan = a.c.page(&a.alice, a.ws(), "Plan", None).await;
        let agent = if way == "no apps" { &quill } else { &atlas };
        a.let_in_to_write(&a.bob, agent, plan).await;
        let mut line = tokio::net::TcpStream::connect(a.c.srv.addr).await.unwrap();
        let head = format!(
            "POST /v1/bot/docs/{plan}/pictures HTTP/1.1\r\nhost: yapp\r\nconnection: close\r\n\
             authorization: Bearer {}\r\ncontent-length: {}\r\n\r\n",
            agent.token,
            png.len()
        );
        line.write_all(head.as_bytes()).await.unwrap();
        let (first, rest) = png.split_at(png.len() / 2);
        line.write_all(first).await.unwrap();
        // Long enough to be let through, and to wait for the rest.
        tokio::time::sleep(Duration::from_millis(500)).await;
        a.ends(way, agent, plan).await;
        line.write_all(rest).await.unwrap();
        let mut said = String::new();
        line.read_to_string(&mut said).await.unwrap();
        assert!(said.contains(&format!("\"{code}\"")), "{way}: {said}");
        assert_eq!(a.pictures_kept().await, 0, "{way}");
    }
}

/// Checked, cleaned and shown as one that a person adds.
#[sqlx::test]
async fn an_agents_picture_is_like_anyones(pool: PgPool) {
    let a = Agents::new(pool).await;
    let (_, mira) = a.c.joined("mira", a.ws(), "member").await;
    let plan = a.c.page(&a.alice, a.ws(), "Plan", None).await;
    let agent = a.linked(&a.bob, "Atlas").await;
    a.let_in_to_write(&a.bob, &agent, plan).await;
    let r = a
        .sends_picture(&agent, plan, b"<svg onload=alert(1)>")
        .await;
    says(r, StatusCode::BAD_REQUEST, "PNG, JPEG, GIF or WebP").await;
    let mut big = plain(Kind::Png).to_vec();
    big.resize(usize::try_from(MAX_AGENT_PICTURE_BYTES).unwrap() + 1, 0);
    let r = a.sends_picture(&agent, plan, &big).await;
    refused(r, StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large").await;
    assert_eq!(a.pictures_kept().await, 0);

    let photo = with_notes(Kind::Jpeg);
    let kept: DocPictureDto = made(a.sends_picture(&agent, plan, &photo).await).await;
    let picture = format!("/v1/docs/{plan}/pictures/{}", kept.id);
    // Those who only read the page get it once the page shows it.
    a.c.for_managers(plan).await;
    let status = async |token: &str| a.c.get(token, &picture).await.status();
    assert_eq!(status(&mira).await, StatusCode::NOT_FOUND);
    let shown = format!("![The harbour]({})", picture_address(kept.id));
    let body = json!({ "request_id": Uuid::now_v7(),
        "changes": [{ "append": { "text": shown } }] });
    let edits = format!("/v1/bot/docs/{plan}/edits");
    let _: Value = ok(a.c.post_json(&agent.token, &edits, &body).await).await;
    let file = a.c.get(&mira, &picture).await;
    assert_eq!(file.status(), StatusCode::OK);
    let file = file.bytes().await.unwrap();
    let place = PLACE.as_bytes();
    assert!(!file.windows(place.len()).any(|part| part == place));
    // By another page's address it isn't there, whatever that page says.
    let other = a.made_page(&agent, plan, &shown).await;
    let elsewhere = format!("/v1/docs/{other}/pictures/{}", kept.id);
    let r = a.c.get(&a.alice, &elsewhere).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    a.close(plan, &[]).await;
    assert_eq!(status(&mira).await, StatusCode::NOT_FOUND);
}

/// An agent asks itself what it may; the apps of people have nothing to do with it.
#[sqlx::test]
async fn making_pages_is_a_feature_that_agents_are_told_of(pool: PgPool) {
    let a = Agents::new(pool).await;
    let agent = a.linked(&a.bob, "Atlas").await;
    let bot =
        a.c.bot_app(&a.alice, "com.example.bot", &["messages:read"], "");
    let bot = bot.await;
    for (token, is_told) in [(&agent.token, true), (&bot.token, false)] {
        let me: Value = ok(a.c.bot_me(token).await).await;
        let features = me["features"].as_array().unwrap();
        for feature in ["agents.pages.v1", "agents.readers.v1"] {
            assert_eq!(features.contains(&json!(feature)), is_told, "{feature}");
        }
    }
}
