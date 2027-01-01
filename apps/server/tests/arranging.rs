//! Putting a community's channels in order in one step (`sections.arrange.v1`, T110): all of
//! it or nothing, on the list its maker began from, and no more than moving them one at a
//! time would do.

#[path = "support/peace.rs"]
mod peace;
#[path = "support/roles.rs"]
mod roles;
#[path = "support/mod.rs"]
mod support;
#[path = "support/voice.rs"]
mod voice;

use std::time::Duration;

use futures_util::StreamExt;
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, error_code};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, SectionId, Switch, UserId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{AuditAction, AuditLogResponse, ListWorkspacesResponse, WorkspaceDto};
use yapp_protocol::sections::{ListedOrder, SectionDto};
use yapp_server::testing::{add_channel_member, insert_channel};

const FEATURES: &str = "sections.v1, sections.arrange.v1";
const LISTENS: &[&str] = &["resume.v1", "directory.v1"];

/// What someone sees: each section's name, none first, and its channels' names.
type Seen = Vec<(String, Vec<String>)>;

fn seen(all: &[(&str, &[&str])]) -> Seen {
    let owned = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect();
    all.iter()
        .map(|(s, c)| ((*s).to_owned(), owned(c)))
        .collect()
}

fn ids(channels: &[ChannelId]) -> Value {
    channels.iter().map(|id| json!({ "id": id })).collect()
}

/// That nothing changes from `from`.
fn same(from: &ListedOrder) -> Value {
    let sections = from.sections.iter();
    let sections = sections.map(|s| json!({ "id": s.id, "channels": ids(&s.channels) }));
    json!({
        "from": from,
        "channels": ids(&from.channels),
        "sections": Value::from_iter(sections),
    })
}

fn push(list: &mut Value, what: Value) {
    list.as_array_mut().unwrap().push(what);
}

impl Ctx {
    async fn send(&self, token: &str, method: Method, path: &str, body: &Value) -> Response {
        let asked = self.http.request(method, self.url(path));
        let asked = asked.header("yapp-features", FEATURES).bearer_auth(token);
        asked.json(body).send().await.unwrap()
    }

    async fn listed(&self, token: &str) -> WorkspaceDto {
        let r = self
            .send(token, Method::GET, "/v1/workspaces", &json!({}))
            .await;
        let all: ListWorkspacesResponse = r.json().await.unwrap();
        let mut all = all.workspaces.into_iter();
        all.find(|w| w.id == self.s.ws_a).unwrap()
    }

    /// What `token` would begin from.
    async fn order(&self, token: &str) -> ListedOrder {
        let ws = self.listed(token).await;
        let placed = |id: &ChannelId| ws.sections.iter().any(|s| s.channels.contains(id));
        let all = ws.channels.iter().filter(|c| c.room.is_none());
        ListedOrder {
            channels: all.map(|c| c.id).filter(|id| !placed(id)).collect(),
            sections: ws.sections,
        }
    }

    async fn seen(&self, token: &str) -> Seen {
        let ws = self.listed(token).await;
        let order = self.order(token).await;
        let name = |id: &ChannelId| {
            let channel = ws.channels.iter().find(|c| c.id == *id);
            channel.expect("only channels they see").name.clone()
        };
        let none = (String::new(), order.channels.iter().map(name).collect());
        let sections = order.sections.iter();
        let sections = sections.map(|s| (s.name.clone(), s.channels.iter().map(name).collect()));
        std::iter::once(none).chain(sections).collect()
    }

    async fn arrange(&self, token: &str, wanted: &Value) -> Response {
        let path = format!("/v1/workspaces/{}/arrangement", self.s.ws_a);
        self.send(token, Method::PUT, &path, wanted).await
    }

    /// [`Self::arrange`], which must work.
    async fn arranged(&self, token: &str, wanted: &Value) {
        let r = self.arrange(token, wanted).await;
        let (status, said) = (r.status(), r.text().await.unwrap());
        assert_eq!(status, StatusCode::NO_CONTENT, "{said}");
    }

    async fn section(&self, token: &str, name: &str, channels: &[ChannelId]) -> SectionId {
        let path = format!("/v1/workspaces/{}/sections", self.s.ws_a);
        let r = self
            .send(token, Method::POST, &path, &json!({ "name": name }))
            .await;
        let id = r.json::<SectionDto>().await.unwrap().id;
        for channel in channels {
            self.place(token, *channel, json!({ "section": id })).await;
        }
        id
    }

