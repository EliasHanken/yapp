//! Keeping someone out of one channel (`channel.bans.v1`, T100): it holds however they'd
//! get in and at every door, from the moment it's done, for a bot as for a person; they
//! are told where and until when, never by whom; it ends by itself or when it's lifted.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/bot_gateway.rs"]
mod bot_ws;
#[path = "support/media.rs"]
mod media;
#[path = "support/peace.rs"]
mod peace;
#[path = "support/roles.rs"]
mod role_support;
#[path = "support/mod.rs"]
mod support;
#[path = "support/voice.rs"]
mod voice;

use std::time::Duration;

use app_support::{SCOPES, manifest_for};
use futures_util::StreamExt;
use media::{Asked, FakeMedia, eventually};
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, error_code, next_matching};
use uuid::Uuid;
use yapp_domain::{AppId, ChannelId, ClientMessageId, MessageId, Switch, UserId};
use yapp_protocol::apps::{BotTokenResponse, InstallAppResponse, RegisterAppResponse};
use yapp_protocol::bot_gateway::BotServerFrame;
use yapp_protocol::channel_bans::{ChannelBanDto, ChannelBansResponse, KeptOutDto};
use yapp_protocol::events::Event;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{
    AttachmentDto, AuditAction, AuditLogResponse, CreateInviteResponse, ListWorkspacesResponse,
    MessageDto, WorkspaceDto,
};
use yapp_protocol::roles::BuiltInRole;
use yapp_protocol::webhooks::WebhookCreatedResponse;
use yapp_server::app::Config;
use yapp_server::apps::delivery::DeliveryConfig;
use yapp_server::apps::limits::Budget;
use yapp_server::channel_bans::forget_ended;
use yapp_server::testing::{add_channel_member, add_member, insert_channel};

/// What an app from before channel bans says it speaks.
const OLDER: &[&str] = &["resume.v1", "directory.v1", "voice.v1"];
const FOREVER: Value = Value::Null;

/// Room to try every door.
fn busy() -> Config {
    Config {
        sends_per_user: (10_000, Duration::from_secs(1)),
        changes: (10_000, Duration::from_secs(1)),
        ..Config::default()
    }
}

/// [`busy`], for bots too, with their events on their way at once.
fn with_bots() -> Config {
    Config {
        delivery: DeliveryConfig {
            poll: Duration::from_millis(50),
            development: true,
            ..DeliveryConfig::default()
        },
        bot_limits: Budget {
            channel_writes_per_second: 1_000,
            ..Budget::default()
        },
        ..busy()
    }
}

impl Ctx {
    /// An app of `developer`'s that is told of new messages, which any admin may install.
    async fn shared_app(&self, developer: &str) -> AppId {
        let events = "events = [\"message.created\"]\n";
        let toml = manifest_for("com.example.poll", "1.0.0", &SCOPES, events);
        let r = self.register(developer, &toml).await;
        let app: RegisterAppResponse = r.json().await.unwrap();
        let shared = json!({ "shared": true });
        let r = self.patch_app(developer, app.app.id, shared).await;
        assert_eq!(r.status(), StatusCode::OK);
        app.app.id
    }

    /// The messages the bot with `token` is told of, until nothing more comes.
    async fn bot_heard(&self, token: &str) -> Vec<MessageId> {
        let mut events = bot_ws::gateway(self, token).await;
        let mut heard = Vec::new();
        while let Some(frame) = bot_ws::next(&mut events, Duration::from_millis(500)).await {
            if let BotServerFrame::Event { event } = frame {
                if let Event::MessageCreated(m) = &event.event {
                    heard.push(m.message.id);
                }
                bot_ws::ack(&mut events, event.delivery_id).await;
            }
        }
        heard
    }

    async fn bot_says(&self, token: &str, channel: ChannelId) -> StatusCode {
        let body = json!({ "client_message_id": Uuid::now_v7(), "body": "beep" });
        let path = format!("/v1/bot/channels/{channel}/messages");
        self.post_json(token, &path, &body).await.status()
    }

    async fn made_admin(&self, owner: &str, who: UserId) {
        let path = format!("/v1/workspaces/{}/members/{who}/role", self.s.ws_a);
        let admin = json!({ "role": "admin" });
        let r = self.ask(owner, Method::PUT, &path, &admin).await;
        assert_eq!(r.status(), StatusCode::OK, "says what went");
    }

    async fn keep_out(&self, token: &str, ch: ChannelId, who: UserId, minutes: Value) -> Response {
        let body = json!({ "minutes": minutes, "reason": "spam" });
        let path = format!("/v1/channels/{ch}/bans/{who}");
        self.ask(token, Method::PUT, &path, &body).await
    }

