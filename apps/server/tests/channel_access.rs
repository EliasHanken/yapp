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

use doors::{Doors, an_evening};
use futures_util::StreamExt;
use media::{ALL, Asked, FakeMedia, eventually};
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, day_ahead, error_code, next_matching};
use uuid::Uuid;
use yapp_domain::{ChannelId, ChannelUse, ClientMessageId, MessageId, RoleId, Switch, UserId};
use yapp_protocol::bot_gateway::BotServerFrame;
use yapp_protocol::channel_access::{ChannelAccessDto, ChannelAccessResponse};
use yapp_protocol::channel_events::{EventDto, EventPeopleResponse};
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
    /// Ask `what` of `event`, after its own path.
    async fn of_event(
        &self,
        token: &str,
        how: Method,
        event: &EventDto,
        what: &str,
        body: Value,
    ) -> Response {
        let path = format!(
            "/v1/channels/{}/events/{}{what}",
            event.channel_id, event.id
        );
        self.ask(token, how, &path, &body).await
    }

    /// `token` says they're going to `event`, or (`false`) aren't.
    async fn goes(&self, token: &str, event: &EventDto, going: bool) -> StatusCode {
        let date = json!(event.dates[0]);
        let path = format!("/going/{}", date["day"].as_str().unwrap());
        let body = json!({ "going": going, "starts_at": date["starts_at"] });
        let r = self.of_event(token, Method::PUT, event, &path, body);
        r.await.status()
    }

    /// Who's going to `event`, by name.
    async fn going(&self, token: &str, event: &EventDto) -> Vec<String> {
        let date = json!(event.dates[0]);
        let path = format!("/going/{}", date["day"].as_str().unwrap());
        let r = self.of_event(token, Method::GET, event, &path, json!({}));
        let people: EventPeopleResponse = r.await.json().await.unwrap();
        people.people.into_iter().map(|p| p.username).collect()
    }

    /// What's coming, as `token` sees it.
    async fn events(&self, token: &str) -> Vec<EventDto> {
        let r = self.ask(token, Method::GET, "/v1/events", &json!({})).await;
        let list: Value = r.json().await.unwrap();
        serde_json::from_value(list["events"].clone()).unwrap()
    }

    /// How many lines `token`'s Activity has.
    async fn activity(&self, token: &str) -> usize {
        let r = self.ask(token, Method::GET, "/v1/inbox", &json!({})).await;
        let list: Value = r.json().await.unwrap();
        list["items"].as_array().unwrap().len()
    }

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

