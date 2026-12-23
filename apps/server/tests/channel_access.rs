//! Who can see and use a channel, per role (`channel.access.v1`, T105): a role is a way into
//! a private channel at every door, losing it shuts them all at once, wherever someone is;
//! running the workspace is no way in; and what only some may do there holds for the rest.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/bot_gateway.rs"]
mod bot_ws;
#[path = "support/doors.rs"]
mod doors;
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

use doors::Doors;
use futures_util::StreamExt;
use media::{ALL, Asked, FakeMedia, eventually};
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, error_code, next_matching};
use uuid::Uuid;
use yapp_domain::{ChannelId, ChannelUse, ClientMessageId, MessageId, RoleId, Switch, UserId};
use yapp_protocol::bot_gateway::BotServerFrame;
use yapp_protocol::channel_access::{ChannelAccessDto, ChannelAccessResponse};
use yapp_protocol::events::Event;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{AuditAction, ChannelDto};
use yapp_protocol::roles::BuiltInRole;
use yapp_protocol::share::MediaSource;
use yapp_protocol::voice_host::HeldBackBy;
use yapp_protocol::webhooks::WebhookCreatedResponse;
use yapp_server::app::Config;
use yapp_server::apps::delivery::DeliveryConfig;
use yapp_server::apps::limits::Budget;
use yapp_server::testing::{add_channel_member, insert_channel};

const DONE: StatusCode = StatusCode::NO_CONTENT;
const GONE: StatusCode = StatusCode::NOT_FOUND;
const REFUSED: StatusCode = StatusCode::FORBIDDEN;
const CONFLICT: StatusCode = StatusCode::CONFLICT;
/// What an app from before this says it speaks.
const OLDER: &[&str] = &["resume.v1", "directory.v1", "voice.v1", "voice.host.v1"];

/// Room to try every door, and bots' events on their way at once.
fn busy() -> Config {
    Config {
        sends_per_user: (10_000, Duration::from_secs(1)),
        changes: (10_000, Duration::from_secs(1)),
        role_changes_per_user: (10_000, Duration::from_secs(1)),
        delivery: DeliveryConfig {
            poll: Duration::from_millis(50),
            development: true,
            ..DeliveryConfig::default()
        },
        bot_limits: Budget {
            channel_writes_per_second: 1_000,
            ..Budget::default()
        },
        ..Config::default()
    }
}

/// Seen by `roles` and nobody else but those added.
fn closed_to(roles: &[RoleId]) -> Value {
    json!({ "everyone": false, "roles": roles })
}

/// Seen by everyone; `what` is only for `roles`.
fn only(what: ChannelUse, roles: &[RoleId]) -> Value {
    json!({ "everyone": true, "limits": [{ "what": what, "roles": roles }] })
}

impl Ctx {
    async fn access(&self, token: &str, ch: ChannelId) -> Response {
        let path = format!("/v1/channels/{ch}/access");
        self.ask(token, Method::GET, &path, &json!({})).await
    }

    /// Have `ch` seen and used as `wanted` says, from how it is now.
    async fn try_access(&self, token: &str, ch: ChannelId, wanted: Value) -> Response {
        let from: i32 = sqlx::query_scalar("SELECT access_version FROM channels WHERE id = $1")
            .bind(ch.as_uuid())
            .fetch_one(&self.pool)
            .await
            .unwrap();
        let mut wanted = wanted;
        wanted["from"] = json!(from);
        let path = format!("/v1/channels/{ch}/access");
        self.ask(token, Method::PUT, &path, &wanted).await
    }

    /// [`Self::try_access`], and see it done.
    async fn set_access(&self, token: &str, ch: ChannelId, wanted: Value) -> ChannelAccessResponse {
        let r = self.try_access(token, ch, wanted).await;
        let status = r.status();
        let said = r.text().await.unwrap();
        assert_eq!(status, StatusCode::OK, "{said}");
        serde_json::from_str(&said).unwrap()
    }

    async fn reads(&self, token: &str, ch: ChannelId) -> bool {
        let path = format!("/v1/channels/{ch}/messages");
        match self.get(token, &path).await.status() {
            StatusCode::OK => true,
            GONE => false,
            other => panic!("{other}"),
        }
    }

    /// `ch` in `token`'s own list, if it's there.
    async fn mine(&self, token: &str, ch: ChannelId) -> Option<ChannelDto> {
        let ws = self.my_workspace(token, self.s.ws_a).await;
        ws.channels.into_iter().find(|c| c.id == ch)
    }