    /// Move `channel` by its own route.
    async fn place(&self, token: &str, channel: ChannelId, to: Value) {
        let path = format!("/v1/channels/{channel}/place");
        let r = self.send(token, Method::PUT, &path, &to).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    async fn public(&self, name: &str) -> ChannelId {
        insert_channel(&self.pool, self.s.ws_a, name, "public").await
    }

    async fn private(&self, name: &str, members: &[UserId]) -> ChannelId {
        let channel = insert_channel(&self.pool, self.s.ws_a, name, "private").await;
        for member in members {
            add_channel_member(&self.pool, channel, *member).await;
        }
        channel
    }

    async fn log(&self, token: &str) -> Vec<(AuditAction, String)> {
        let path = format!("/v1/workspaces/{}/audit", self.s.ws_a);
        let log: AuditLogResponse = self.get(token, &path).await.json().await.unwrap();
        let said = |e: yapp_protocol::http::AuditEntryDto| (e.action, e.detail);
        log.entries.into_iter().map(said).collect()
    }

    /// All that arranging can change, as stored.
    async fn stored(&self) -> Vec<String> {
        let sql = "SELECT p::text FROM channel_places p \
                   UNION ALL SELECT s::text FROM channel_sections s \
                   UNION ALL SELECT a.id::text FROM audit_log a ORDER BY 1";
        sqlx::query_scalar(sql).fetch_all(&self.pool).await.unwrap()
    }
}

/// Whether `ws` was told that the list changed before `last`, a message posted after
/// everything asked about.
async fn told_before(ws: &mut Ws, last: &str) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut told = false;
    loop {
        let frame = tokio::time::timeout_at(deadline, ws.next()).await;
        let Some(Ok(Message::Text(text))) = frame.expect("the message in time") else {
            panic!("the connection closed");
        };
        match ServerFrame::decode(&text) {
            Ok(Some(ServerFrame::DirectoryChanged)) => told = true,
            Ok(Some(ServerFrame::MessageCreated { message: m })) if m.body == last => return told,
            _ => {}
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn sections_and_channels_move_in_one_step(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (design, ideas) = (c.public("design").await, c.public("ideas").await);
    let work = c.section(&alice, "Work", &[design, ideas]).await;
    let fun = c.section(&alice, "Fun", &[]).await;
    let (general, private) = (c.s.a_general, c.s.a_private);

    let mut wanted = same(&c.order(&alice).await);
    wanted["channels"] = ids(&[ideas, private]);
    wanted["sections"] = json!([
        { "id": fun, "channels": ids(&[general]) },
        { "id": work, "channels": ids(&[design]) },
    ]);
    c.arranged(&alice, &wanted).await;
    let all = seen(&[
        ("", &["ideas", "private"]),
        ("Fun", &["general"]),
        ("Work", &["design"]),
    ]);
    assert_eq!(c.seen(&alice).await, all);
    let bobs = seen(&[
        ("", &["ideas"]),
        ("Fun", &["general"]),
        ("Work", &["design"]),
    ]);
    assert_eq!(c.seen(&bob).await, bobs);
    // In the log as if moved one at a time.
    let mut log = c.log(&alice).await;
    log.truncate(2);
    log.sort_by(|a, b| a.1.cmp(&b.1));
    let moved = |detail: &str| (AuditAction::ChannelMoved, detail.to_owned());
    assert_eq!(log, [moved("#general to Fun"), moved("#ideas out of Work")]);

    // Saving what's there already is nothing new.
    let before = c.stored().await;
    c.arranged(&alice, &same(&c.order(&alice).await)).await;
    assert_eq!(c.stored().await, before);
}

/// Nothing is deleted this way, left out or named twice, and a failure midway undoes the rest.
#[sqlx::test(migrations = "./migrations")]
async fn all_of_it_is_saved_or_nothing(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let (_, ada) = c.joined("ada", c.s.ws_a, "admin").await;
    let (design, build) = (c.public("design").await, c.public("build").await);
    let work = c.section(&alice, "Work", &[design, build]).await;
    let fun = c.section(&alice, "Fun", &[]).await;
    let from = c.order(&ada).await;
    let before = c.stored().await;

    let (hidden, nowhere) = (c.s.a_private.to_string(), ChannelId::new().to_string());
    let mut said = Vec::new();
    for which in [
        "no channel",
        "no section",
        "a channel twice",
        "a section twice",
        "no such section",
        &c.s.b_general.to_string(),
        &hidden,
        &nowhere,
    ] {
        // Beside what could be saved.
        let mut wanted = same(&from);
        wanted["sections"] = json!([
            { "id": fun, "channels": ids(&[build]) },
            { "id": work, "channels": ids(&[design]) },
        ]);
        let sections = &mut wanted["sections"];
        match which {
            "no channel" => sections[1]["channels"] = json!([]),
            "no section" => sections[1] = json!({ "id": fun, "channels": ids(&[design]) }),
            "a channel twice" => push(&mut wanted["channels"], json!({ "id": design })),
            "a section twice" => push(sections, json!({ "id": work })),
            "no such section" => push(sections, json!({ "id": SectionId::new() })),
            other => push(&mut wanted["channels"], json!({ "id": other })),
        }
        let r = c.arrange(&ada, &wanted).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{which}");
        said.push(r.text().await.unwrap());
        assert_eq!(c.stored().await, before, "{which}");
    }
    assert!(said.iter().all(|s| *s == said[0]), "{said:?}");

    // What's moved last is written to the log last of all.
    let rename = async |from: &str, to: &str| {
        let sql = format!("ALTER TABLE {from} RENAME TO {to}");
        let done = sqlx::raw_sql(sqlx::AssertSqlSafe(sql));
        done.execute(&c.pool).await.unwrap()
    };
    let mut wanted = same(&from);
    wanted["sections"] = json!([
        { "id": fun, "channels": ids(&[build]) },
        { "id": work, "channels": ids(&[design]) },
    ]);
    rename("audit_log", "audit_log_away").await;
    let r = c.arrange(&ada, &wanted).await;
    assert_eq!(r.status(), StatusCode::INTERNAL_SERVER_ERROR);
    rename("audit_log_away", "audit_log").await;
    assert_eq!(c.stored().await, before);
    c.arranged(&ada, &wanted).await;
}

/// Saving on a list that isn't how it is any more changes nothing, so it undoes nobody's work.
#[sqlx::test(migrations = "./migrations")]
async fn what_someone_else_changed_meanwhile_is_never_undone(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let (_, ada) = c.joined("ada", c.s.ws_a, "admin").await;
    let (design, build) = (c.public("design").await, c.public("build").await);
    let work = c.section(&alice, "Work", &[design, build]).await;
    c.section(&alice, "Fun", &[]).await;

    for change in [
        "a move",
        "another section",
        "a section's name",
        "a section's place",
        "a new channel",
        "a deleted section",
    ] {
        let from = c.order(&ada).await;
        let mut wanted = same(&from);
        for list in ["channels", "sections"] {
            wanted[list].as_array_mut().unwrap().reverse();
        }
        let section = format!("/v1/sections/{work}");
        let put = async |path: &str, body: Value| {
            let r = c.send(&alice, Method::PUT, path, &body).await;
            assert_eq!(r.status(), StatusCode::NO_CONTENT);
        };
        match change {
            "a move" => {
                let to = json!({ "section": work, "before": design });
                c.place(&alice, build, to).await;
            }
            "another section" => c.place(&alice, design, json!({})).await,
            "a section's name" => put(&format!("{section}/name"), json!({ "name": "W" })).await,
            "a section's place" => put(&format!("{section}/place"), json!({})).await,
            "a new channel" => drop(c.public("news").await),
            _ => drop(c.send(&alice, Method::DELETE, &section, &json!({})).await),
        }
        let before = c.stored().await;
        let r = c.arrange(&ada, &wanted).await;
        assert_eq!(r.status(), StatusCode::CONFLICT, "{change}");
        assert_eq!(error_code(r).await, "conflict", "{change}");
        assert_eq!(c.stored().await, before, "{change}");
    }

    // Two at the same moment: one of them is told.
    let mut wanted = same(&c.order(&alice).await);
    wanted["channels"].as_array_mut().unwrap().reverse();
    let mut adas = same(&c.order(&ada).await);
    adas["sections"][0]["channels"] = adas["channels"].take();
    adas["channels"] = json!([]);
    let (one, other) = tokio::join!(c.arrange(&alice, &wanted), c.arrange(&ada, &adas));
    let mut both = [one.status(), other.status()];
    both.sort();
    assert_eq!(both, [StatusCode::NO_CONTENT, StatusCode::CONFLICT]);
}

#[sqlx::test(migrations = "./migrations")]
async fn only_those_who_manage_channels_arrange_them_in_one_step(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let (_, mira) = c.joined("mira", c.s.ws_a, "moderator").await;
    let host = c.role(&alice, "Host", &[Switch::ManageChannels]).await;
    for (token, status) in [
        (&bob, StatusCode::FORBIDDEN),
        (&mira, StatusCode::FORBIDDEN),
        (&carol, StatusCode::NOT_FOUND),
    ] {
        let r = c.arrange(token, &same(&ListedOrder::default())).await;
        assert_eq!(r.status(), status);
    }
    // A role that manages channels may, until it's taken, also while they wait their turn.
    assert!(c.give(&alice, c.s.bob, host).await.is_success());
    c.arranged(&bob, &same(&c.order(&bob).await)).await;
    let wanted = same(&c.order(&bob).await);
    let mut taking = c.pool.begin().await.unwrap();
    for sql in [
        "SELECT 1 FROM workspaces WHERE id = $1 FOR NO KEY UPDATE",
        "DELETE FROM member_roles WHERE workspace_id = $1",
    ] {
        let done = sqlx::query(sql).bind(c.s.ws_a.as_uuid());
        done.execute(&mut *taking).await.unwrap();
    }
    let (r, ()) = tokio::join!(c.arrange(&bob, &wanted), async {
        c.someone_waits().await;
        taking.commit().await.unwrap();
    });
    assert_eq!(r.status(), StatusCode::FORBIDDEN);

    // An app that doesn't know it gets what an older server says.
    let path = format!("/v1/workspaces/{}/arrangement", c.s.ws_a);
    let asked = c
        .http
        .put(c.url(&path))
        .header("yapp-features", "sections.v1");
    let r = asked
        .bearer_auth(&alice)
        .json(&wanted)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert_eq!(error_code(r).await, "unknown_endpoint");
}

/// T110: a channel you can't see keeps its place, and nothing says that it's there.
#[sqlx::test(migrations = "./migrations")]
async fn channels_you_cant_see_stay_where_they_are_unmentioned(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (_, ada) = c.joined("ada", c.s.ws_a, "admin").await;
    let [one, two, three] = [
        c.public("one").await,
        c.public("two").await,
        c.public("three").await,
    ];
    let hidden = c.private("hidden", &[c.s.alice]).await;
    let party = c.private("party", &[c.s.alice, c.s.bob]).await;
    let work = c
        .section(&alice, "Work", &[one, hidden, two, party, three])
        .await;
    let board = c.section(&alice, "Board", &[c.s.a_private]).await;

    let from = c.order(&ada).await;
    assert_eq!(from.sections[0].channels, [one, two, three]);
    assert!(from.sections[1].channels.is_empty());
    // What happens to those she can't see is no reason to refuse her.
    c.place(&alice, party, json!({ "section": work, "before": two }))
        .await;
    let mut bobs = c.gateway_with(&bob, LISTENS).await;
    let mut alices = c.gateway_with(&alice, LISTENS).await;
    let mut wanted = same(&from);
    wanted["channels"] = ids(&[c.s.a_general, one]);
    wanted["sections"] = json!([
        { "id": board },
        { "id": work, "channels": ids(&[three, two]) },
    ]);
    c.arranged(&ada, &wanted).await;
    let all = seen(&[
        ("", &["general", "one"]),
        ("Board", &["private"]),
        ("Work", &["hidden", "party", "three", "two"]),
    ]);
    assert_eq!(c.seen(&alice).await, all);
    c.say(&alice, c.s.a_general, "first").await;
    assert!(told_before(&mut bobs, "first").await);
    assert!(told_before(&mut alices, "first").await);

    // Only those who see what changed are told that something did.
    let mut wanted = same(&c.order(&alice).await);
    wanted["sections"][1]["channels"] = ids(&[party, three, two, hidden]);
    c.arranged(&alice, &wanted).await;
    c.say(&alice, c.s.a_general, "second").await;
    assert!(told_before(&mut alices, "second").await);
    assert!(!told_before(&mut bobs, "second").await);
    let adas = c.log(&ada).await;
    assert!(
        adas.iter().all(|(_, said)| !said.contains("hidden")),
        "{adas:?}"
    );
}

/// What one request may ask is bounded, before anything is looked up.
#[sqlx::test(migrations = "./migrations")]
async fn there_is_only_so_much_in_one_step(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let carol = c.login("carol").await;
    let many = |n: usize, one: &dyn Fn() -> Value| Value::from_iter((0..n).map(|_| one()));
    let channels = many(501, &|| json!({ "id": ChannelId::new() }));
    let sections = many(51, &|| json!({ "id": SectionId::new() }));
    for (list, all) in [("channels", channels), ("sections", sections)] {
        let mut wanted = same(&ListedOrder::default());
        wanted[list] = all;
        let r = c.arrange(&carol, &wanted).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{list}");
        assert!(r.text().await.unwrap().contains("at most"), "{list}");
    }
    let mut wanted = same(&ListedOrder::default());
    wanted["from"] = json!({ "channels": many(20_000, &|| json!(ChannelId::new())) });
    let r = c.arrange(&carol, &wanted).await;
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
}