/// What a refusal says.
async fn said(r: Response) -> String {
    let body: Value = r.json().await.unwrap();
    body["error"]["message"].as_str().unwrap().to_owned()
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

/// As [`told_to_look`], and not again in the next moment. `why` is what was done.
async fn told_once(ws: &mut Ws, why: &str) {
    let mut told = 0;
    let mut end = tokio::time::Instant::now() + Duration::from_secs(2);
    while let Ok(Some(Ok(frame))) = tokio::time::timeout_at(end, ws.next()).await {
        let Ok(text) = frame.into_text() else {
            continue;
        };
        if let Ok(Some(ServerFrame::DirectoryChanged)) = ServerFrame::decode(&text) {
            told += 1;
            end = tokio::time::Instant::now() + Duration::from_millis(150);
        }
    }
    assert_eq!(told, 1, "{why}");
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
        log.contains(&(AuditAction::ChannelClosed, said.into())),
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

    // Moderator now, and an owner who is kept out: making one would let them in.
    // Moderator is held by whoever stands above one too, so the owner sees it by that.
    c.set_access(&anns, den, closed_to(&[moderator])).await;
    assert!(c.reads(alice, den).await);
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
    let later = format!("{}T12:00:00Z", day_ahead());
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
        let later = format!("{}T12:00:00Z", day_ahead());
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

/// Keeping order in a room doesn't take being let into its call.
#[sqlx::test(migrations = "./migrations")]
async fn a_moderator_who_may_not_join_still_disconnects(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob_id) = (&crew.c, &crew.alice, crew.bob_id);
    let (_, miras) = c.joined("mira", c.s.ws_a, "moderator").await;
    let lounge = c.room(alice, c.s.ws_a, "lounge", "public").await;
    let studio = c.room(alice, c.s.ws_a, "studio", "public").await;
    crew.bob_gets(crew.raids).await;
    c.set_access(alice, lounge, only(ChannelUse::Join, &[crew.raids]))
        .await;
    let _bobs = c.gateway_with(&crew.bob, OLDER).await;
    c.sit(&crew.bob, lounge).await;
    // Moving is still between rooms you may join yourself.
    let path = format!("/v1/channels/{lounge}/voice/move");
    let over = json!({ "to": studio, "user_ids": [bob_id] });
    let r = c.ask(&miras, Method::POST, &path, &over).await;
    assert_eq!(r.status(), GONE);
    assert!(c.seat(lounge, bob_id).is_some());
    let path = format!("/v1/channels/{lounge}/voice/{bob_id}");
    let r = c.ask(&miras, Method::DELETE, &path, &json!({})).await;
    assert_eq!(r.status(), DONE);
    assert!(c.seat(lounge, bob_id).is_none());
    // A room she can't see is as unknown as one that isn't there.
    c.set_access(alice, lounge, closed_to(&[crew.raids])).await;
    c.sit(&crew.bob, lounge).await;
    let r = c.ask(&miras, Method::DELETE, &path, &json!({})).await;
    assert_eq!(r.status(), GONE);
    assert!(c.seat(lounge, bob_id).is_some());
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
    let body =
        json!({ "channel_id": here, "name": "Deploys", "proof": { "password": support::PW } });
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
    c.says(alice, here, json!({ "body": "before" })).await;
    let everyone = || json!({ "everyone": true });
    assert!(c.set_access(alice, here, closed_to(&[])).await.may_open);
    let mut app = c.gateway_with(bob, OLDER).await;
    let open = c.set_access(alice, here, everyone()).await;
    assert!(open.everyone && open.people.is_empty());
    assert!(c.reads(bob, here).await);
    told_to_look(&mut app).await;
    let back = c.says(alice, here, json!({ "body": "hello again" })).await;
    assert_eq!(hears(&mut app).await, Some(back.id));

    // Whatever was done behind the door is enough: a message moves the channel on in one way,
    // a reply, an edit and a reaction in another.
    let at = |ch: ChannelId, m: MessageId| format!("/v1/channels/{ch}/messages/{m}");
    for what in ["a message", "a reply", "an edit", "a reaction"] {
        let room = insert_channel(&c.pool, c.s.ws_a, &what.replace(' ', "-"), "public").await;
        let root = c.says(alice, room, json!({ "body": "before" })).await.id;
        assert!(c.set_access(alice, room, closed_to(&[])).await.may_open);
        let r = match what {
            "a message" => c.say(alice, room, "between us").await,
            "a reply" => {
                let reply = json!({ "client_message_id": ClientMessageId::new(),
                                    "body": "between us", "thread_root": root });
                let path = format!("/v1/channels/{room}/messages");
                c.ask(alice, Method::POST, &path, &reply).await
            }
            "an edit" => {
                let edit = json!({ "body": "before, and more" });
                c.ask(alice, Method::PATCH, &at(room, root), &edit).await
            }
            _ => {
                let path = format!("{}/reactions/%F0%9F%91%8D", at(room, root));
                c.ask(alice, Method::PUT, &path, &json!({})).await
            }
        };
        assert!(r.status().is_success(), "{what}: {}", r.status());
        let r = c.try_access(alice, room, everyone()).await;
        assert_eq!(r.status(), CONFLICT, "{what}");
        let now: ChannelAccessResponse = c.access(alice, room).await.json().await.unwrap();
        assert!(!now.may_open && !c.reads(bob, room).await, "{what}");
    }
    // One that was always private never opens.
    let r = c.try_access(alice, c.s.a_private, everyone()).await;
    assert_eq!(r.status(), CONFLICT);
}

/// Both looked at the same version: one of them has to look again.
#[sqlx::test(migrations = "./migrations")]
async fn of_two_changes_at_the_same_time_one_counts(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, here) = (&crew.c, &crew.alice, crew.c.s.a_general);
    let (_, anns) = c.joined("ann", c.s.ws_a, "admin").await;
    let mut tx = c.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM channels WHERE id = $1 FOR UPDATE")
        .bind(here.as_uuid())
        .execute(&mut *tx)
        .await
        .unwrap();
    let both_wait = async {
        c.so_many_wait(2).await;
        tx.commit().await.unwrap();
    };
    let (post, commands) = (ChannelUse::Post, ChannelUse::Commands);
    let (_, one, other) = tokio::join!(
        both_wait,
        c.try_access(alice, here, only(post, &[])),
        c.try_access(&anns, here, only(commands, &[]))
    );
    let mut answers = [one.status(), other.status()];
    answers.sort();
    assert_eq!(answers, [StatusCode::OK, CONFLICT]);
    let now: ChannelAccessResponse = c.access(alice, here).await.json().await.unwrap();
    assert_eq!((now.version, now.limits.len()), (2, 1));
}