    async fn set_role(&self, token: &str, who: UserId, role: &str) -> StatusCode {
        let path = format!("/v1/workspaces/{}/members/{who}/role", self.s.ws_a);
        let role = json!({ "role": role });
        self.ask(token, Method::PUT, &path, &role).await.status()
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

/// Alice, the owner, and bob, a member, in workspace A with its public #general.
struct Crew {
    c: Ctx,
    alice: String,
    bob: String,
    bob_id: UserId,
    /// A role that turns nothing on. Bob doesn't have it yet.
    raids: RoleId,
}

impl Crew {
    async fn new(pool: PgPool) -> Crew {
        Crew::with(pool, busy()).await
    }

    async fn with(pool: PgPool, config: Config) -> Crew {
        let c = Ctx::with_config(pool, config).await;
        let (alice, bob) = (c.login("alice").await, c.login("bob").await);
        let raids = c.role(&alice, "Raid team", &[]).await;
        let bob_id = c.s.bob;
        Crew {
            c,
            alice,
            bob,
            bob_id,
            raids,
        }
    }

    /// A private channel of alice's that `raids` opens.
    async fn plans(&self) -> ChannelId {
        let plans = insert_channel(&self.c.pool, self.c.s.ws_a, "plans", "private").await;
        add_channel_member(&self.c.pool, plans, self.c.s.alice).await;
        let opened = closed_to(&[self.raids]);
        self.c.set_access(&self.alice, plans, opened).await;
        plans
    }

    async fn bob_gets(&self, role: RoleId) {
        assert_eq!(self.c.give(&self.alice, self.bob_id, role).await, DONE);
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_channel_closed_to_a_role_is_that_roles_alone(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob, here) = (&crew.c, &crew.alice, &crew.bob, crew.c.s.a_general);
    let (kim, kims) = c.joined("kim", c.s.ws_a, "member").await;
    let before: ChannelAccessResponse = c.access(alice, here).await.json().await.unwrap();
    assert!(before.everyone && before.limits.is_empty() && !before.may_open);
    assert_eq!(
        c.mine(bob, here).await.unwrap().access,
        ChannelAccessDto::default()
    );

    let wanted = json!({ "everyone": false, "roles": [crew.raids], "add": [kim] });
    let now = c.set_access(alice, here, wanted).await;
    assert!(!now.everyone && now.version > before.version);
    assert_eq!(now.roles, [crew.raids]);
    let added: Vec<UserId> = now.people.iter().map(|p| p.id).collect();
    assert_eq!(added, [c.s.alice, kim], "whoever closes it stays in it");
    assert!(c.reads(&kims, here).await && c.reads(alice, here).await);
    assert!(!c.reads(bob, here).await && c.mine(bob, here).await.is_none());

    crew.bob_gets(crew.raids).await;
    assert!(c.reads(bob, here).await);
    let his = c.mine(bob, here).await.unwrap();
    let by: Vec<&str> = his
        .access
        .opened_by
        .iter()
        .map(|r| r.name.as_str())
        .collect();
    assert_eq!((his.kind.as_str(), by), ("private", vec!["Raid team"]));
    assert_eq!(c.take(alice, crew.bob_id, crew.raids).await, StatusCode::OK);
    assert!(!c.reads(bob, here).await && c.mine(bob, here).await.is_none());

    let log = c.audit(alice, c.s.ws_a).await;
    let said = "#general: seen by Raid team, 2 people added";
    assert!(
        log.contains(&(AuditAction::ChannelAccessChanged, said.into())),
        "{log:?}"
    );
}

/// Bob is an admin, so every door was his to open; being one opens none.
#[sqlx::test(migrations = "./migrations")]
async fn every_door_is_shut_without_the_role(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob) = (&crew.c, &crew.alice, &crew.bob);
    let plans = crew.plans().await;
    let elsewhere = insert_channel(&c.pool, c.s.ws_a, "b", "public").await;
    let lounge = c.room(alice, c.s.ws_a, "lounge", "private").await;
    c.set_access(alice, lounge, closed_to(&[crew.raids])).await;
    assert_eq!(
        c.set_role(alice, crew.bob_id, "admin").await,
        StatusCode::OK
    );
    crew.bob_gets(crew.raids).await;
    let doors = Doors::of(c, (alice, bob), plans, elsewhere, lounge).await;
    let _bobs = c.gateway_with(bob, yapp_protocol::version::FEATURES).await;
    doors.are_open(c, bob).await;
    let access = c.access(bob, plans).await.status();
    assert_eq!(access, StatusCode::OK, "and what it is itself");

    assert_eq!(c.take(alice, crew.bob_id, crew.raids).await, StatusCode::OK);
    doors.are_shut(c, bob).await;
    assert_eq!(c.access(bob, plans).await.status(), GONE);
    let r = c.try_access(bob, plans, json!({ "everyone": true })).await;
    assert_eq!(r.status(), GONE);
    // Nor is he among those who can read it, nor does he read of it in the log.
    let path = format!("/v1/channels/{plans}/members");
    let members: Value = c.get(alice, &path).await.json().await.unwrap();
    let members = members["members"].as_array().unwrap().iter();
    let names: Vec<_> = members.map(|m| m["username"].clone()).collect();
    assert_eq!(names, ["alice"]);
    let of_access = async |token: &str| {
        let log = c.audit(token, c.s.ws_a).await.into_iter();
        log.filter(|(a, _)| *a == AuditAction::ChannelAccessChanged)
            .count()
    };
    assert_eq!((of_access(alice).await, of_access(bob).await), (2, 0));
}

/// Every way to lose the role, and what it opens, is over the moment it's answered.
#[sqlx::test(migrations = "./migrations")]
async fn an_open_app_and_a_call_lose_it_at_once(pool: PgPool) {
    let media = FakeMedia::new();
    let config = Config {
        voice_recheck: Duration::from_secs(3600),
        role_changes_per_user: busy().role_changes_per_user,
        ..media.config(Duration::from_secs(3600))
    };
    let crew = Crew::with(pool, config).await;
    let (c, alice, bob, bob_id) = (&crew.c, &crew.alice, &crew.bob, crew.bob_id);
    let nearby = insert_channel(&c.pool, c.s.ws_a, "random", "public").await;
    let lounge = c.room(alice, c.s.ws_a, "lounge", "private").await;
    let moderator = c.built_in(alice, BuiltInRole::Moderator).await;
    let mut app = c.gateway_with(bob, OLDER).await;
    let mut alices = c.gateway_with(alice, OLDER).await;
    for way in [
        "taken",
        "deleted",
        "unlisted",
        "lowered",
        "given by himself",
        "kept out",
    ] {
        let role = match way {
            "lowered" => moderator,
            _ => c.role(alice, way, &[]).await,
        };
        c.set_access(alice, lounge, closed_to(&[role])).await;
        match way {
            "lowered" => {
                assert_eq!(c.set_role(alice, bob_id, "moderator").await, StatusCode::OK);
            }
            "given by himself" => {
                let manager = c.role(alice, "Manager", &[Switch::ManageRoles]).await;
                assert_eq!(c.give(alice, bob_id, manager).await, DONE);
                assert_eq!(c.give(alice, bob_id, role).await, DONE);
                sqlx::query("UPDATE member_roles SET given_by = user_id WHERE role_id = $1")
                    .bind(role.as_uuid())
                    .execute(&c.pool)
                    .await
                    .unwrap();
            }
            _ => assert_eq!(c.give(alice, bob_id, role).await, DONE),
        }
        told_to_look(&mut app).await;
        let with_him = c.says(alice, lounge, json!({ "body": "hi" })).await;
        assert_eq!(hears(&mut app).await, Some(with_him.id), "{way}: gained");
        let pass = c.sit(bob, lounge).await.media.expect("a pass");
        assert!(media.enter(&pass));
        next_matching(&mut alices, "bob joining", |f| {
            matches!(f, ServerFrame::VoiceJoined(s) if s.user_id == bob_id).then_some(())
        })
        .await;

        let asked = media.asked_about(bob_id, lounge).len();
        match way {
            "taken" => {
                assert_eq!(c.take(alice, bob_id, role).await, StatusCode::OK);
            }
            "deleted" => assert_eq!(c.delete_role(alice, role).await, DONE),
            "unlisted" => {
                c.set_access(alice, lounge, closed_to(&[])).await;
            }
            "lowered" => {
                assert_eq!(c.set_role(alice, bob_id, "member").await, StatusCode::OK);
            }
            "given by himself" => {
                let roles = c.roles(alice).await;
                let manager = roles.iter().find(|r| r.name == "Manager").unwrap().id;
                let off = json!({ "switches": [] });
                assert_eq!(c.edit_role(alice, manager, off).await, DONE);
            }
            _ => {
                let path = format!("/v1/channels/{lounge}/bans/{bob_id}");
                let r = c
                    .ask(alice, Method::PUT, &path, &json!({ "reason": "" }))
                    .await;
                assert_eq!(r.status(), DONE, "a ban beats a role");
            }
        }
        assert!(c.seat(lounge, bob_id).is_none(), "{way}: out of the call");
        next_matching(&mut alices, "bob leaving", |f| {
            matches!(f, ServerFrame::VoiceLeft { user_id, .. } if user_id == bob_id).then_some(())
        })
        .await;
        let out = || {
            let since = media.asked_about(bob_id, lounge);
            since[asked..].iter().any(|a| matches!(a, Asked::Evict(_)))
        };
        assert!(eventually(out).await, "{way}: and from the sound of it");
        assert!(!c.reads(bob, lounge).await, "{way}");
        c.says(alice, lounge, json!({ "body": "without bob" }))
            .await;
        let with_him = c.says(alice, nearby, json!({ "body": "with bob" })).await;
        let heard = hears(&mut app).await;
        assert_eq!(heard, Some(with_him.id), "{way}: the first he hears");
    }
}

/// Roles only add; what a ban takes away no role gives (T100).
#[sqlx::test(migrations = "./migrations")]
async fn a_ban_beats_a_role(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob) = (&crew.c, &crew.alice, &crew.bob);
    let plans = crew.plans().await;
    let ban = format!("/v1/channels/{plans}/bans/{}", crew.bob_id);
    let mut app = c.gateway_with(bob, OLDER).await;
    let r = c
        .ask(alice, Method::PUT, &ban, &json!({ "reason": "" }))
        .await;
    assert_eq!(r.status(), DONE);
    crew.bob_gets(crew.raids).await;
    assert!(!c.reads(bob, plans).await && c.mine(bob, plans).await.is_none());
    c.says(alice, plans, json!({ "body": "without bob" })).await;
    assert_eq!(hears(&mut app).await, None);
    // Being added while the channel changes is no way in either.
    let again = json!({ "everyone": false, "roles": [crew.raids], "add": [crew.bob_id] });
    assert_eq!(c.try_access(alice, plans, again).await.status(), CONFLICT);
    // Lifted, the role counts again.
    let r = c.ask(alice, Method::DELETE, &ban, &json!({})).await;
    assert_eq!(r.status(), DONE);
    assert!(c.reads(bob, plans).await);
}

/// The owner reads no private channel they aren't in, and roles are no way around that.
#[sqlx::test(migrations = "./migrations")]
async fn running_the_workspace_is_no_way_in(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, raids) = (&crew.c, &crew.alice, crew.raids);
    let (ann, anns) = c.joined("ann", c.s.ws_a, "admin").await;
    let den = insert_channel(&c.pool, c.s.ws_a, "den", "private").await;
    add_channel_member(&c.pool, den, ann).await;
    let moderator = c.built_in(alice, BuiltInRole::Moderator).await;
    c.set_access(&anns, den, closed_to(&[raids, moderator]))
        .await;
    // Moderator is held by whoever stands above one too, so the owner sees it by that.
    assert!(c.reads(alice, den).await);
    c.set_access(&anns, den, closed_to(&[raids])).await;
    assert!(!c.reads(alice, den).await);
    assert_eq!(c.access(alice, den).await.status(), GONE);
    let r = c.try_access(alice, den, json!({ "everyone": true })).await;
    assert_eq!(r.status(), GONE);

