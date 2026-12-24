//! Channels in sections (docs/plans/2026-12-22-channel-sections.md): those who manage
//! channels name sections and order them and their channels; everyone sees the ones they
//! have a channel in, and nothing about channels they can't see (T110).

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
use support::{Ctx, Ws, error_code, next_matching};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, SectionId, Switch, UserId, WorkspaceId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{AuditAction, AuditLogResponse, ListWorkspacesResponse, WorkspaceDto};
use yapp_protocol::sections::{MAX_SECTIONS, SectionDto};
use yapp_server::testing::{add_channel_member, insert_channel};

const LISTENS: &[&str] = &["resume.v1", "directory.v1"];

/// A section as someone sees it: its name and its channels' names.
type Seen = (String, Vec<String>);

fn seen(name: &str, channels: &[&str]) -> Seen {
    let channels = channels.iter().map(|c| (*c).to_owned()).collect();
    (name.to_owned(), channels)
}

impl Ctx {
    /// A request from an app that speaks `sections.v1`.
    async fn send(&self, token: &str, method: Method, path: &str, body: Option<Value>) -> Response {
        let mut request = self
            .http
            .request(method, self.url(path))
            .header("yapp-features", "sections.v1")
            .bearer_auth(token);
        if let Some(body) = body {
            request = request.json(&body);
        }
        request.send().await.unwrap()
    }

    async fn make_section(&self, token: &str, ws: WorkspaceId, name: &str) -> Response {
        let path = format!("/v1/workspaces/{ws}/sections");
        let body = json!({ "name": name });
        self.send(token, Method::POST, &path, Some(body)).await
    }

    async fn section(&self, token: &str, name: &str) -> SectionId {
        let r = self.make_section(token, self.s.ws_a, name).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<SectionDto>().await.unwrap().id
    }

    async fn put_channel(
        &self,
        token: &str,
        channel: ChannelId,
        section: Option<SectionId>,
        before: Option<ChannelId>,
    ) -> Response {
        let path = format!("/v1/channels/{channel}/place");
        let mut body = json!({});
        if let Some(section) = section {
            body["section"] = json!(section);
        }
        if let Some(before) = before {
            body["before"] = json!(before);
        }
        self.send(token, Method::PUT, &path, Some(body)).await
    }