/// A message on its way when the channel is to be opened was written behind the door.
#[sqlx::test(migrations = "./migrations")]
async fn a_message_on_its_way_keeps_a_channel_closed(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob, here) = (&crew.c, &crew.alice, &crew.bob, crew.c.s.a_general);
    c.set_access(alice, here, closed_to(&[])).await;
    // As posting does it: the channel's next number, then the rest.
    let mut tx = c.pool.begin().await.unwrap();
    sqlx::query("UPDATE channels SET last_seq = last_seq + 1 WHERE id = $1")
        .bind(here.as_uuid())
        .execute(&mut *tx)
        .await
        .unwrap();
    let sent = async {
        c.someone_waits().await;
        tx.commit().await.unwrap();
    };
    let everyone = json!({ "everyone": true });
    let (_, r) = tokio::join!(sent, c.try_access(alice, here, everyone));
    assert_eq!(r.status(), CONFLICT);
    assert!(!c.reads(bob, here).await);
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

/// Someone who sees it by a role is in it for as long as they have that role: taking them
/// out by name ends what was by name, and says that the role still lets them in.
#[sqlx::test(migrations = "./migrations")]
async fn someone_in_by_a_role_isnt_removed_or_leaves_by_name(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob) = (&crew.c, &crew.alice, &crew.bob);
    let plans = crew.plans().await;
    let path = format!("/v1/channels/{plans}/members/{}", crew.bob_id);
    for (token, whose) in [(alice, "a role of theirs"), (bob, "a role of yours")] {
        crew.bob_gets(crew.raids).await;
        add_channel_member(&c.pool, plans, crew.bob_id).await;
        // The second time there's nothing by name left to take away.
        for by_name_too in [true, false] {
            let r = c.ask(token, Method::DELETE, &path, &json!({})).await;
            assert_eq!(r.status(), CONFLICT);
            let said = said(r).await;
            assert!(said.contains(whose), "{said}");
            assert_eq!(said.contains("by name"), by_name_too, "{said}");
            assert!(c.reads(bob, plans).await);
        }
        assert_eq!(c.take(alice, crew.bob_id, crew.raids).await, StatusCode::OK);
        assert!(!c.reads(bob, plans).await, "nothing by name outlasts it");
    }
}