    let unseen = async |token: &str| {
        let roles = c.roles(token).await.into_iter();
        let unseen = roles.filter(|r| r.opens_unseen).map(|r| r.id);
        unseen.collect::<Vec<_>>()
    };
    assert_eq!(unseen(alice).await, [raids], "told, not which channel");
    assert_eq!(
        (unseen(&anns).await, unseen(&crew.bob).await),
        (vec![], vec![])
    );
    for who in [c.s.alice, crew.bob_id] {
        assert_eq!(c.give(alice, who, raids).await, CONFLICT, "nor for another");
    }
    assert!(!c.reads(alice, den).await && !c.reads(&crew.bob, den).await);
    assert_eq!(
        c.give(&anns, crew.bob_id, raids).await,
        DONE,
        "someone in it may"
    );
    assert!(c.reads(&crew.bob, den).await);
    // Taking it opens nothing.
    assert_eq!(c.take(alice, crew.bob_id, raids).await, StatusCode::OK);

    // Moderator again, and an owner who is kept out: making one would let them in.
    c.set_access(&anns, den, closed_to(&[moderator])).await;
    sqlx::query("INSERT INTO channel_bans (channel_id, user_id) VALUES ($1, $2)")
        .bind(den.as_uuid())
        .bind(c.s.alice.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    for role in ["moderator", "admin"] {
        assert_eq!(
            c.set_role(alice, crew.bob_id, role).await,
            CONFLICT,
            "{role}"
        );
    }
    let made = c.set_role(&anns, crew.bob_id, "moderator").await;
    assert_eq!(made, StatusCode::OK);
    assert!(c.reads(&crew.bob, den).await);
}

/// What only some may do: the others still read, react and vote, and take back their own.
#[sqlx::test(migrations = "./migrations")]
async fn only_those_listed_post_and_everyone_reads(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob, here) = (&crew.c, &crew.alice, &crew.bob, crew.c.s.a_general);
    let (_, ann) = c.joined("ann", c.s.ws_a, "admin").await;
    let other = insert_channel(&c.pool, c.s.ws_a, "random", "public").await;
    let nearby = c.says(bob, other, json!({ "body": "nearby" })).await;
    let mine = c.says(bob, here, json!({ "body": "mine" })).await;
    let poll = json!({ "question": "Which?", "options": ["this", "that"] });
    let poll = c
        .says(alice, here, json!({ "body": "", "poll": poll }))
        .await;
    let option = poll.poll.as_ref().unwrap().options[0].id;
    let mut app = c.gateway_with(alice, OLDER).await;