    /// [`Self::put_channel`], which must work.
    async fn put(
        &self,
        token: &str,
        channel: ChannelId,
        section: Option<SectionId>,
        before: Option<ChannelId>,
    ) {
        let r = self.put_channel(token, channel, section, before).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    async fn put_section(
        &self,
        token: &str,
        section: SectionId,
        before: Option<SectionId>,
    ) -> StatusCode {
        let path = format!("/v1/sections/{section}/place");
        let body = match before {
            Some(before) => json!({ "before": before }),
            None => json!({}),
        };
        self.send(token, Method::PUT, &path, Some(body))
            .await
            .status()
    }

    async fn listed(&self, token: &str) -> WorkspaceDto {
        let r = self.send(token, Method::GET, "/v1/workspaces", None).await;
        let all: ListWorkspacesResponse = r.json().await.unwrap();
        let mut all = all.workspaces.into_iter();
        all.find(|w| w.id == self.s.ws_a).unwrap()
    }

    /// The sections `token` is told of.
    async fn sections(&self, token: &str) -> Vec<Seen> {
        let ws = self.listed(token).await;
        let name = |id: &ChannelId| {
            let channel = ws.channels.iter().find(|c| c.id == *id);
            channel.expect("only channels they see").name.clone()
        };
        ws.sections
            .iter()
            .map(|s| (s.name.clone(), s.channels.iter().map(name).collect()))
            .collect()
    }

    /// Every channel `token` sees, in the order listed.
    async fn flat(&self, token: &str) -> Vec<String> {
        let channels = self.listed(token).await.channels;
        channels.into_iter().map(|c| c.name).collect()
    }

    async fn public(&self, name: &str) -> ChannelId {
        insert_channel(&self.pool, self.s.ws_a, name, "public").await
    }

    /// A private channel with only `members` in it.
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
}

/// Wait to be told that the list changed.
async fn told(ws: &mut Ws) {
    next_matching(ws, "directory.changed", |f| {
        matches!(f, ServerFrame::DirectoryChanged).then_some(())
    })
    .await;
}

/// Whether `ws` was told that the list changed by the time something it surely hears of
/// has arrived: `last` is a message posted after everything asked about.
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
async fn channels_are_arranged_in_sections_for_everyone(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let general = c.s.a_general;
    let (design, build) = (c.public("design").await, c.public("build").await);
    let _music = c.public("music").await;
    assert_eq!(c.flat(&bob).await, ["general", "design", "build", "music"]);
    assert!(c.sections(&bob).await.is_empty());

    let mut bobs = c.gateway_with(&bob, LISTENS).await;
    let work = c.section(&alice, " Work ").await;
    let fun = c.section(&alice, "Hanging out").await;
    c.put(&alice, design, Some(work), None).await;
    told(&mut bobs).await;
    c.put(&alice, build, Some(work), Some(design)).await;
    c.put(&alice, general, Some(fun), None).await;

    let everyone = [
        seen("Work", &["build", "design"]),
        seen("Hanging out", &["general"]),
    ];
    assert_eq!(c.sections(&bob).await, everyone);
    assert_eq!(
        c.flat(&bob).await,
        ["music", "build", "design", "general"],
        "those in no section first, then section by section"
    );

    // Sections move too.
    let status = c.put_section(&alice, fun, Some(work)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let names = async || {
        let sections = c.sections(&bob).await;
        sections.into_iter().map(|(n, _)| n).collect::<Vec<_>>()
    };
    assert_eq!(names().await, ["Hanging out", "Work"]);
    let status = c.put_section(&alice, fun, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(names().await, ["Work", "Hanging out"]);

    // And a channel within its section, or out of it.
    c.put(&alice, build, Some(work), None).await;
    assert_eq!(
        c.sections(&bob).await[0],
        seen("Work", &["design", "build"])
    );
    c.put(&alice, design, None, None).await;
    assert_eq!(c.sections(&bob).await[0], seen("Work", &["build"]));
    assert_eq!(c.flat(&bob).await[..2], ["music", "design"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn channels_in_no_section_have_an_order_too_and_new_ones_come_last(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let music = c.public("music").await;
    c.put(&alice, music, None, Some(c.s.a_general)).await;
    c.public("later").await;
    assert_eq!(
        c.flat(&alice).await,
        ["music", "general", "private", "later"]
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_deleted_section_leaves_its_channels(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (design, build) = (c.public("design").await, c.public("build").await);
    let work = c.section(&alice, "Work").await;
    c.put(&alice, build, Some(work), None).await;
    c.put(&alice, design, Some(work), None).await;
    let path = format!("/v1/sections/{work}");
    let r = c.send(&alice, Method::DELETE, &path, None).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert!(c.sections(&bob).await.is_empty());
    assert_eq!(c.flat(&bob).await, ["general", "build", "design"]);
    let r = c.send(&alice, Method::DELETE, &path, None).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "gone");
}

#[sqlx::test(migrations = "./migrations")]
async fn only_those_who_manage_channels_arrange_them(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let general = c.s.a_general;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let (_, mira) = c.joined("mira", ws, "moderator").await;
    let (ada_id, ada) = c.joined("ada", ws, "admin").await;
    let work = c.section(&ada, "Work").await;
    c.put(&ada, general, Some(work), None).await;

    let rename = format!("/v1/sections/{work}/name");
    let name = || Some(json!({ "name": "Play" }));
    for (who, says) in [
        (&bob, StatusCode::FORBIDDEN),
        (&mira, StatusCode::FORBIDDEN),
        (&carol, StatusCode::NOT_FOUND),
    ] {
        assert_eq!(c.make_section(who, ws, "Mine").await.status(), says);
        let r = c.send(who, Method::PUT, &rename, name()).await;
        assert_eq!(r.status(), says);
        assert_eq!(c.put_section(who, work, None).await, says);
        let r = c.put_channel(who, general, None, None).await;
        assert_eq!(r.status(), says);
        let path = format!("/v1/sections/{work}");
        assert_eq!(
            c.send(who, Method::DELETE, &path, None).await.status(),
            says
        );
    }
    // Not while timed out either.
    assert!(c.time_out(&alice, ws, ada_id, 5).await.is_success());
    let r = c.send(&ada, Method::PUT, &rename, name()).await;
    assert_eq!(error_code(r).await, "timed_out");
    let r = c.put_channel(&ada, general, None, None).await;
    assert_eq!(error_code(r).await, "timed_out");
    assert_eq!(c.sections(&bob).await, [seen("Work", &["general"])]);
}

#[sqlx::test(migrations = "./migrations")]
async fn what_has_no_place_is_refused(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    let ws = c.s.ws_a;
    let work = c.section(&alice, "Work").await;
    for name in ["", "  ", "two\nlines", &"x".repeat(41)] {
        let r = c.make_section(&alice, ws, name).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{name:?}");
    }

    // Another workspace's section or channel, and one not where it's said to be.
    let r = c.make_section(&carol, c.s.ws_b, "Theirs").await;
    let theirs = r.json::<SectionDto>().await.unwrap().id;
    let general = c.s.a_general;
    let music = c.public("music").await;
    for (section, before) in [
        (Some(theirs), None),
        (Some(SectionId::new()), None),
        (None, Some(c.s.b_general)),
        (None, Some(ChannelId::new())),
        (Some(work), Some(music)),
    ] {
        let r = c.put_channel(&alice, general, section, before).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{section:?} {before:?}");
    }
    assert_eq!(
        c.put_section(&alice, work, Some(theirs)).await,
        StatusCode::NOT_FOUND
    );

    // Temporary rooms and conversations keep their places.
    let r = c
        .http
        .post(c.url(&format!("/v1/workspaces/{ws}/rooms")))
        .header("yapp-features", "rooms.v1")
        .bearer_auth(&alice)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    let room: Value = r.json().await.unwrap();
    let room: ChannelId = room["channel"]["id"].as_str().unwrap().parse().unwrap();
    let r = c.put_channel(&alice, room, Some(work), None).await;
    assert_eq!(error_code(r).await, "invalid_request");
    let r = c.put_channel(&alice, general, None, Some(room)).await;
    assert_eq!(
        r.status(),
        StatusCode::NOT_FOUND,
        "nothing goes after rooms"
    );
    let r = c
        .post_json(&alice, "/v1/dms", &json!({ "user_ids": [c.s.bob] }))
        .await;
    assert!(r.status().is_success(), "{}", r.status());
    let dm: Value = r.json().await.unwrap();
    let dm: ChannelId = dm["direct"]["id"].as_str().unwrap().parse().unwrap();
    let r = c.put_channel(&alice, dm, Some(work), None).await;
    assert_eq!(error_code(r).await, "invalid_request");
    c.put(&alice, music, Some(work), None).await;
    assert_eq!(
        c.listed(&alice).await.channels.last().unwrap().id,
        room,
        "after every section"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn there_are_only_so_many_sections(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    sqlx::query(
        "INSERT INTO channel_sections (id, workspace_id, name, position) \
         SELECT gen_random_uuid(), $1, 'S', n FROM generate_series(1, $2) n",
    )
    .bind(c.s.ws_a.as_uuid())
    .bind(i32::try_from(MAX_SECTIONS).unwrap())
    .execute(&c.pool)
    .await
    .unwrap();
    let r = c.make_section(&alice, c.s.ws_a, "One more").await;
    assert_eq!(error_code(r).await, "invalid_request");
}

/// T110: a section holding only channels someone can't see isn't there for them, and its
/// size and order say nothing of the ones they can't see in it.
#[sqlx::test(migrations = "./migrations")]
async fn a_section_says_nothing_of_channels_you_cant_see(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (ada_id, ada) = c.joined("ada", ws, "admin").await;
    let (_, mira) = c.joined("mira", ws, "moderator").await;
    let (design, build) = (c.public("design").await, c.public("build").await);
    let layoffs = c.private("layoffs", &[c.s.alice]).await;
    let party = c.private("party", &[c.s.alice, c.s.bob]).await;
    let work = c.section(&alice, "Work").await;
    let board = c.section(&alice, "Board").await;
    c.section(&alice, "Empty").await;
    for channel in [design, layoffs, build] {
        c.put(&alice, channel, Some(work), None).await;
    }
    c.put(&alice, c.s.a_private, Some(board), None).await;
    c.put(&alice, party, Some(board), None).await;

    // Someone in party has Board, with one channel; someone who isn't hasn't it at all.
    let public = seen("Work", &["design", "build"]);
    assert_eq!(
        c.sections(&bob).await,
        [public.clone(), seen("Board", &["party"])]
    );
    assert_eq!(c.sections(&mira).await, std::slice::from_ref(&public));
    // Someone who manages channels sees every section, and can't tell one with hidden
    // channels from one with none.
    assert_eq!(
        c.sections(&ada).await,
        [public.clone(), seen("Board", &[]), seen("Empty", &[])]
    );

    // What they can't see is answered as what isn't there, wherever it's named.
    let nowhere = ChannelId::new();
    for hidden in [layoffs, nowhere] {
        let mut said = Vec::new();
        for r in [
            c.put_channel(&ada, hidden, Some(board), None).await,
            c.put_channel(&ada, design, Some(work), Some(hidden)).await,
        ] {
            assert_eq!(r.status(), StatusCode::NOT_FOUND);
            said.push(r.text().await.unwrap());
        }
        let r = c.put_channel(&ada, nowhere, None, None).await;
        let nothing = r.text().await.unwrap();
        assert!(said.iter().all(|s| *s == nothing), "{said:?}");
    }
    // Moving past it works as if it weren't there, and it stays in its section.
    c.put(&ada, build, Some(work), Some(design)).await;
    assert_eq!(
        c.sections(&ada).await[0],
        seen("Work", &["build", "design"])
    );
    assert_eq!(
        c.sections(&alice).await[0],
        seen("Work", &["build", "design", "layoffs"])
    );

    // Once they're let in, it's in its place.
    let path = format!("/v1/channels/{layoffs}/members/{ada_id}");
    let r = c.send(&alice, Method::PUT, &path, None).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        c.sections(&ada).await[0],
        seen("Work", &["build", "design", "layoffs"])
    );
}

/// T110: neither does being told that something changed.
#[sqlx::test(migrations = "./migrations")]
async fn only_those_who_see_it_hear_of_a_change(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let general = c.s.a_general;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (_, ada) = c.joined("ada", ws, "admin").await;
    let board = c.section(&alice, "Board").await;
    let mut bobs = c.gateway_with(&bob, LISTENS).await;
    let mut adas = c.gateway_with(&ada, LISTENS).await;

    // A channel neither can read goes into a section Bob isn't shown.
    c.put(&alice, c.s.a_private, Some(board), None).await;
    c.say(&alice, general, "one").await;
    assert!(!told_before(&mut bobs, "one").await);
    assert!(!told_before(&mut adas, "one").await);
    // The section's own name is news to those who manage channels only.
    let path = format!("/v1/sections/{board}/name");
    let body = Some(json!({ "name": "Leads" }));
    let r = c.send(&alice, Method::PUT, &path, body).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    c.say(&alice, general, "two").await;
    assert!(!told_before(&mut bobs, "two").await);
    assert!(told_before(&mut adas, "two").await);

    // Ada moves a channel to where it is already, as far as she can see: she hears the
    // same whether or not one she can't see was in between.
    let (plain, hiding) = (c.section(&alice, "Plain").await, board);
    let (first, second) = (c.public("first").await, c.public("second").await);
    c.put(&alice, first, Some(plain), None).await;
    c.put(&alice, second, Some(hiding), Some(c.s.a_private))
        .await;
    c.say(&alice, general, "three").await;
    told_before(&mut adas, "three").await;
    for (channel, section, last) in [(first, plain, "four"), (second, hiding, "five")] {
        c.put(&ada, channel, Some(section), None).await;
        c.say(&alice, general, last).await;
        assert!(told_before(&mut adas, last).await, "{last}");
    }
}

/// T110: nor does the audit log.
#[sqlx::test(migrations = "./migrations")]
async fn the_log_keeps_sections_to_those_who_see_them(pool: PgPool) {
    use AuditAction::{ChannelMoved, SectionCreated, SectionDeleted, SectionRenamed};
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let alice = c.login("alice").await;
    let (_, ada) = c.joined("ada", ws, "admin").await;
    let (_, mira) = c.joined("mira", ws, "moderator").await;
    let board = c.section(&alice, "Board").await;
    c.put(&alice, c.s.a_private, Some(board), None).await;
    c.put(&alice, c.s.a_general, Some(board), None).await;
    // Moving within a section isn't worth an entry.
    c.put(&alice, c.s.a_general, Some(board), Some(c.s.a_private))
        .await;
    c.put(&alice, c.s.a_general, None, None).await;
    let path = format!("/v1/sections/{board}/name");
    let body = Some(json!({ "name": "Leads" }));
    let r = c.send(&alice, Method::PUT, &path, body).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let path = format!("/v1/sections/{board}");
    c.send(&alice, Method::DELETE, &path, None).await;

    let entry = |action, detail: &str| (action, detail.to_owned());
    let general = [
        entry(ChannelMoved, "#general out of Board"),
        entry(ChannelMoved, "#general to Board"),
    ];
    let of_sections = [
        entry(SectionDeleted, "Leads"),
        entry(SectionRenamed, "Board to Leads"),
    ];
    let made = entry(SectionCreated, "Board");
    assert_eq!(
        c.log(&alice).await,
        [
            &of_sections[..],
            &general[..],
            &[entry(ChannelMoved, "#private to Board"), made.clone()],
        ]
        .concat()
    );
    assert_eq!(
        c.log(&ada).await,
        [&of_sections[..], &general[..], &[made]].concat(),
        "not the channel she can't read"
    );
    assert_eq!(c.log(&mira).await, general, "nor sections she isn't shown");
}

/// Managing channels can come with a custom role, and goes with it (T105): what someone may
/// arrange, which sections they're told of and what they read of them in the log.
#[sqlx::test(migrations = "./migrations")]
async fn a_role_that_manages_channels_arranges_them(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let general = c.s.a_general;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let reads = c.role(&alice, "Reader", &[Switch::ReadAuditLog]).await;
    let arranges = c.role(&alice, "Host", &[Switch::ManageChannels]).await;
    assert!(c.give(&alice, c.s.bob, reads).await.is_success());
    let empty = c.section(&alice, "Board").await;
    assert!(c.sections(&bob).await.is_empty());
    let r = c.make_section(&bob, ws, "Work").await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let of_sections = |log: Vec<(AuditAction, String)>| {
        log.into_iter()
            .filter(|(action, _)| *action == AuditAction::SectionCreated)
            .count()
    };
    assert_eq!(of_sections(c.log(&bob).await), 0);

    let mut bobs = c.gateway_with(&bob, LISTENS).await;
    assert!(c.give(&alice, c.s.bob, arranges).await.is_success());
    told(&mut bobs).await;
    assert_eq!(c.sections(&bob).await, [seen("Board", &[])]);
    assert_eq!(of_sections(c.log(&bob).await), 1);
    let work = c.section(&bob, "Work").await;
    told(&mut bobs).await;
    c.put(&bob, general, Some(work), None).await;
    let status = c.put_section(&bob, work, Some(empty)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let both = [seen("Work", &["general"]), seen("Board", &[])];
    assert_eq!(c.sections(&bob).await, both);

    // It opens no private channel, nor says one is there.
    c.put(&alice, c.s.a_private, Some(empty), None).await;
    assert_eq!(c.sections(&bob).await, both);
    let r = c.put_channel(&bob, c.s.a_private, None, None).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);

    assert!(c.take(&alice, c.s.bob, arranges).await.is_success());
    assert_eq!(c.sections(&bob).await, [seen("Work", &["general"])]);
    assert_eq!(of_sections(c.log(&bob).await), 0);
    let r = c.put_channel(&bob, general, None, None).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        c.put_section(&bob, empty, None).await,
        StatusCode::NOT_FOUND
    );
}

/// What someone may do is read once it's their turn: a role taken while they wait counts.
#[sqlx::test(migrations = "./migrations")]
async fn a_role_taken_meanwhile_arranges_nothing(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let host = c.role(&alice, "Host", &[Switch::ManageChannels]).await;
    let work = c.section(&alice, "Work").await;
    c.put(&alice, c.s.a_general, Some(work), None).await;
    for change in ["a new section", "a section's place", "a channel's place"] {
        assert!(c.give(&alice, c.s.bob, host).await.is_success());
        let mut taking = c.pool.begin().await.unwrap();
        for sql in [
            "SELECT 1 FROM workspaces WHERE id = $1 FOR NO KEY UPDATE",
            "DELETE FROM member_roles WHERE workspace_id = $1",
        ] {
            let done = sqlx::query(sql).bind(c.s.ws_a.as_uuid());
            done.execute(&mut *taking).await.unwrap();
        }
        let asking = async {
            match change {
                "a new section" => c.make_section(&bob, c.s.ws_a, "Mine").await.status(),
                "a section's place" => c.put_section(&bob, work, None).await,
                _ => {
                    let r = c.put_channel(&bob, c.s.a_general, None, None).await;
                    r.status()
                }
            }
        };
        let (answer, ()) = tokio::join!(asking, async {
            c.someone_waits().await;
            taking.commit().await.unwrap();
        });
        assert_eq!(answer, StatusCode::FORBIDDEN, "{change}");
    }
    assert_eq!(c.sections(&alice).await, [seen("Work", &["general"])]);
}

/// T100, T110: someone kept out of a channel learns nothing of it by way of its section,
/// whether or not they manage channels.
#[sqlx::test(migrations = "./migrations")]
async fn a_section_says_nothing_of_a_channel_youre_kept_out_of(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let ws = c.s.ws_a;
    let general = c.s.a_general;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (ada_id, ada) = c.joined("ada", ws, "admin").await;
    let (design, build) = (c.public("design").await, c.public("build").await);
    let (work, board) = (
        c.section(&alice, "Work").await,
        c.section(&alice, "Board").await,
    );
    c.put(&alice, design, Some(work), None).await;
    c.put(&alice, build, Some(board), None).await;
    for who in [c.s.bob, ada_id] {
        let path = format!("/v1/channels/{build}/bans/{who}");
        let body = json!({ "minutes": null, "reason": "" });
        let r = c.ask(&alice, Method::PUT, &path, &body).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }
    let works = seen("Work", &["design"]);
    assert_eq!(c.sections(&bob).await, std::slice::from_ref(&works));
    assert_eq!(
        c.sections(&ada).await,
        [works, seen("Board", &[])],
        "as one that's empty"
    );
    assert_eq!(c.flat(&bob).await, ["general", "design"]);

    // Naming it, or going before it, is answered as one that isn't there.
    for (channel, section, before) in [
        (build, None, None),
        (design, Some(board), Some(build)),
        (ChannelId::new(), None, None),
    ] {
        let r = c.put_channel(&ada, channel, section, before).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
    }
    // Where it goes is no news to them, live or in the log.
    let mut bobs = c.gateway_with(&bob, LISTENS).await;
    let mut adas = c.gateway_with(&ada, LISTENS).await;
    c.put(&alice, build, Some(work), Some(design)).await;
    c.put(&alice, build, None, Some(general)).await;
    c.say(&alice, general, "moved").await;
    assert!(!told_before(&mut bobs, "moved").await);
    assert!(!told_before(&mut adas, "moved").await);
    let moves = c.log(&ada).await.into_iter();
    let moves = moves.filter(|(action, _)| *action == AuditAction::ChannelMoved);
    let moves: Vec<_> = moves.map(|(_, detail)| detail).collect();
    assert_eq!(moves, ["#design to Work"]);
}

/// An app from before sections gets the flat list it had, and no routes it doesn't know.
#[sqlx::test(migrations = "./migrations")]
async fn older_apps_keep_a_flat_list(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let design = c.public("design").await;
    let work = c.section(&alice, "Work").await;
    c.put(&alice, design, Some(work), None).await;
    let r = c.get(&alice, "/v1/workspaces").await;
    let list: Value = r.json().await.unwrap();
    let ws = &list["workspaces"][0];
    assert!(ws.get("sections").is_none(), "{ws}");
    let names: Vec<_> = ws["channels"].as_array().unwrap().iter().collect();
    assert_eq!(names.len(), 3, "every channel, once");
    let path = format!("/v1/workspaces/{}/sections", c.s.ws_a);
    let r = c.post_json(&alice, &path, &json!({ "name": "Work" })).await;
    assert_eq!(error_code(r).await, "unknown_endpoint");
}