/// Or it would be a way to keep what a role gives when the role is taken.
#[sqlx::test(migrations = "./migrations")]
async fn someone_in_by_a_role_doesnt_add_themselves_by_name(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob) = (&crew.c, &crew.alice, &crew.bob);
    let plans = crew.plans().await;
    crew.bob_gets(crew.raids).await;
    let path = format!("/v1/channels/{plans}/members/{}", crew.bob_id);
    let r = c.ask(bob, Method::PUT, &path, &json!({})).await;
    assert_eq!(r.status(), CONFLICT);
    assert_eq!(c.take(alice, crew.bob_id, crew.raids).await, StatusCode::OK);
    assert!(!c.reads(bob, plans).await);
    // Whoever manages channels could as well add themselves on its page.
    let manager = c.role(alice, "Channels", &[Switch::ManageChannels]).await;
    crew.bob_gets(manager).await;
    crew.bob_gets(crew.raids).await;
    let r = c.ask(bob, Method::PUT, &path, &json!({})).await;
    assert_eq!(r.status(), DONE);
    assert_eq!(c.take(alice, crew.bob_id, crew.raids).await, StatusCode::OK);
    assert!(c.reads(bob, plans).await);
}

/// Bob reads the channel when he asks to add Kim, and no longer when it's his turn.
#[sqlx::test(migrations = "./migrations")]
async fn someone_it_closed_to_meanwhile_adds_nobody(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, here) = (&crew.c, crew.c.s.a_general);
    let (kim, kims) = c.joined("kim", c.s.ws_a, "member").await;
    let mut tx = c.pool.begin().await.unwrap();
    sqlx::query("UPDATE channels SET kind = 'private' WHERE id = $1")
        .bind(here.as_uuid())
        .execute(&mut *tx)
        .await
        .unwrap();
    // As the page has it: nobody else changes the row until it's done.
    sqlx::query("SELECT 1 FROM channels WHERE id = $1 FOR UPDATE")
        .bind(here.as_uuid())
        .execute(&mut *tx)
        .await
        .unwrap();
    let closed = async {
        c.someone_waits().await;
        tx.commit().await.unwrap();
    };
    let (path, nothing) = (format!("/v1/channels/{here}/members/{kim}"), json!({}));
    let (_, r) = tokio::join!(closed, c.ask(&crew.bob, Method::PUT, &path, &nothing));
    assert_eq!(r.status(), GONE);
    assert!(!c.reads(&kims, here).await);
}

/// Managing channels is no way to put the owner and the admins out of one, in one step or
/// in two.
#[sqlx::test(migrations = "./migrations")]
async fn nobody_is_shut_out_by_someone_below_them(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob, here) = (&crew.c, &crew.alice, &crew.bob, crew.c.s.a_general);
    let (ann, anns) = c.joined("ann", c.s.ws_a, "admin").await;
    let (kim, kims) = c.joined("kim", c.s.ws_a, "member").await;
    let manager = c.role(alice, "Channels", &[Switch::ManageChannels]).await;
    crew.bob_gets(manager).await;
    let closed = |add: &[UserId]| json!({ "everyone": false, "add": add });
    let logged = c.audit(alice, c.s.ws_a).await.len();
    for (add, named, not_named) in [
        (vec![], vec!["ann", "alice"], "kim"),
        (vec![c.s.alice], vec!["ann"], "alice"),
    ] {
        let r = c.try_access(bob, here, closed(&add)).await;
        assert_eq!(r.status(), CONFLICT);
        let said = said(r).await.to_lowercase();
        assert!(named.iter().all(|n| said.contains(n)), "{said}");
        assert!(!said.contains(not_named), "{said}");
        assert!(said.contains("by name") && said.contains("role"), "{said}");
    }
    assert!(c.reads(&kims, here).await && c.reads(&anns, here).await);
    assert_eq!(c.audit(alice, c.s.ws_a).await.len(), logged);

    // Listing their role lets them in as well as naming them does.
    let admin = c.built_in(alice, BuiltInRole::Admin).await;
    c.set_access(bob, here, closed_to(&[admin])).await;
    assert!(c.reads(&anns, here).await && !c.reads(&kims, here).await);
    let r = c.try_access(bob, here, closed_to(&[])).await;
    assert_eq!(r.status(), CONFLICT, "nor once it's private");
    c.set_access(bob, here, closed(&[c.s.alice, ann, kim]))
        .await;
    let take_out = async |token: &str, who: UserId| {
        let path = format!("/v1/channels/{here}/members/{who}");
        c.ask(token, Method::DELETE, &path, &json!({})).await
    };
    for above in [ann, c.s.alice] {
        let r = take_out(bob, above).await;
        assert_eq!(r.status(), CONFLICT);
        let said = said(r).await;
        assert!(said.contains("above you"), "{said}");
    }
    assert_eq!(take_out(bob, kim).await.status(), DONE);
    // An admin is held by the owner alone.
    assert_eq!(take_out(&anns, c.s.alice).await.status(), CONFLICT);
    assert_eq!(take_out(alice, ann).await.status(), DONE);
}