    c.set_access(alice, here, only(ChannelUse::Post, &[crew.raids]))
        .await;
    let his = c.mine(bob, here).await.unwrap().access;
    assert!(!his.may(ChannelUse::Post) && !his.may(ChannelUse::Commands));
    assert_eq!(his.limits[0].roles[0].name, "Raid team");
    assert!(
        c.mine(&ann, here)
            .await
            .unwrap()
            .access
            .may(ChannelUse::Post)
    );

    let at = format!("/v1/channels/{here}");
    let key = ClientMessageId::new;
    let later = "2027-06-01T12:00:00Z";
    let writes = || {
        [
            (
                Method::POST,
                format!("{at}/messages"),
                json!({ "client_message_id": key(), "body": "hi" }),
            ),
            (
                Method::POST,
                format!("{at}/messages"),
                json!({ "client_message_id": key(), "body": "hi", "thread_root": poll.id }),
            ),
            (
                Method::PATCH,
                format!("{at}/messages/{}", mine.id),
                json!({ "body": "mine, edited" }),
            ),
            (Method::POST, format!("{at}/typing"), json!({})),
            (
                Method::POST,
                format!("{at}/scheduled"),
                json!({ "client_message_id": key(), "body": "hi", "send_at": later }),
            ),
            (
                Method::POST,
                format!("{at}/forwards"),
                json!({ "client_message_id": key(), "channel_id": other, "message_id": nearby.id }),
            ),
            (
                Method::POST,
                format!("{at}/attachments?name=a.txt"),
                json!({}),
            ),
        ]
    };
    for (method, path, body) in writes() {
        let r = c.ask(bob, method.clone(), &path, &body).await;
        assert_eq!(r.status(), REFUSED, "{method} {path}");
        let said: Value = r.json().await.unwrap();
        assert_eq!(
            said["error"]["message"], "only some roles may post here",
            "{said}"
        );
    }
    // Neither did anyone see him type.
    assert_eq!(hears(&mut app).await, None);
    for (method, path) in [
        (Method::GET, format!("{at}/messages")),
        (
            Method::PUT,
            format!("{at}/messages/{}/reactions/%F0%9F%91%8D", poll.id),
        ),
        (
            Method::PUT,
            format!("{at}/messages/{}/poll/votes/{option}", poll.id),
        ),
        (Method::DELETE, format!("{at}/messages/{}", mine.id)),
    ] {
        let r = c.ask(bob, method.clone(), &path, &json!({})).await;
        assert!(r.status().is_success(), "{method} {path}: {}", r.status());
    }
    assert_eq!(
        c.say(&ann, here, "admins may").await.status(),
        StatusCode::CREATED
    );