    /// Keep `who` out until it's lifted, and see it done.
    async fn kept(&self, token: &str, ch: ChannelId, who: UserId) {
        let r = self.keep_out(token, ch, who, FOREVER).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    async fn let_in(&self, token: &str, ch: ChannelId, who: UserId) -> StatusCode {
        let path = format!("/v1/channels/{ch}/bans/{who}");
        let r = self.ask(token, Method::DELETE, &path, &json!({})).await;
        r.status()
    }

    async fn bans(&self, token: &str, ch: ChannelId) -> Response {
        let path = format!("/v1/channels/{ch}/bans");
        self.ask(token, Method::GET, &path, &json!({})).await
    }

    async fn banned(&self, token: &str, ch: ChannelId) -> Vec<ChannelBanDto> {
        let r = self.bans(token, ch).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<ChannelBansResponse>().await.unwrap().bans
    }

    async fn reads(&self, token: &str, ch: ChannelId) -> bool {
        let path = format!("/v1/channels/{ch}/messages");
        match self.get(token, &path).await.status() {
            StatusCode::OK => true,
            StatusCode::NOT_FOUND => false,
            other => panic!("{other}"),
        }
    }

    /// Workspace A as `token`'s app is told of it.
    async fn workspace(&self, token: &str) -> WorkspaceDto {
        let path = "/v1/workspaces";
        let r = self.ask(token, Method::GET, path, &json!({})).await;
        let list: ListWorkspacesResponse = r.json().await.unwrap();
        let ws = self.s.ws_a;
        list.workspaces.into_iter().find(|w| w.id == ws).unwrap()
    }

    async fn lists(&self, token: &str, ch: ChannelId) -> bool {
        let ws = self.workspace(token).await;
        ws.channels.iter().any(|c| c.id == ch)
    }

    async fn says(&self, token: &str, ch: ChannelId, body: Value) -> MessageDto {
        let mut body = body;
        body["client_message_id"] = json!(ClientMessageId::new());
        let path = format!("/v1/channels/{ch}/messages");
        let r = self.ask(token, Method::POST, &path, &body).await;
        assert_eq!(r.status(), StatusCode::CREATED, "{:?}", r.text().await);
        r.json().await.unwrap()
    }

    /// What the audit log says of channel bans as `token` reads it, oldest first.
    async fn ban_log(&self, token: &str) -> Vec<(AuditAction, UserId, String)> {
        let path = format!("/v1/workspaces/{}/audit", self.s.ws_a);
        let log: AuditLogResponse = self.get(token, &path).await.json().await.unwrap();
        let ours = [AuditAction::ChannelBanAdded, AuditAction::ChannelBanLifted];
        let entries = log.entries.into_iter().rev();
        entries
            .filter(|e| ours.contains(&e.action))
            .map(|e| (e.action, e.target.unwrap().id, e.detail))
            .collect()
    }

    /// The time `who`'s ban had is over.
    async fn time_passes(&self, who: UserId) {
        sqlx::query(
            "UPDATE channel_bans SET until = now() - interval '1 second' WHERE user_id = $1",
        )
        .bind(who.as_uuid())
        .execute(&self.pool)
        .await
        .unwrap();
    }
}

impl Ctx {
    /// What comes of `request`, which waits for `channel` while `who` is kept out of it.
    async fn kept_out_meanwhile<T>(
        &self,
        channel: ChannelId,
        who: UserId,
        request: impl Future<Output = T>,
    ) -> T {
        let mut tx = self.pool.begin().await.unwrap();
        for sql in [
            "SELECT 1 FROM channels c, users u WHERE c.id = $1 AND u.id = $2 FOR UPDATE OF c",
            "INSERT INTO channel_bans (channel_id, user_id) VALUES ($1, $2)",
        ] {
            let done = sqlx::query(sql).bind(channel.as_uuid()).bind(who.as_uuid());
            done.execute(&mut *tx).await.unwrap();
        }
        let keeping_out = async {
            self.someone_waits().await;
            tx.commit().await.unwrap();
        };
        tokio::join!(keeping_out, request).1
    }
}

/// The next message to come, or none in a moment.
async fn hears(ws: &mut Ws) -> Option<MessageId> {
    let end = tokio::time::Instant::now() + Duration::from_millis(400);
    while let Ok(Some(Ok(frame))) = tokio::time::timeout_at(end, ws.next()).await {
        let Ok(text) = frame.into_text() else {
            continue;
        };
        if let Ok(Some(ServerFrame::MessageCreated { message })) = ServerFrame::decode(&text) {
            return Some(message.id);
        }
    }
    None
}

async fn told_to_look(ws: &mut Ws) {
    next_matching(ws, "directory.changed", |f| {
        matches!(f, ServerFrame::DirectoryChanged).then_some(())
    })
    .await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_ban_beats_every_way_in(pool: PgPool) {
    let c = Ctx::with_config(pool, busy()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (public, private) = (c.s.a_general, c.s.a_private);
    add_channel_member(&c.pool, private, c.s.bob).await;
    let other = insert_channel(&c.pool, c.s.ws_a, "random", "public").await;
    for channel in [public, private] {
        assert!(c.reads(&bob, channel).await && c.lists(&bob, channel).await);
        c.kept(&alice, channel, c.s.bob).await;
        assert!(!c.reads(&bob, channel).await && !c.lists(&bob, channel).await);
    }
    assert!(c.reads(&bob, other).await, "only from there");
    // Being added again is no way in, and nobody is told they were.
    let path = format!("/v1/channels/{private}/members/{}", c.s.bob);
    let r = c.ask(&alice, Method::PUT, &path, &json!({})).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    // A power over channels is none either.
    c.made_admin(&alice, c.s.bob).await;
    assert!(!c.reads(&bob, public).await && !c.reads(&bob, private).await);
    assert_eq!(
        c.let_in(&bob, public, c.s.bob).await,
        StatusCode::NOT_FOUND,
        "an admin can't let themself back in"
    );
    // Lifted, both are theirs again, the private one with their place in it.
    for channel in [public, private] {
        assert_eq!(
            c.let_in(&alice, channel, c.s.bob).await,
            StatusCode::NO_CONTENT
        );
        assert!(c.reads(&bob, channel).await && c.lists(&bob, channel).await);
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn every_door_is_shut(pool: PgPool) {
    let c = Ctx::with_config(pool, busy()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (here, elsewhere) = (
        c.s.a_general,
        insert_channel(&c.pool, c.s.ws_a, "b", "public").await,
    );
    let lounge = c.room(&alice, c.s.ws_a, "lounge", "public").await;
    // An admin, so that every door was his to open.
    c.made_admin(&alice, c.s.bob).await;
    let r = (c.http)
        .post(c.url(&format!("/v1/channels/{here}/attachments")))
        .query(&[("name", "notes.txt")])
        .bearer_auth(&alice)
        .body("a file")
        .send()
        .await
        .unwrap();
    let file: AttachmentDto = r.json().await.unwrap();
    let said = json!({ "body": "@bob the zebra file", "attachment_ids": [file.id] });
    let said = c.says(&alice, here, said).await;
    let mine = c.says(&bob, here, json!({ "body": "my zebra" })).await;
    let reply = json!({ "body": "in a thread", "thread_root": said.id });
    c.says(&alice, here, reply).await;
    let poll = json!({ "question": "Which?", "options": ["this", "that"] });
    let poll = c
        .says(&alice, here, json!({ "body": "", "poll": poll }))
        .await;
    let option = poll.poll.as_ref().unwrap().options[0].id;
    let nearby = c.says(&bob, elsewhere, json!({ "body": "nearby" })).await;
    let later = "2027-06-01T12:00:00Z";
    let key = ClientMessageId::new;

    let (at, m) = (format!("/v1/channels/{here}"), said.id);
    let forward = |from: ChannelId, message: MessageId| json!({ "client_message_id": key(), "channel_id": from, "message_id": message });
    let doors = [
        (Method::GET, format!("{at}/messages"), json!({})),
        (
            Method::POST,
            format!("{at}/messages"),
            json!({ "client_message_id": key(), "body": "hi" }),
        ),
        (
            Method::PATCH,
            format!("{at}/messages/{}", mine.id),
            json!({ "body": "mine, edited" }),
        ),
        (Method::GET, format!("{at}/members"), json!({})),
        (Method::PUT, format!("{at}/read"), json!({ "seq": 1 })),
        (Method::PUT, format!("{at}/unread"), json!({ "from": 1 })),
        (Method::POST, format!("{at}/typing"), json!({})),
        (Method::PUT, format!("{at}/mute"), json!({})),
        (Method::PUT, format!("{at}/place"), json!({})),
        (
            Method::PUT,
            format!("/v1/channels/{elsewhere}/place"),
            json!({ "before": here }),
        ),
        (Method::GET, format!("{at}/pins"), json!({})),
        (Method::GET, format!("{at}/files-and-links"), json!({})),
        (Method::GET, format!("{at}/commands"), json!({})),
        (Method::GET, format!("{at}/widgets"), json!({})),
        (
            Method::PUT,
            format!("{at}/messages/{m}/reactions/%F0%9F%91%8D"),
            json!({}),
        ),
        (Method::PUT, format!("{at}/messages/{m}/pin"), json!({})),
        (Method::PUT, format!("{at}/messages/{m}/saved"), json!({})),
        (
            Method::PUT,
            format!("{at}/messages/{m}/reminder"),
            json!({ "remind_at": later }),
        ),
        (Method::GET, format!("{at}/threads/{m}/messages"), json!({})),
        (Method::PUT, format!("{at}/threads/{m}/follow"), json!({})),
        (
            Method::PUT,
            format!("{at}/threads/{m}/read"),
            json!({ "seq": 1 }),
        ),
        (
            Method::PUT,
            format!("{at}/messages/{}/poll/votes/{option}", poll.id),
            json!({}),
        ),
        (
            Method::GET,
            format!("{at}/messages/{}/poll/voters", poll.id),
            json!({}),
        ),
        (
            Method::POST,
            format!("{at}/scheduled"),
            json!({ "client_message_id": key(), "body": "hi", "send_at": later }),
        ),
        (
            Method::POST,
            format!("{at}/forwards"),
            forward(elsewhere, nearby.id),
        ),
        (
            Method::POST,
            format!("/v1/channels/{elsewhere}/forwards"),
            forward(here, mine.id),
        ),
        (
            Method::POST,
            format!("{at}/attachments?name=a.txt"),
            json!({}),
        ),
        (
            Method::GET,
            format!("/v1/attachments/{}", file.id),
            json!({}),
        ),
        (
            Method::POST,
            "/v1/reports".into(),
            json!({ "message": { "channel_id": here, "message_id": m }, "reason": "spam" }),
        ),
        (
            Method::PUT,
            format!("/v1/channels/{lounge}/voice"),
            json!({}),
        ),
    ];
    let lists = [
        ("/v1/search?q=zebra", "messages"),
        ("/v1/inbox", "items"),
        ("/v1/account/saved", "messages"),
        ("/v1/reminders", "reminders"),
    ];
    let found = async |path: &str, key: &str| {
        let answer = c.ask(&bob, Method::GET, path, &json!({})).await;
        assert_eq!(answer.status(), StatusCode::OK, "{path}");
        let answer: Value = answer.json().await.unwrap();
        answer[key]
            .as_array()
            .unwrap_or_else(|| panic!("{path}: {answer}"))
            .len()
    };
    // Joining a call takes an app that is connected.
    let _bobs = c.gateway_with(&bob, yapp_protocol::version::FEATURES).await;
    // Each door that doesn't answer as `wanted`.
    let other_than = async |wanted: fn(StatusCode) -> bool| {
        let mut other = Vec::new();
        for (method, path, body) in &doors {
            let r = c.ask(&bob, method.clone(), path, body).await;
            if !wanted(r.status()) {
                other.push(format!(
                    "{method} {path}: {} {:?}",
                    r.status(),
                    r.text().await
                ));
            }
        }
        other
    };
    let closed_before = other_than(|answer| answer.is_success()).await;
    assert!(closed_before.is_empty(), "{closed_before:#?}");
    for (path, key) in lists {
        assert_ne!(found(path, key).await, 0, "before: {path}");
    }
    for channel in [here, lounge] {
        c.kept(&alice, channel, c.s.bob).await;
    }
    let still_open = other_than(|answer| answer == StatusCode::NOT_FOUND).await;
    assert!(still_open.is_empty(), "{still_open:#?}");
    for (path, key) in lists {
        assert_eq!(found(path, key).await, 0, "{path}");
    }
    // Nor is he among those who can read it, for anyone who asks.
    let members = c.get(&alice, &format!("{at}/members")).await;
    let members: Value = members.json().await.unwrap();
    let members = members["members"].as_array().unwrap().iter();
    let names: Vec<_> = members.map(|m| m["username"].clone()).collect();
    assert_eq!(names, ["alice"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn what_he_had_ready_to_send_stays_unsent(pool: PgPool) {
    let c = Ctx::with_config(
        pool,
        Config {
            scheduled_every: Duration::from_millis(50),
            ..busy()
        },
    )
    .await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let soon = "2027-06-01T12:00:00Z";
    let body =
        json!({ "client_message_id": ClientMessageId::new(), "body": "sneaky", "send_at": soon });
    let path = format!("/v1/channels/{}/scheduled", c.s.a_general);
    let r = c.ask(&bob, Method::POST, &path, &body).await;
    assert!(r.status().is_success());
    c.kept(&alice, c.s.a_general, c.s.bob).await;
    sqlx::query("UPDATE scheduled_messages SET send_at = now() - interval '1 second'")
        .execute(&c.pool)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    let sent: i64 = sqlx::query_scalar("SELECT count(*) FROM messages")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(sent, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn what_waited_as_he_was_kept_out_doesnt_land(pool: PgPool) {
    let c = Ctx::with_config(pool, busy()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let here = c.s.a_general;
    let mine = c.says(&bob, here, json!({ "body": "mine" })).await;
    let messages = format!("/v1/channels/{here}/messages");
    let one = format!("{messages}/{}", mine.id);
    let new = json!({ "client_message_id": ClientMessageId::new(), "body": "late" });
    let edited = json!({ "body": "late" });
    let post = c.ask(&bob, Method::POST, &messages, &new);
    let posted = c.kept_out_meanwhile(here, c.s.bob, post).await.status();
    c.let_in(&alice, here, c.s.bob).await;
    let edit = c.ask(&bob, Method::PATCH, &one, &edited);
    let changed = c.kept_out_meanwhile(here, c.s.bob, edit).await.status();
    assert_eq!([posted, changed], [StatusCode::NOT_FOUND; 2]);
    let late: i64 = sqlx::query_scalar("SELECT count(*) FROM messages WHERE body = 'late'")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(late, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_ban_isnt_left_on_an_account_deleted_meanwhile(pool: PgPool) {
    let c = Ctx::with_config(pool, busy()).await;
    let alice = c.login("alice").await;
    // As `account/deletion.rs` empties an account: its row first, then what it had.
    let mut deleting = c.pool.begin().await.unwrap();
    for sql in [
        "SELECT 1 FROM users WHERE id = $1 FOR UPDATE",
        "DELETE FROM memberships WHERE user_id = $1",
        "DELETE FROM channel_bans WHERE user_id = $1",
    ] {
        let done = sqlx::query(sql).bind(c.s.bob.as_uuid());
        done.execute(&mut *deleting).await.unwrap();
    }
    let emptied = async {
        c.someone_waits().await;
        deleting.commit().await.unwrap();
    };
    let ban = c.keep_out(&alice, c.s.a_general, c.s.bob, FOREVER);
    let (_, r) = tokio::join!(emptied, ban);
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert!(c.banned(&alice, c.s.a_general).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn an_open_app_loses_it_at_once_and_stays_connected(pool: PgPool) {
    let c = Ctx::with_config(pool, busy()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let here = c.s.a_general;
    let other = insert_channel(&c.pool, c.s.ws_a, "random", "public").await;
    let mut app = c.gateway_with(&bob, OLDER).await;
    let mut old = c.gateway_with(&bob, &["resume.v1"]).await;

    c.kept(&alice, here, c.s.bob).await;
    told_to_look(&mut app).await;
    c.says(&alice, here, json!({ "body": "without bob" })).await;
    let nearby = c.says(&alice, other, json!({ "body": "with bob" })).await;
    assert_eq!(hears(&mut app).await, Some(nearby.id), "the first he hears");
    // One that can't be told to look again starts over, without the channel.
    let closed = async { while old.next().await.is_some_and(|f| f.is_ok()) {} };
    let closed = tokio::time::timeout(Duration::from_secs(2), closed).await;
    assert!(closed.is_ok(), "an older app reconnects");

    assert_eq!(
        c.let_in(&alice, here, c.s.bob).await,
        StatusCode::NO_CONTENT
    );
    told_to_look(&mut app).await;
    let back = c.says(&alice, here, json!({ "body": "hello again" })).await;
    assert_eq!(hears(&mut app).await, Some(back.id));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_call_going_on_ends_for_them_alone(pool: PgPool) {
    let media = FakeMedia::new();
    let c = Ctx::with_config(pool, media.config(Duration::from_secs(3600))).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let lounge = c.room(&alice, c.s.ws_a, "lounge", "public").await;
    let mut alices = c.gateway_with(&alice, OLDER).await;
    let _bobs = c.gateway_with(&bob, OLDER).await;
    for token in [&alice, &bob] {
        let pass = c.sit(token, lounge).await.media.expect("a pass");
        assert!(media.enter(&pass));
    }
    c.kept(&alice, lounge, c.s.bob).await;
    assert!(c.seat(lounge, c.s.bob).is_none(), "gone when it's answered");
    assert!(c.seat(lounge, c.s.alice).is_some());
    let bob_left = next_matching(&mut alices, "bob leaving", |f| match f {
        ServerFrame::VoiceLeft { user_id, .. } => Some(user_id),
        _ => None,
    });
    assert_eq!(bob_left.await, c.s.bob);
    let out = || (media.asked_about(c.s.bob, lounge).iter()).any(|a| matches!(a, Asked::Evict(_)));
    assert!(eventually(out).await, "and from the sound of it");
    let r = c.media_pass(&bob).await;
    assert!(!r.status().is_success());
}

#[sqlx::test(migrations = "./migrations")]
async fn the_person_is_told_where_and_until_when_never_by_whom(pool: PgPool) {
    let c = Ctx::with_config(pool, busy()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let hidden = insert_channel(&c.pool, c.s.ws_a, "hidden", "private").await;
    add_channel_member(&c.pool, hidden, c.s.alice).await;
    assert_eq!(c.workspace(&bob).await.kept_out, []);
    c.kept(&alice, c.s.a_general, c.s.bob).await;
    // Kept out of one he was never in: that there is one isn't his to know.
    c.kept(&alice, hidden, c.s.bob).await;
    let told = c.workspace(&bob).await.kept_out;
    let general = KeptOutDto {
        channel_id: c.s.a_general,
        until: None,
    };
    assert_eq!(told, [general]);
    let r = c.keep_out(&alice, c.s.a_general, c.s.bob, json!(60)).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let until = c.workspace(&bob).await.kept_out[0].until.expect("a time");
    let left = until - time::OffsetDateTime::now_utc();
    assert!((59..=60).contains(&left.whole_minutes().max(59)) && left.whole_minutes() < 61);
    // Nothing else says so, and nobody else is told.
    let r = c.ask(&bob, Method::GET, "/v1/workspaces", &json!({})).await;
    let said = r.text().await.unwrap();
    assert!(!said.contains("spam") && !said.contains(&c.s.alice.to_string()));
    assert_eq!(c.workspace(&alice).await.kept_out, []);
    let old: Value = c.get(&bob, "/v1/workspaces").await.json().await.unwrap();
    assert!(old["workspaces"][0].get("kept_out").is_none(), "{old}");

    // Nor does the moderation log tell those who may read it, then or later. Meanwhile
    // they read nothing in it of that channel, whatever they manage.
    let here = c.s.a_general;
    for (name, role) in [("mira", "moderator"), ("ann", "admin")] {
        let (who, token) = c.joined(name, c.s.ws_a, role).await;
        c.kept(&alice, here, who).await;
        let during = c.ban_log(&token).await;
        assert_eq!(c.let_in(&alice, here, who).await, StatusCode::NO_CONTENT);
        let after = c.ban_log(&token).await;
        let of_them = [&during[..], &after[..]].concat();
        assert!(of_them.iter().all(|(_, on, _)| *on != who), "{role}");
        assert!(during.iter().all(|(_, _, said)| !said.contains("general")));
        assert!(after.iter().any(|(_, on, _)| *on == c.s.bob), "of others");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn it_ends_by_itself(pool: PgPool) {
    let c = Ctx::with_config(pool, busy()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let here = c.s.a_general;
    let r = c.keep_out(&alice, here, c.s.bob, json!(5)).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let mut app = c.gateway_with(&bob, OLDER).await;
    forget_ended(c.srv.state()).await.unwrap();
    assert!(!c.reads(&bob, here).await, "not yet");

    c.time_passes(c.s.bob).await;
    // It doesn't count from that moment, whoever has looked.
    let gone = c.banned(&alice, here).await;
    assert!(c.reads(&bob, here).await && gone.is_empty());
    assert_eq!(c.workspace(&bob).await.kept_out, []);
    // And an open app gets the channel back.
    forget_ended(c.srv.state()).await.unwrap();
    told_to_look(&mut app).await;
    let back = c.says(&alice, here, json!({ "body": "hello again" })).await;
    assert_eq!(hears(&mut app).await, Some(back.id));
}

#[sqlx::test(migrations = "./migrations")]
async fn who_may_keep_whom_out(pool: PgPool) {
    let c = Ctx::with_config(pool, busy()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (ws, here) = (c.s.ws_a, c.s.a_general);
    let (ann, ann_in) = c.joined("ann", ws, "admin").await;
    let (mira, mira_in) = c.joined("mira", ws, "moderator").await;
    let (max, _) = c.joined("max", ws, "moderator").await;
    let (kim, _) = c.joined("kim", ws, "member").await;
    let carol = c.login("carol").await;
    let try_on = async |who: &str, on: UserId| c.keep_out(who, here, on, FOREVER).await.status();

    assert_eq!(try_on(&bob, kim).await, StatusCode::FORBIDDEN, "a member");
    for (who, on) in [(&mira_in, max), (&mira_in, ann), (&ann_in, c.s.alice)] {
        assert_eq!(try_on(who, on).await, StatusCode::FORBIDDEN);
    }
    for (who, on) in [(&mira_in, mira), (&alice, c.s.alice)] {
        assert_eq!(try_on(who, on).await, StatusCode::BAD_REQUEST, "oneself");
    }
    assert_eq!(try_on(&carol, kim).await, StatusCode::NOT_FOUND, "outside");
    assert_eq!(try_on(&alice, c.s.carol).await, StatusCode::NOT_FOUND);
    // A channel a moderator isn't in is none of theirs, whatever they may do elsewhere.
    let hidden = c.s.a_private;
    let r = c.keep_out(&mira_in, hidden, kim, FOREVER).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        c.bans(&mira_in, hidden).await.status(),
        StatusCode::NOT_FOUND
    );

    for (who, on) in [(&mira_in, kim), (&ann_in, max), (&alice, ann)] {
        assert_eq!(try_on(who, on).await, StatusCode::NO_CONTENT);
    }
    assert_eq!(c.bans(&bob, here).await.status(), StatusCode::FORBIDDEN);
    assert_eq!(c.let_in(&bob, here, kim).await, StatusCode::FORBIDDEN);
    let above = c.let_in(&mira_in, here, max).await;
    assert_eq!(above, StatusCode::FORBIDDEN, "nor let one of them back in");
    // Any of those who may, not only who did it.
    assert_eq!(c.let_in(&alice, here, kim).await, StatusCode::NO_CONTENT);
    assert_eq!(c.let_in(&alice, here, kim).await, StatusCode::NO_CONTENT);

    assert!(c.time_out(&alice, ws, mira, 5).await.is_success());
    let r = c.keep_out(&mira_in, here, kim, FOREVER).await;
    assert_eq!(error_code(r).await, "timed_out");
}

/// Roles only ever add, but to what a ban takes away nothing adds (T100, T105).
#[sqlx::test(migrations = "./migrations")]
async fn no_role_opens_a_channel_to_someone_kept_out_of_it(pool: PgPool) {
    let c = Ctx::with_config(pool, busy()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (public, private) = (c.s.a_general, c.s.a_private);
    add_channel_member(&c.pool, private, c.s.bob).await;
    let before = c.role(&alice, "Before", &[Switch::ManageChannels]).await;
    assert!(c.give(&alice, c.s.bob, before).await.is_success());
    for channel in [public, private] {
        c.kept(&alice, channel, c.s.bob).await;
    }
    let still_out = async |when: &str| {
        for channel in [public, private] {
            let reads = c.reads(&bob, channel).await || c.lists(&bob, channel).await;
            assert!(!reads, "{when}");
            for answer in [
                c.let_in(&bob, channel, c.s.bob).await,
                c.bans(&bob, channel).await.status(),
            ] {
                assert_eq!(answer, StatusCode::NOT_FOUND, "{when}");
            }
        }
    };
    still_out("with a role from before").await;
    let everything = c.role(&alice, "Everything", &Switch::ALL).await;
    assert!(c.give(&alice, c.s.bob, everything).await.is_success());
    still_out("with every switch").await;
    c.made_admin(&alice, c.s.bob).await;
    still_out("an admin too").await;
}

/// The switch opens the door, and how high someone stands says to whom.
#[sqlx::test(migrations = "./migrations")]
async fn a_role_that_keeps_people_out_reaches_only_those_below(pool: PgPool) {
    let c = Ctx::with_config(pool, busy()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (ws, here) = (c.s.ws_a, c.s.a_general);
    let (ann, _) = c.joined("ann", ws, "admin").await;
    let (max, max_in) = c.joined("max", ws, "moderator").await;
    let (kim, _) = c.joined("kim", ws, "member").await;
    let (eve, _) = c.joined("eve", ws, "member").await;
    let try_on = async |who: &str, on: UserId| c.keep_out(who, here, on, FOREVER).await.status();
    let door = c.role(&alice, "Door", &[Switch::KeepOut]).await;
    let host = c.role(&alice, "Host", &[Switch::MovePeople]).await;
    let helper = c.role(&alice, "Helper", &[Switch::TimeOut]).await;
    for (who, role) in [(kim, host), (eve, helper)] {
        assert!(c.give(&alice, who, role).await.is_success());
    }
    // Without it, asking doesn't tell who is in the workspace either.
    for on in [kim, c.s.carol, c.s.bob] {
        assert_eq!(try_on(&bob, on).await, StatusCode::FORBIDDEN, "without it");
    }

    assert!(c.give(&alice, c.s.bob, door).await.is_success());
    for on in [eve, max, ann, c.s.alice] {
        assert_eq!(try_on(&bob, on).await, StatusCode::FORBIDDEN);
    }
    assert_eq!(try_on(&bob, kim).await, StatusCode::NO_CONTENT);
    assert_eq!(c.banned(&bob, here).await.len(), 1);
    // Made staff since: theirs to let back in no more.
    assert!(c.give(&alice, kim, helper).await.is_success());
    assert_eq!(c.let_in(&bob, here, kim).await, StatusCode::FORBIDDEN);
    assert!(c.take(&alice, kim, helper).await.is_success());
    assert_eq!(c.let_in(&bob, here, kim).await, StatusCode::NO_CONTENT);

    // Moderators have it until the workspace takes it off their role.
    assert_eq!(try_on(&max_in, kim).await, StatusCode::NO_CONTENT);
    let moderator = c.built_in(&alice, BuiltInRole::Moderator).await;
    let without = json!({ "switches": [Switch::TimeOut] });
    assert!(c.edit_role(&alice, moderator, without).await.is_success());
    assert_eq!(try_on(&max_in, kim).await, StatusCode::FORBIDDEN);
    assert_eq!(c.let_in(&max_in, here, kim).await, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_conversation_has_none_and_a_time_has_its_bounds(pool: PgPool) {
    let c = Ctx::with_config(pool, busy()).await;
    let alice = c.login("alice").await;
    let body = json!({ "user_ids": [c.s.bob] });
    let r = c.post_json(&alice, "/v1/dms", &body).await;
    let talk: Value = r.json().await.unwrap();
    let talk: ChannelId = serde_json::from_value(talk["direct"]["id"].clone()).unwrap();
    let r = c.keep_out(&alice, talk, c.s.bob, FOREVER).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    for minutes in [0, 4, 30 * 24 * 60 + 1] {
        let r = c.keep_out(&alice, c.s.a_general, c.s.bob, json!(minutes));
        assert_eq!(r.await.status(), StatusCode::BAD_REQUEST, "{minutes}");
    }
    let path = format!("/v1/channels/{}/bans/{}", c.s.a_general, c.s.bob);
    let long = json!({ "reason": "x".repeat(201) });
    let r = c.ask(&alice, Method::PUT, &path, &long).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    // An app that doesn't know them is answered as on any unknown route.
    let r = c.put_json(&alice, &path, &json!({})).await;
    assert_eq!(error_code(r).await, "unknown_endpoint");
    assert!(c.banned(&alice, c.s.a_general).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn those_who_may_lift_it_see_who_and_why_and_the_log_keeps_every_use(pool: PgPool) {
    let c = Ctx::with_config(pool, busy()).await;
    let alice = c.login("alice").await;
    let (_, mira) = c.joined("mira", c.s.ws_a, "moderator").await;
    let (here, hidden) = (c.s.a_general, c.s.a_private);
    add_channel_member(&c.pool, hidden, c.s.bob).await;
    let r = c.keep_out(&mira, here, c.s.bob, json!(60)).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let [ban] = &c.banned(&alice, here).await[..] else {
        panic!("one")
    };
    assert_eq!((ban.user.id, ban.reason.as_str()), (c.s.bob, "spam"));
    assert_eq!(ban.banned_by.as_ref().unwrap().username, "mira");
    assert!(ban.until.is_some());
    c.kept(&alice, here, c.s.bob).await;
    let again = c.banned(&mira, here).await;
    assert_eq!(again.len(), 1, "instead, not as well");
    assert!(again[0].until.is_none());
    assert_eq!(c.let_in(&mira, here, c.s.bob).await, StatusCode::NO_CONTENT);
    c.kept(&alice, hidden, c.s.bob).await;

    use AuditAction::{ChannelBanAdded, ChannelBanLifted};
    let bob = c.s.bob;
    let general = [
        (ChannelBanAdded, bob, "#general for 1 hour: spam".to_owned()),
        (ChannelBanAdded, bob, "#general: spam".to_owned()),
        (ChannelBanLifted, bob, "#general".to_owned()),
    ];
    assert_eq!(c.ban_log(&mira).await, general, "not the one she can't see");
    let all = c.ban_log(&alice).await;
    assert_eq!((all.len(), all[3].2.as_str()), (4, "#private: spam"));
}

#[sqlx::test(migrations = "./migrations")]
async fn rejoining_doesnt_lift_it(pool: PgPool) {
    let c = Ctx::with_config(pool, busy()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (ws, here) = (c.s.ws_a, c.s.a_general);
    let other = insert_channel(&c.pool, ws, "random", "public").await;
    c.kept(&alice, here, c.s.bob).await;
    let path = format!("/v1/workspaces/{ws}/members/{}", c.s.bob);
    assert!(c.delete(&alice, &path).await.status().is_success());
    // With a link that opens the very channel.
    let body = json!({ "landing_channel_id": here });
    let path = format!("/v1/workspaces/{ws}/invites");
    let r = c.ask(&alice, Method::POST, &path, &body).await;
    let invite: CreateInviteResponse = r.json().await.unwrap();
    let body = json!({ "code": invite.code });
    let r = c.ask(&bob, Method::POST, "/v1/invites/join", &body).await;
    assert_eq!(r.status(), StatusCode::OK);
    let joined: Value = r.json().await.unwrap();
    assert!(joined.get("landing_channel_id").is_none(), "{joined}");
    assert!(!c.reads(&bob, here).await && c.reads(&bob, other).await);

    // Nor does the welcome page point there.
    let welcome = json!({ "description": "", "rules": "", "suggested": [here, other] });
    let path = format!("/v1/workspaces/{ws}/welcome");
    let r = c.ask(&alice, Method::PUT, &path, &welcome).await;
    assert!(r.status().is_success(), "{:?}", r.text().await);
    let names = async |token: &str| {
        let r = c.ask(token, Method::GET, &path, &json!({})).await;
        let page: Value = r.json().await.unwrap();
        page["suggested"].as_array().unwrap().len()
    };
    assert_eq!((names(&alice).await, names(&bob).await), (2, 1));

    // Someone who has left can still be let back in, for when they return.
    let path = format!("/v1/workspaces/{ws}/members/{}", c.s.bob);
    assert!(c.delete(&alice, &path).await.status().is_success());
    assert_eq!(
        c.let_in(&alice, here, c.s.bob).await,
        StatusCode::NO_CONTENT
    );
    add_member(&c.pool, ws, c.s.bob, "member").await;
    assert!(c.reads(&bob, here).await);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_can_be_kept_out(pool: PgPool) {
    let c = Ctx::with_config(pool, with_bots()).await;
    let alice = c.login("alice").await;
    let scopes = ["messages:read", "messages:write"];
    let events = "events = [\"message.created\"]\n";
    let app = c.bot_app(&alice, "com.example.gw", &scopes, events).await;
    let here = c.s.a_general;
    let other = insert_channel(&c.pool, c.s.ws_a, "random", "public").await;
    // Said before, and still on its way.
    c.says(&alice, here, json!({ "body": "early" })).await;
    c.kept(&alice, here, app.installation.bot.id).await;
    c.says(&alice, here, json!({ "body": "without it" })).await;
    let nearby = c.says(&alice, other, json!({ "body": "with it" })).await;

    assert_eq!(c.bot_heard(&app.token).await, [nearby.id]);
    assert_eq!(c.bot_says(&app.token, other).await, StatusCode::CREATED);
    assert_eq!(c.bot_says(&app.token, here).await, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_reads_no_more_than_whoever_holds_its_token(pool: PgPool) {
    let c = Ctx::with_config(pool, with_bots()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (ws, here) = (c.s.ws_a, c.s.a_general);
    let other = insert_channel(&c.pool, ws, "random", "public").await;
    let app = c.shared_app(&alice).await;
    c.made_admin(&alice, c.s.bob).await;
    let bobs = c.installed(&bob, ws, app).await;
    assert_eq!(c.bot_says(&bobs.token, here).await, StatusCode::CREATED);

    // Kept out after the bot came: it counts from then on.
    c.kept(&alice, here, c.s.bob).await;
    let without = c.says(&alice, here, json!({ "body": "without it" })).await;
    let nearby = c.says(&alice, other, json!({ "body": "with it" })).await;
    let heard = c.bot_heard(&bobs.token).await;
    assert!(heard.contains(&nearby.id) && !heard.contains(&without.id));
    assert_eq!(c.bot_says(&bobs.token, here).await, StatusCode::NOT_FOUND);
    assert_eq!(c.bot_says(&bobs.token, other).await, StatusCode::CREATED);
    // Nor does a new token, or a new bot, change it.
    let id = bobs.installation.id;
    let again: BotTokenResponse = c.act(&bob, id, "token").await.json().await.unwrap();
    assert_eq!(c.bot_says(&again.token, here).await, StatusCode::NOT_FOUND);
    let path = format!("/v1/installations/{id}");
    let gone = c.ask(&bob, Method::DELETE, &path, &json!({})).await;
    assert_eq!(gone.status(), StatusCode::NO_CONTENT);
    let second = c.installed(&bob, ws, app).await;
    assert_eq!(c.bot_says(&second.token, here).await, StatusCode::NOT_FOUND);

    // Let back in, so is the bot.
    c.let_in(&alice, here, c.s.bob).await;
    assert_eq!(c.bot_says(&second.token, here).await, StatusCode::CREATED);
    // In someone else's hands it reads there, and they aren't given back.
    c.kept(&alice, here, c.s.bob).await;
    let id = second.installation.id;
    let alices: BotTokenResponse = c.act(&alice, id, "token").await.json().await.unwrap();
    assert_eq!(c.bot_says(&alices.token, here).await, StatusCode::CREATED);
    let r = c.act(&bob, id, "token").await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
}

/// A bot that's quiet for now reads again once a ban ends, so meanwhile nobody outside its
/// private channels gets hold of it.
#[sqlx::test(migrations = "./migrations")]
async fn a_bot_thats_quiet_for_now_isnt_handed_to_someone_outside(pool: PgPool) {
    let c = Ctx::with_config(pool, with_bots()).await;
    let (ws, hidden) = (c.s.ws_a, c.s.a_private);
    let alice = c.login("alice").await;
    let (ann, holder) = c.joined("ann", ws, "admin").await;
    let (dora, developer) = c.joined("dora", ws, "member").await;
    let (_, outside) = c.joined("erin", ws, "admin").await;
    let (writes, reads) = (["messages:write"], ["messages:read", "messages:write"]);
    let mut let_through = Vec::new();
    for quiet in ["holder", "developer", "bot"] {
        let name = format!("com.example.{quiet}");
        let toml = manifest_for(&name, "1.0.0", &writes, "");
        let r = c.register(&developer, &toml).await;
        let app = r.json::<RegisterAppResponse>().await.unwrap().app.id;
        let r = c.patch_app(&developer, app, json!({ "shared": true }));
        assert_eq!(r.await.status(), StatusCode::OK);
        let r = c.install(&holder, ws, app, "1.0.0", &writes).await;
        let added: InstallAppResponse = r.json().await.unwrap();
        let (id, bot) = (added.installation.id, added.installation.bot.id);
        add_channel_member(&c.pool, hidden, bot).await;
        let toml = manifest_for(&name, "2.0.0", &reads, "");
        let r = c.upload(&developer, app, &toml).await;
        assert_eq!(r.status(), StatusCode::OK);
        let who = match quiet {
            "holder" => ann,
            "developer" => dora,
            _ => bot,
        };
        c.kept(&alice, hidden, who).await;

        let approved = c.approve(&outside, id, "2.0.0", &reads).await;
        // Someone in it may (refused only if the one before got through).
        c.approve(&alice, id, "2.0.0", &reads).await;
        let r = c.act(&outside, id, "disable").await;
        assert_eq!(r.status(), StatusCode::OK, "anyone may stop it");
        let enabled = c.act(&outside, id, "enable").await;
        let renewed = c.act(&outside, id, "token").await;
        for (what, r) in [
            ("approve", approved),
            ("enable", enabled),
            ("token", renewed),
        ] {
            if r.status() != StatusCode::CONFLICT {
                let_through.push((quiet, what, r.status()));
            }
        }
        let r = c.act(&alice, id, "token").await;
        assert_eq!(r.status(), StatusCode::OK, "someone in it may");
    }
    assert_eq!(let_through, []);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_isnt_told_of_a_channel_its_developer_is_kept_out_of(pool: PgPool) {
    let c = Ctx::with_config(pool, with_bots()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let here = c.s.a_general;
    let app = c.shared_app(&bob).await;
    let app = c.installed(&alice, c.s.ws_a, app).await;
    assert_eq!(c.bot_says(&app.token, here).await, StatusCode::CREATED);
    c.kept(&alice, here, c.s.bob).await;
    assert_eq!(c.bot_says(&app.token, here).await, StatusCode::NOT_FOUND);
    c.let_in(&alice, here, c.s.bob).await;
    assert_eq!(c.bot_says(&app.token, here).await, StatusCode::CREATED);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_webhook_stops_while_whoever_holds_its_address_is_kept_out(pool: PgPool) {
    let c = Ctx::with_config(pool, busy()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let here = c.s.a_general;
    c.made_admin(&alice, c.s.bob).await;
    let path = format!("/v1/workspaces/{}/webhooks", c.s.ws_a);
    let body = json!({ "channel_id": here, "name": "Deploys" });
    let r = c.ask(&bob, Method::POST, &path, &body).await;
    let made: WebhookCreatedResponse = r.json().await.unwrap();
    let post = async |path: &str| {
        let r = c.http.post(c.url(path)).json(&json!({ "text": "done" }));
        r.send().await.unwrap().status()
    };
    assert!(post(&made.secrets.path).await.is_success());
    c.kept(&alice, here, c.s.bob).await;
    assert_eq!(post(&made.secrets.path).await, StatusCode::NOT_FOUND);
    let path = format!("/v1/webhooks/{}/regenerate", made.webhook.id);
    let r = c.ask(&alice, Method::POST, &path, &json!({})).await;
    let renewed: WebhookCreatedResponse = r.json().await.unwrap();
    assert!(post(&renewed.secrets.path).await.is_success());
}

#[sqlx::test(migrations = "./migrations")]
async fn a_webhook_stays_where_it_posts_and_a_maker_in_their_room(pool: PgPool) {
    let c = Ctx::with_config(pool, busy()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (ws, here) = (c.s.ws_a, c.s.a_general);
    let body = json!({ "channel_id": here, "name": "Deploys" });
    let path = format!("/v1/workspaces/{ws}/webhooks");
    let r = c.ask(&alice, Method::POST, &path, &body).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let bot: Uuid = sqlx::query_scalar("SELECT bot_id FROM webhooks")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    let r = c
        .keep_out(&alice, here, UserId::from_uuid(bot), FOREVER)
        .await;
    assert_eq!(r.status(), StatusCode::CONFLICT);

    let path = format!("/v1/workspaces/{ws}/rooms");
    let open = json!({ "private": false });
    let r = c.ask(&bob, Method::POST, &path, &open).await;
    let room: Value = r.json().await.unwrap();
    let room: ChannelId = serde_json::from_value(room["channel"]["id"].clone()).unwrap();
    let r = c.keep_out(&alice, room, c.s.bob, FOREVER).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    // Anyone else can be kept out of it.
    let (kim, kims) = c.joined("kim", ws, "member").await;
    c.kept(&alice, room, kim).await;
    assert!(!c.reads(&kims, room).await && c.reads(&bob, room).await);
}