/// They knew the channel until then; of what's done in it since they read nothing.
#[sqlx::test(migrations = "./migrations")]
async fn admins_read_that_a_channel_closed_and_nothing_after(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, here, ws) = (&crew.c, &crew.alice, crew.c.s.a_general, crew.c.s.ws_a);
    let (_, anns) = c.joined("ann", ws, "admin").await;
    let (_, abes) = c.joined("abe", ws, "admin").await;
    let (banned, banneds) = c.joined("banned", ws, "admin").await;
    let (_, miras) = c.joined("mira", ws, "moderator").await;
    let path = format!("/v1/channels/{here}/bans/{banned}");
    let body = json!({ "reason": "" });
    assert_eq!(c.ask(alice, Method::PUT, &path, &body).await.status(), DONE);
    let before = c.audit(&abes, ws).await.len();

    let close = json!({ "everyone": false, "add": [c.s.alice] });
    c.set_access(&anns, here, close).await;
    let closed = (
        AuditAction::ChannelClosed,
        "#general: seen by 2 people added".to_owned(),
    );
    let (_, lates) = c.joined("late", ws, "admin").await;
    let name = json!({ "name": "secret-plans" });
    let path = format!("/v1/channels/{here}/name");
    let r = c.ask(&anns, Method::PUT, &path, &name).await;
    assert!(r.status().is_success(), "{}", r.status());
    c.set_access(&anns, here, closed_to(&[crew.raids])).await;

    let abe_reads = c.audit(&abes, ws).await;
    assert_eq!(abe_reads.len(), before + 1, "{abe_reads:?}");
    assert_eq!(abe_reads[0], closed);
    for (who, token) in [
        ("a moderator", &miras),
        ("an admin kept out of it", &banneds),
        ("an admin who came later", &lates),
    ] {
        let log = c.audit(token, ws).await;
        assert!(!log.contains(&closed), "{who}: {log:?}");
        assert!(
            !format!("{log:?}").contains("secret-plans"),
            "{who}: {log:?}"
        );
    }
    // Those in it read all of it.
    let log = c.audit(alice, ws).await;
    let changed = "#secret-plans: seen by Raid team, 2 people added";
    let changed = (AuditAction::ChannelAccessChanged, changed.to_owned());
    assert!(log.contains(&closed) && log.contains(&changed), "{log:?}");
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

// Events (`events.v1`) go by their channel.