    crew.bob_gets(crew.raids).await;
    assert!(
        c.mine(bob, here)
            .await
            .unwrap()
            .access
            .may(ChannelUse::Post)
    );
    assert_eq!(
        c.say(bob, here, "now I may").await.status(),
        StatusCode::CREATED
    );
    // A limit whose last role is deleted stays one.
    assert_eq!(c.delete_role(alice, crew.raids).await, DONE);
    assert_eq!(c.say(bob, here, "and now?").await.status(), REFUSED);
    c.set_access(alice, here, json!({ "everyone": true })).await;
    assert_eq!(
        c.say(bob, here, "anyone may").await.status(),
        StatusCode::CREATED
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_message_that_waited_while_the_role_went_doesnt_land(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob, here) = (&crew.c, &crew.alice, &crew.bob, crew.c.s.a_general);
    c.set_access(alice, here, only(ChannelUse::Post, &[crew.raids]))
        .await;
    crew.bob_gets(crew.raids).await;
    let mut tx = c.pool.begin().await.unwrap();
    for sql in [
        "SELECT 1 FROM channels WHERE id = $1 FOR UPDATE",
        "DELETE FROM member_roles WHERE $1::uuid IS NOT NULL",
    ] {
        let done = sqlx::query(sql).bind(here.as_uuid());
        done.execute(&mut *tx).await.unwrap();
    }
    let taken = async {
        c.someone_waits().await;
        tx.commit().await.unwrap();
    };
    let (_, r) = tokio::join!(taken, c.say(bob, here, "late"));
    assert_eq!(r.status(), REFUSED);
}

#[sqlx::test(migrations = "./migrations")]
async fn what_was_ready_to_send_stays_unsent_and_says_why(pool: PgPool) {
    let config = Config {
        scheduled_every: Duration::from_millis(50),
        ..busy()
    };
    let crew = Crew::with(pool, config).await;
    let (c, alice, bob) = (&crew.c, &crew.alice, &crew.bob);
    let (here, plans) = (c.s.a_general, crew.plans().await);
    crew.bob_gets(crew.raids).await;
    for channel in [here, plans] {
        let later = "2027-06-01T12:00:00Z";
        let body =
            json!({ "client_message_id": ClientMessageId::new(), "body": "x", "send_at": later });
        let path = format!("/v1/channels/{channel}/scheduled");
        let r = c.ask(bob, Method::POST, &path, &body).await;
        assert!(r.status().is_success());
    }
    c.set_access(alice, here, only(ChannelUse::Post, &[])).await;
    assert_eq!(c.take(alice, crew.bob_id, crew.raids).await, StatusCode::OK);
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
    let r = c.ask(bob, Method::GET, "/v1/scheduled", &json!({})).await;
    let said = r.text().await.unwrap();
    assert!(
        said.contains("Only some roles may post there now."),
        "{said}"
    );
}

/// Joining, speaking, sharing and the camera are each their own, before a call and in one.
#[sqlx::test(migrations = "./migrations")]
async fn what_someone_may_do_in_a_call_follows_the_channel(pool: PgPool) {
    let media = FakeMedia::new();
    let config = Config {
        voice_recheck: Duration::from_secs(3600),
        voice_changes_per_user: (1000, Duration::from_secs(10)),
        ..media.config(Duration::from_secs(3600))
    };
    let crew = Crew::with(pool, config).await;
    let (c, alice, bob, bob_id) = (&crew.c, &crew.alice, &crew.bob, crew.bob_id);
    let lounge = c.room(alice, c.s.ws_a, "lounge", "public").await;
    let mut app = c.gateway_with(bob, OLDER).await;
    let enter = async |token: &str| {
        let pass = c.sit(token, lounge).await.media.expect("a pass");
        assert!(media.enter(&pass));
    };
    enter(bob).await;
    assert!(eventually(|| media.may_send(bob_id, lounge).as_deref() == Some(&ALL[..])).await);

    let rights = async |ws: &mut Ws| {
        next_matching(ws, "his rights", |f| match f {
            ServerFrame::VoiceRights {
                sources, reason, ..
            } => Some((sources, reason)),
            _ => None,
        })
        .await
    };
    let stage = json!({ "everyone": true, "limits": [
        { "what": "speak", "roles": [crew.raids] },
        { "what": "share", "roles": [] },
    ] });
    c.set_access(alice, lounge, stage).await;
    let (sources, why) = rights(&mut app).await;
    assert_eq!(why, Some(HeldBackBy::Limited));
    assert_eq!(
        sources,
        [MediaSource::Camera],
        "he listens, and may be seen"
    );
    let r = c
        .sound(bob, json!({ "self_mute": false, "self_deaf": false }))
        .await;
    assert_eq!(r.status(), REFUSED);
    let said: Value = r.json().await.unwrap();
    assert_eq!(said["error"]["message"], "only some roles may speak here");
    assert_eq!(c.share(bob).await.status(), REFUSED);
    assert!(c.camera_on(bob).await.status().is_success());

    // The role gives him the microphone back where he sits.
    crew.bob_gets(crew.raids).await;
    let (sources, _) = rights(&mut app).await;
    assert!(sources.contains(&MediaSource::Microphone));
    let r = c
        .sound(bob, json!({ "self_mute": false, "self_deaf": false }))
        .await;
    assert!(r.status().is_success());
    assert_eq!(c.take(alice, bob_id, crew.raids).await, StatusCode::OK);
    let state = c.seat(lounge, bob_id).unwrap();
    assert!(state.self_mute, "and shows as muted once it's gone");

    // Who may not join is out, may still read, and nobody saw them try.
    c.set_access(alice, lounge, only(ChannelUse::Join, &[crew.raids]))
        .await;
    assert!(c.seat(lounge, bob_id).is_none());
    let mut alices = c.gateway_with(alice, OLDER).await;
    let path = format!("/v1/channels/{lounge}/voice");
    let r = c.ask(bob, Method::PUT, &path, &json!({})).await;
    assert_eq!(
        (r.status(), error_code(r).await),
        (REFUSED, "forbidden".into())
    );
    assert!(c.reads(bob, lounge).await);
    let joined = tokio::time::timeout(Duration::from_millis(300), async {
        next_matching(&mut alices, "bob joining", |f| {
            matches!(f, ServerFrame::VoiceJoined(_)).then_some(())
        })
        .await;
    });
    assert!(joined.await.is_err());
    // Nor can someone be moved there.
    let studio = c.room(alice, c.s.ws_a, "studio", "public").await;
    c.sit(bob, studio).await;
    let body = json!({ "to": lounge, "user_ids": [bob_id] });
    let path = format!("/v1/channels/{studio}/voice/move");
    let r = c.ask(alice, Method::POST, &path, &body).await;
    let moved: Value = r.json().await.unwrap();
    assert_eq!(moved["people"][0]["outcome"], "cannot_join", "{moved}");
}

/// An app's bot is let in and held as a person is; a webhook posts where it was made to.
#[sqlx::test(migrations = "./migrations")]
async fn bots_go_by_the_same_and_a_webhook_stays(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob, here) = (&crew.c, &crew.alice, &crew.bob, crew.c.s.a_general);
    let scopes = ["messages:read", "messages:write", "commands"];
    let more =
        "events = [\"message.created\"]\n[[commands]]\nname = \"roll\"\ndescription = \"Roll\"\n";
    let app = c.bot_app(alice, "com.example.gw", &scopes, more).await;
    let bot = app.installation.bot.id;
    let path = format!("/v1/workspaces/{}/webhooks", c.s.ws_a);
    let body = json!({ "channel_id": here, "name": "Deploys" });
    let hook: WebhookCreatedResponse =
        (c.ask(alice, Method::POST, &path, &body).await.json().await).unwrap();
    let deploys = async || {
        let r = c.http.post(c.url(&hook.secrets.path));
        let r = r.json(&json!({ "text": "done" })).send().await.unwrap();
        r.status().is_success()
    };
    let commands = async |token: &str| {
        let path = format!("/v1/channels/{here}/commands");
        let r = c.ask(token, Method::GET, &path, &json!({})).await;
        let list: Value = r.json().await.unwrap();
        list["commands"].as_array().unwrap().len()
    };
    let roll = async |token: &str| {
        let body = json!({ "type": "command", "installation_id": app.installation.id,
                           "name": "roll", "text": "" });
        let path = format!("/v1/channels/{here}/interactions");
        c.ask(token, Method::POST, &path, &body).await.status()
    };
    assert!(deploys().await && commands(bob).await == 1);