/// Bob answers alice's event in a channel a role opens for him, and loses the role.
#[sqlx::test(migrations = "./migrations")]
async fn an_event_goes_with_its_channel_and_comes_back_with_it(pool: PgPool) {
    let config = Config {
        scheduled_every: Duration::from_millis(30),
        ..busy()
    };
    let crew = Crew::with(pool, config).await;
    let (c, alice, bob, bob_id) = (&crew.c, &crew.alice, &crew.bob, crew.bob_id);
    let plans = crew.plans().await;
    crew.bob_gets(crew.raids).await;
    let evening = c.holds_event(alice, plans, an_evening()).await;
    let off = c.holds_event(alice, plans, an_evening()).await;
    let moved = c.holds_event(alice, plans, an_evening()).await;
    for event in [&evening, &off, &moved] {
        assert_eq!(c.goes(bob, event, true).await, StatusCode::OK);
    }
    let mut later = an_evening();
    later["starts"]["clock"] = json!("19:00");
    let later = json!({ "version": moved.version, "event": later });
    let r = c.of_event(alice, Method::PUT, &moved, "", later).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(c.events(bob).await.len(), 3);
    assert_eq!(c.activity(bob).await, 1, "one has a new time");

    assert_eq!(c.take(alice, bob_id, crew.raids).await, StatusCode::OK);
    assert!(c.events(bob).await.is_empty());
    assert_eq!(c.activity(bob).await, 0);
    assert_eq!(c.goes(bob, &evening, false).await, GONE);
    assert!(c.going(alice, &evening).await.is_empty(), "nor is he named");
    // His reminder's time comes, and the other one is called off: he hears of neither.
    let due = "UPDATE channel_event_reminders SET remind_at = now() WHERE event_id = $1";
    let due = sqlx::query(due).bind(evening.id.as_uuid());
    due.execute(&c.pool).await.unwrap();
    let decided = "SELECT NOT EXISTS (SELECT 1 FROM channel_event_reminders \
                   WHERE event_id = $1 AND told_at IS NULL)";
    for tries in 0.. {
        let decided = sqlx::query_scalar(decided).bind(evening.id.as_uuid());
        if decided.fetch_one(&c.pool).await.unwrap() {
            break;
        }
        assert!(tries < 500, "his reminder is never decided");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let r = c.of_event(alice, Method::POST, &off, "/cancel", json!({}));
    assert_eq!(r.await.status(), StatusCode::OK);

    crew.bob_gets(crew.raids).await;
    let back = c.events(bob).await;
    assert_eq!(back.len(), 3);
    let same = back.iter().find(|e| e.id == evening.id).unwrap();
    let mine = same.mine.as_ref().unwrap();
    assert_eq!((mine.going.len(), mine.reminder), (1, None));
    assert_eq!(c.going(alice, &evening).await, ["bob"]);
    assert_eq!(c.activity(bob).await, 1, "what he had heard before");
}

/// An open card says who's going: without him once the channel is shut to him, and with him
/// when it's his again.
#[sqlx::test(migrations = "./migrations")]
async fn an_open_event_says_at_once_that_someone_lost_its_channel(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob, bob_id) = (&crew.c, &crew.alice, &crew.bob, crew.bob_id);
    let plans = crew.plans().await;
    crew.bob_gets(crew.raids).await;
    let evening = c.holds_event(alice, plans, an_evening()).await;
    let unanswered = c.holds_event(alice, plans, an_evening()).await;
    assert_eq!(c.goes(bob, &evening, true).await, StatusCode::OK);
    let mut alices = c.gateway_with(alice, &["resume.v1", "events.v1"]).await;
    let mut going = async || {
        next_matching(&mut alices, "event.changed", |f| match f {
            ServerFrame::EventChanged(change) => {
                assert_ne!(change.message_id, unanswered.message_id, "nothing to say");
                Some(change.event.dates[0].going_count)
            }
            _ => None,
        })
        .await
    };
    assert_eq!(c.take(alice, bob_id, crew.raids).await, StatusCode::OK);
    assert_eq!(going().await, 0);
    crew.bob_gets(crew.raids).await;
    assert_eq!(going().await, 1);
    // By the channel's own page, too.
    c.set_access(alice, plans, closed_to(&[])).await;
    assert_eq!(going().await, 0);
}

/// The card counts without those it was closed to, which nobody did there: a slip is still
/// put right. An answer is something someone did.
#[sqlx::test(migrations = "./migrations")]
async fn closing_a_channel_with_an_event_can_be_undone_until_someone_answers(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob, here) = (&crew.c, &crew.alice, &crew.bob, crew.c.s.a_general);
    let evening = c.holds_event(alice, here, an_evening()).await;
    assert_eq!(c.goes(bob, &evening, true).await, StatusCode::OK);
    let mut alices = c.gateway_with(alice, &["resume.v1", "events.v1"]).await;
    assert!(c.set_access(alice, here, closed_to(&[])).await.may_open);
    let counted = next_matching(&mut alices, "event.changed", |f| match f {
        ServerFrame::EventChanged(change) => Some(change.event.dates[0].going_count),
        _ => None,
    });
    assert_eq!(counted.await, 0);
    let opened = c.set_access(alice, here, json!({ "everyone": true })).await;
    assert!(opened.everyone);

    assert!(c.set_access(alice, here, closed_to(&[])).await.may_open);
    assert_eq!(c.goes(alice, &evening, true).await, StatusCode::OK);
    let now: ChannelAccessResponse = c.access(alice, here).await.json().await.unwrap();
    assert!(!now.may_open);
}