    // Only some use commands: others aren't offered any.
    c.set_access(alice, here, only(ChannelUse::Commands, &[crew.raids]))
        .await;
    assert_eq!((commands(bob).await, roll(bob).await), (0, REFUSED));
    assert_eq!(
        (commands(alice).await, roll(alice).await),
        (1, StatusCode::ACCEPTED)
    );
    assert_eq!(
        c.say(bob, here, "still").await.status(),
        StatusCode::CREATED
    );

    // Only some post, and the bot isn't one: its commands couldn't be answered.
    c.set_access(alice, here, only(ChannelUse::Post, &[crew.raids]))
        .await;
    assert_eq!(c.bot_says(&app.token, here).await, REFUSED);
    assert_eq!((commands(alice).await, roll(alice).await), (0, GONE));
    assert!(deploys().await);
    assert_eq!(c.give(alice, bot, crew.raids).await, DONE);
    assert_eq!(c.bot_says(&app.token, here).await, StatusCode::CREATED);
    assert_eq!(commands(alice).await, 1);

    // Closed, it hears nothing more unless a role lets it in.
    c.bot_heard(&app.token).await;
    c.set_access(alice, here, closed_to(&[])).await;
    c.says(alice, here, json!({ "body": "without it" })).await;
    assert_eq!(c.bot_says(&app.token, here).await, GONE);
    assert!(deploys().await, "it was made to post there");
    assert_eq!(c.bot_heard(&app.token).await, []);
    c.set_access(alice, here, closed_to(&[crew.raids])).await;
    let with_it = c.says(alice, here, json!({ "body": "with it" })).await;
    assert_eq!(c.bot_heard(&app.token).await, [with_it.id]);
}

/// A report from a private channel stays with the moderators inside, also one a role let in;
/// an admin who can't read it is shown it only when there's none.
#[sqlx::test(migrations = "./migrations")]
async fn a_report_stays_with_a_moderator_a_role_let_in(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, ws) = (&crew.c, &crew.alice, crew.c.s.ws_a);
    let plans = crew.plans().await;
    let (_, ann) = c.joined("ann", ws, "admin").await;
    let (mira_id, mira) = c.joined("mira", ws, "moderator").await;
    crew.bob_gets(crew.raids).await;
    assert_eq!(c.give(alice, mira_id, crew.raids).await, DONE);
    let said = c.says(&crew.bob, plans, json!({ "body": "rude" })).await;
    let report = json!({ "message": { "channel_id": plans, "message_id": said.id },
                         "reason": "spam" });
    let r = c.ask(alice, Method::POST, "/v1/reports", &report).await;
    assert!(r.status().is_success(), "{:?}", r.text().await);
    let sees = async |token: &str| {
        let path = format!("/v1/workspaces/{ws}/reports");
        let r = c.get(token, &path).await;
        r.text().await.unwrap().contains(&said.id.to_string())
    };
    assert!(sees(&mira).await && !sees(&ann).await);
    assert_eq!(c.take(alice, mira_id, crew.raids).await, StatusCode::OK);
    assert!(!sees(&mira).await && sees(&ann).await);
}

/// Where a forward says it's from is told only if everyone who gets it knows that channel.
#[sqlx::test(migrations = "./migrations")]
async fn a_forward_names_its_channel_only_where_a_role_lets_nobody_new_in(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, here) = (&crew.c, &crew.alice, crew.c.s.a_general);
    let (plans, notes) = (crew.plans().await, crew.c.s.a_private);
    let said = c.says(alice, plans, json!({ "body": "secret" })).await;
    let forwarded = async |to: ChannelId| {
        let body = json!({ "client_message_id": ClientMessageId::new(),
                           "channel_id": plans, "message_id": said.id });
        let path = format!("/v1/channels/{to}/forwards");
        let r = c.ask(alice, Method::POST, &path, &body).await;
        assert!(r.status().is_success(), "{:?}", r.text().await);
        r.text().await.unwrap().contains("plans")
    };
    assert!(forwarded(notes).await, "alice alone reads both");
    // Someone sees the notes by a role that doesn't open the plans.
    let other = c.role(alice, "Other", &[]).await;
    c.set_access(alice, notes, closed_to(&[other])).await;
    crew.bob_gets(other).await;
    assert!(!forwarded(notes).await);
    crew.bob_gets(crew.raids).await;
    assert!(forwarded(notes).await);
    assert!(forwarded(here).await, "everyone in it reads both");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_channel_opens_again_only_if_nothing_was_said_behind_the_door(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob, here) = (&crew.c, &crew.alice, &crew.bob, crew.c.s.a_general);
    let root = c.says(alice, here, json!({ "body": "before" })).await;
    let everyone = || json!({ "everyone": true });
    assert!(c.set_access(alice, here, closed_to(&[])).await.may_open);
    let mut app = c.gateway_with(bob, OLDER).await;
    let open = c.set_access(alice, here, everyone()).await;
    assert!(open.everyone && open.people.is_empty());
    assert!(c.reads(bob, here).await);
    told_to_look(&mut app).await;
    let back = c.says(alice, here, json!({ "body": "hello again" })).await;
    assert_eq!(hears(&mut app).await, Some(back.id));

    // One word in a thread is enough.
    c.set_access(alice, here, closed_to(&[])).await;
    c.says(
        alice,
        here,
        json!({ "body": "between us", "thread_root": root.id }),
    )
    .await;
    let r = c.try_access(alice, here, everyone()).await;
    assert_eq!(r.status(), CONFLICT);
    let now: ChannelAccessResponse = c.access(alice, here).await.json().await.unwrap();
    assert!(!now.may_open && !c.reads(bob, here).await);
    // One that was always private never opens.
    let r = c.try_access(alice, c.s.a_private, everyone()).await;
    assert_eq!(r.status(), CONFLICT);
}