/// The card is counted again when someone who's going loses the channel. That's nothing
/// anyone did there, but what was done there before it still counts.
#[sqlx::test(migrations = "./migrations")]
async fn counting_again_doesnt_open_a_channel_someone_wrote_in(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob) = (&crew.c, &crew.alice, &crew.bob);
    for what in ["nothing", "a message", "a reaction"] {
        let room = insert_channel(&c.pool, c.s.ws_a, &what.replace(' ', "-"), "public").await;
        crew.bob_gets(crew.raids).await;
        let evening = c.holds_event(alice, room, an_evening()).await;
        assert_eq!(c.goes(bob, &evening, true).await, StatusCode::OK);
        let closed = c.set_access(alice, room, closed_to(&[crew.raids])).await;
        assert!(closed.may_open, "{what}");
        let done = match what {
            "a message" => c.say(alice, room, "between us").await.status(),
            "a reaction" => {
                let on = evening.message_id;
                let path = format!("/v1/channels/{room}/messages/{on}/reactions/%F0%9F%91%8D");
                (c.ask(alice, Method::PUT, &path, &json!({})).await).status()
            }
            _ => StatusCode::OK,
        };
        assert!(done.is_success(), "{what}: {done}");
        let mut alices = c.gateway_with(alice, &["resume.v1", "events.v1"]).await;
        assert_eq!(c.take(alice, crew.bob_id, crew.raids).await, StatusCode::OK);
        let counted = next_matching(&mut alices, "event.changed", |f| match f {
            ServerFrame::EventChanged(change) if change.message_id == evening.message_id => {
                Some(change.event.dates[0].going_count)
            }
            _ => None,
        });
        assert_eq!(counted.await, 0, "{what}");
        let now: ChannelAccessResponse = c.access(alice, room).await.json().await.unwrap();
        assert_eq!(now.may_open, what == "nothing", "{what}");
    }
}

/// Whoever stays in a channel hears of each who comes or goes, however that happens, or their
/// list of its people would go on naming them. Once each time: they fetch the list then.
#[sqlx::test(migrations = "./migrations")]
async fn those_who_stay_hear_who_came_and_who_went(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob) = (&crew.c, &crew.alice, crew.bob_id);
    let plans = crew.plans().await;
    let nothing = json!({});
    let member = format!("/v1/channels/{plans}/members/{bob}");
    let ban = format!("/v1/channels/{plans}/bans/{bob}");
    let mut alices = c.gateway_with(alice, OLDER).await;
    let by_name = async |how: Method| {
        let r = c.ask(alice, how, &member, &nothing).await;
        assert_eq!(r.status(), DONE);
    };

    crew.bob_gets(crew.raids).await;
    told_once(&mut alices, "came by a role").await;
    assert_eq!(c.take(alice, bob, crew.raids).await, StatusCode::OK);
    told_once(&mut alices, "went by a role").await;
    by_name(Method::PUT).await;
    told_once(&mut alices, "came by name").await;
    let r = c.ask(alice, Method::PUT, &ban, &nothing).await;
    assert_eq!(r.status(), DONE, "{}", r.text().await.unwrap());
    told_once(&mut alices, "is kept out").await;
    let r = c.ask(alice, Method::DELETE, &ban, &nothing).await;
    assert_eq!(r.status(), DONE);
    told_once(&mut alices, "is let back in").await;
    by_name(Method::DELETE).await;
    told_once(&mut alices, "went by name").await;
    crew.bob_gets(crew.raids).await;
    told_once(&mut alices, "came again").await;
    assert_eq!(c.delete_role(alice, crew.raids).await, DONE);
    told_once(&mut alices, "went with the role").await;
}

/// Reading is enough to answer one. Making, changing and cancelling one is writing.
#[sqlx::test(migrations = "./migrations")]
async fn whoever_only_reads_a_channel_answers_its_events_and_makes_none(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob, here) = (&crew.c, &crew.alice, &crew.bob, crew.c.s.a_general);
    let alices = c.holds_event(alice, here, an_evening()).await;
    let bobs = c.holds_event(bob, here, an_evening()).await;
    c.set_access(alice, here, only(ChannelUse::Post, &[crew.raids]))
        .await;
    assert_eq!(c.goes(bob, &alices, true).await, StatusCode::OK);
    let interested = json!({ "interested": true, "remind": "hour" });
    let r = c.of_event(bob, Method::PUT, &alices, "/interest", interested);
    assert_eq!(r.await.status(), StatusCode::OK);

    let make = json!({ "client_message_id": ClientMessageId::new(), "event": an_evening() });
    let change = json!({ "version": bobs.version, "event": an_evening() });
    let path = format!("/v1/channels/{here}/events");
    let writes = async || {
        [
            c.ask(bob, Method::POST, &path, &make).await,
            c.of_event(bob, Method::PUT, &bobs, "", change.clone())
                .await,
            c.of_event(bob, Method::POST, &bobs, "/cancel", json!({}))
                .await,
        ]
    };
    for r in writes().await {
        assert_eq!(r.status(), REFUSED);
        assert_eq!(said(r).await, "only some roles may post here");
    }
    crew.bob_gets(crew.raids).await;
    for r in writes().await {
        assert!(r.status().is_success(), "{}", r.status());
    }
}

/// An event in a voice room: named to whoever sees the room, and no way in for more.
#[sqlx::test(migrations = "./migrations")]
async fn an_events_voice_room_keeps_its_own_door(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob) = (&crew.c, &crew.alice, &crew.bob);
    let studio = c.room(alice, c.s.ws_a, "studio", "public").await;
    let mut evening = an_evening();
    evening["voice_channel"] = json!(studio);
    c.holds_event(alice, c.s.a_general, evening).await;
    let _bobs = c.gateway_with(bob, OLDER).await;
    let room = async || {
        let event = c.events(bob).await.remove(0);
        let way_in = format!("/v1/channels/{studio}/voice");
        let r = c.ask(bob, Method::PUT, &way_in, &json!({})).await;
        (
            event.in_voice,
            event.mine.unwrap().voice_channel,
            r.status(),
        )
    };
    c.set_access(alice, studio, only(ChannelUse::Join, &[crew.raids]))
        .await;
    assert_eq!(room().await, (true, Some(studio), REFUSED));
    c.set_access(alice, studio, closed_to(&[crew.raids])).await;
    assert_eq!(room().await, (true, None, GONE));
}

/// Who's going is said among those who were let in, so it keeps a channel closed as a
/// message does; who's interested is said to nobody.
#[sqlx::test(migrations = "./migrations")]
async fn an_answer_behind_the_door_keeps_a_channel_closed(pool: PgPool) {
    let crew = Crew::new(pool).await;
    let (c, alice, bob, here) = (&crew.c, &crew.alice, &crew.bob, crew.c.s.a_general);
    crew.bob_gets(crew.raids).await;
    let event = c.holds_event(alice, here, an_evening()).await;
    c.set_access(alice, here, closed_to(&[crew.raids])).await;
    let may_open = async || {
        let now: ChannelAccessResponse = c.access(alice, here).await.json().await.unwrap();
        now.may_open
    };
    let interested = json!({ "interested": true });
    let r = c.of_event(bob, Method::PUT, &event, "/interest", interested);
    assert_eq!(r.await.status(), StatusCode::OK);
    assert!(may_open().await);
    assert_eq!(c.goes(bob, &event, true).await, StatusCode::OK);
    assert!(!may_open().await);
    let r = c.try_access(alice, here, json!({ "everyone": true })).await;
    assert_eq!(r.status(), CONFLICT);
}