#[sqlx::test(migrations = "./migrations")]
async fn who_may_change_it_and_to_what(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob, here) = (&crew.c, &crew.alice, &crew.bob, crew.c.s.a_general);
    let (raids, bad) = (crew.raids, StatusCode::BAD_REQUEST);
    let r = c.try_access(bob, here, closed_to(&[])).await;
    assert_eq!(
        (r.status(), c.access(bob, here).await.status()),
        (REFUSED, REFUSED)
    );
    let manager = c.role(alice, "Channels", &[Switch::ManageChannels]).await;
    crew.bob_gets(manager).await;
    c.set_access(bob, here, only(ChannelUse::Post, &[raids]))
        .await;

    let everyone = c.built_in(alice, BuiltInRole::Everyone).await;
    let elsewhere: Uuid = sqlx::query_scalar(
        "SELECT id FROM workspace_roles WHERE workspace_id = $1 AND builtin = 'moderator'",
    )
    .bind(c.s.ws_b.as_uuid())
    .fetch_one(&c.pool)
    .await
    .unwrap();
    let limit = |what: &str| json!({ "what": what, "roles": [] });
    for (what, wanted, answer) in [
        ("everyone's role", closed_to(&[everyone]), bad),
        ("in a limit too", only(ChannelUse::Post, &[everyone]), bad),
        (
            "another workspace's",
            closed_to(&[RoleId::from_uuid(elsewhere)]),
            GONE,
        ),
        ("none there is", closed_to(&[RoleId::new()]), GONE),
        (
            "open and to a role",
            json!({ "everyone": true, "roles": [raids] }),
            bad,
        ),
        (
            "nobody to add",
            json!({ "everyone": true, "add": [c.s.bob] }),
            bad,
        ),
        ("no voice room", only(ChannelUse::Speak, &[]), bad),
        (
            "twice",
            json!({ "everyone": true, "limits": [limit("post"), limit("post")] }),
            bad,
        ),
        (
            "unheard of",
            json!({ "everyone": true, "limits": [limit("whisper")] }),
            bad,
        ),
        (
            "an outsider",
            json!({ "everyone": false, "add": [c.s.carol] }),
            GONE,
        ),
    ] {
        let r = c.try_access(alice, here, wanted).await;
        assert_eq!(r.status(), answer, "{what}");
    }
    let many: Vec<RoleId> = (0..21).map(|_| RoleId::new()).collect();
    assert_eq!(
        c.try_access(alice, here, closed_to(&many)).await.status(),
        bad
    );
    let r = c
        .post_json(alice, "/v1/dms", &json!({ "user_ids": [c.s.bob] }))
        .await;
    let talk: Value = r.json().await.unwrap();
    let talk: ChannelId = serde_json::from_value(talk["direct"]["id"].clone()).unwrap();
    let path = format!("/v1/workspaces/{}/rooms", c.s.ws_a);
    let r = c
        .ask(alice, Method::POST, &path, &json!({ "private": false }))
        .await;
    let room: Value = r.json().await.unwrap();
    let room: ChannelId = serde_json::from_value(room["channel"]["id"].clone()).unwrap();
    for channel in [talk, room] {
        assert_eq!(
            c.try_access(alice, channel, closed_to(&[])).await.status(),
            bad
        );
    }

    // On what someone else changed meanwhile, nothing: they haven't seen it.
    let mut stale = closed_to(&[raids]);
    stale["from"] = json!(1);
    let path = format!("/v1/channels/{here}/access");
    let r = c.ask(alice, Method::PUT, &path, &stale).await;
    assert_eq!(r.status(), CONFLICT);
    // The same again changes nothing, and isn't in the log.
    let before = c.audit(alice, c.s.ws_a).await.len();
    let now: ChannelAccessResponse = c.access(alice, here).await.json().await.unwrap();
    let same = c
        .set_access(alice, here, only(ChannelUse::Post, &[raids]))
        .await;
    assert_eq!((same, c.audit(alice, c.s.ws_a).await.len()), (now, before));

    // Nobody shuts themself out: bob sees the plans by his role alone.
    let plans = crew.plans().await;
    crew.bob_gets(raids).await;
    let r = c.try_access(bob, plans, closed_to(&[])).await;
    assert_eq!(r.status(), CONFLICT);
    assert!(c.reads(bob, plans).await);

    // An app that doesn't know it is answered as on any unknown route, and told nothing.
    let r = c.put_json(alice, &path, &json!({})).await;
    assert_eq!(error_code(r).await, "unknown_endpoint");
    let old: Value = c.get(bob, "/v1/workspaces").await.json().await.unwrap();
    assert!(!old.to_string().contains("Raid team"), "{old}");
}

/// Someone who sees it by a role is in it for as long as they have that role.
#[sqlx::test(migrations = "./migrations")]
async fn someone_in_by_a_role_isnt_removed_or_leaves_by_name(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob) = (&crew.c, &crew.alice, &crew.bob);
    let plans = crew.plans().await;
    crew.bob_gets(crew.raids).await;
    add_channel_member(&c.pool, plans, crew.bob_id).await;
    let path = format!("/v1/channels/{plans}/members/{}", crew.bob_id);
    for token in [alice, bob] {
        let r = c.ask(token, Method::DELETE, &path, &json!({})).await;
        assert_eq!(r.status(), CONFLICT);
    }
    assert_eq!(c.take(alice, crew.bob_id, crew.raids).await, StatusCode::OK);
    assert!(c.reads(bob, plans).await, "added by name too");
    let r = c.ask(alice, Method::DELETE, &path, &json!({})).await;
    assert!(r.status().is_success() && !c.reads(bob, plans).await);
}

/// Who may read a channel is asked one way for one person and another for all of them: both
/// say the same, whoever and whatever it is.
#[sqlx::test(migrations = "./migrations")]
async fn the_list_of_readers_and_each_ones_own_answer_agree(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice) = (&crew.c, &crew.alice);
    let plans = crew.plans().await;
    let moderator = c.built_in(alice, BuiltInRole::Moderator).await;
    let staff = insert_channel(&c.pool, c.s.ws_a, "staff", "private").await;
    add_channel_member(&c.pool, staff, c.s.alice).await;
    c.set_access(alice, staff, closed_to(&[moderator])).await;
    let mut people = vec![(c.s.alice, alice.clone()), (crew.bob_id, crew.bob.clone())];
    for (name, role) in [("ann", "admin"), ("mira", "moderator"), ("kim", "member")] {
        people.push(c.joined(name, c.s.ws_a, role).await);
    }
    let stranger = c.login("carol").await;
    assert_eq!(c.give(alice, people[4].0, crew.raids).await, DONE);
    crew.bob_gets(crew.raids).await;
    let ban = format!("/v1/channels/{plans}/bans/{}", crew.bob_id);
    let r = c
        .ask(alice, Method::PUT, &ban, &json!({ "reason": "" }))
        .await;
    assert_eq!(r.status(), DONE);
    for (channel, readers) in [
        (c.s.a_general, vec!["alice", "ann", "bob", "kim", "mira"]),
        (plans, vec!["alice", "kim"]),
        (staff, vec!["alice", "ann", "mira"]),
    ] {
        let path = format!("/v1/channels/{channel}/members");
        let list: Value = c.get(alice, &path).await.json().await.unwrap();
        let list = list["members"].as_array().unwrap().iter();
        let names: Vec<_> = list.map(|m| m["username"].as_str().unwrap()).collect();
        assert_eq!(names, readers);
        for (id, token) in &people {
            let listed = c.mine(token, channel).await.is_some();
            assert_eq!(listed, c.reads(token, channel).await, "{id}");
        }
        assert!(!c.reads(&stranger, channel).await);
    }
}
