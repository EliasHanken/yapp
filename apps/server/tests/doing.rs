//! What someone is doing, for their friends (`doing.v1`, docs/plans/2026-12-30-playing.md):
//! who's told, who never is, when it ends, and that it's kept nowhere.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod apps;
#[path = "support/bot_gateway.rs"]
mod bot_gateway;
#[path = "support/hub.rs"]
mod hub;
#[path = "support/mod.rs"]
mod support;

use std::io::Read;
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, PW, Ws, comes_true, error_code};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{Presence, SessionId, UserId};
use yapp_protocol::doing::{DoingDto, DoingKind};
use yapp_protocol::gateway::ServerFrame;
use yapp_server::app::Config;
use yapp_server::hub::{ConnId, Hub, KillSwitch, Registration, Watchers};

const DOING: &str = "doing.v1";
/// A made-up game, so that whatever has its name got it from here.
const GAME: &str = "Quillfeather Harbour";
const OTHER: &str = "Marrowdeep Nine";
const QUIET: Duration = Duration::from_millis(400);

/// What a device heard: who does what, or nothing any more.
type Heard = Vec<(UserId, Option<String>)>;

fn plays(user: UserId, name: &str) -> (UserId, Option<String>) {
    (user, Some(name.to_owned()))
}

impl Ctx {
    async fn ask(&self, method: Method, token: &str, path: &str, body: Value) -> reqwest::Response {
        self.http
            .request(method, self.url(path))
            .bearer_auth(token)
            .header("yapp-features", "doing.v1, friends.v1, account.v1")
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    /// `token`'s device says it plays `name`, or nothing.
    async fn try_playing(&self, token: &str, name: Option<&str>) -> reqwest::Response {
        let doing = name.map(|name| json!({ "kind": "playing", "name": name }));
        let body = json!({ "doing": doing });
        self.ask(Method::PUT, token, "/v1/account/doing", body)
            .await
    }

    async fn playing(&self, token: &str, name: Option<&str>) {
        let r = self.try_playing(token, name).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT, "{name:?}");
    }

    async fn show_as(&self, token: &str, presence: &str) {
        let body = json!({ "presence": presence });
        let r = (self.ask(Method::PUT, token, "/v1/account/presence", body)).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    /// `a` and `b` are friends, as stored: for setting up.
    async fn friends_already(&self, a: UserId, b: UserId) {
        sqlx::query(
            "INSERT INTO friendships (user_lo, user_hi) VALUES (least($1, $2), greatest($1, $2))",
        )
        .bind(a.as_uuid())
        .bind(b.as_uuid())
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// A device of `token`'s person that hears what friends do.
    async fn device(&self, token: &str) -> Ws {
        self.gateway_with(token, &["resume.v1", "presence.v1", "friends.v1", DOING])
            .await
    }
}

/// Every text that comes until nothing has for a while, as sent.
async fn texts(ws: &mut Ws) -> Vec<String> {
    let mut texts = Vec::new();
    loop {
        match tokio::time::timeout(QUIET, ws.next()).await {
            Ok(Some(Ok(Message::Text(t)))) => texts.push(t.to_string()),
            Ok(Some(Ok(_))) => {}
            _ => return texts,
        }
    }
}

/// What it hears of what people do until it goes quiet.
async fn heard(ws: &mut Ws) -> Heard {
    let frames = texts(ws).await;
    let frames = frames
        .iter()
        .filter_map(|t| ServerFrame::decode(t).unwrap());
    frames
        .filter_map(|f| match f {
            ServerFrame::FriendDoing(now) => Some((now.user_id, now.doing.map(|d| d.name))),
            _ => None,
        })
        .collect()
}

/// Alice and carol are friends and share nothing else; bob is in alice's workspace. Alice
/// has a device connected.
struct Three {
    c: Ctx,
    alice: String,
    bob: String,
    carol: String,
    device: Ws,
}

impl Three {
    async fn new(pool: PgPool) -> Three {
        Three::with(pool, Config::default()).await
    }

    async fn with(pool: PgPool, config: Config) -> Three {
        let c = Ctx::with_config(pool, config).await;
        c.friends_already(c.s.alice, c.s.carol).await;
        let alice = c.login("alice").await;
        let (bob, carol) = (c.login("bob").await, c.login("carol").await);
        let device = c.device(&alice).await;
        Three {
            c,
            alice,
            bob,
            carol,
            device,
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_friend_is_told_and_nobody_who_only_shares_a_workspace(pool: PgPool) {
    let mut t = Three::new(pool).await;
    let alice = t.c.s.alice;
    let mut friend = t.c.device(&t.carol).await;
    let mut colleague = t.c.device(&t.bob).await;
    assert_eq!(heard(&mut friend).await, [], "nobody does anything yet");
    texts(&mut colleague).await;

    t.c.playing(&t.alice, Some(GAME)).await;
    assert_eq!(heard(&mut friend).await, [plays(alice, GAME)]);
    t.c.playing(&t.alice, Some(GAME)).await;
    assert_eq!(heard(&mut friend).await, [], "the same again isn't news");
    let mut later = t.c.device(&t.carol).await;
    assert_eq!(heard(&mut later).await, [plays(alice, GAME)], "on arriving");

    t.c.playing(&t.alice, None).await;
    assert_eq!(heard(&mut friend).await, [(alice, None)]);

    // Not a word of it to bob: neither as it happened, nor on arriving, nor when he asks.
    t.c.playing(&t.alice, Some(OTHER)).await;
    let mut told = texts(&mut colleague).await;
    told.extend(texts(&mut t.c.device(&t.bob).await).await);
    for path in [
        format!("/v1/users/{alice}/profile"),
        format!("/v1/workspaces/{}/members", t.c.s.ws_a),
        "/v1/people".to_owned(),
        "/v1/friends".to_owned(),
        "/v1/workspaces".to_owned(),
    ] {
        let r = t.c.ask(Method::GET, &t.bob, &path, Value::Null).await;
        assert_eq!(r.status(), StatusCode::OK, "{path}");
        told.push(r.text().await.unwrap());
    }
    for text in told {
        assert!(!text.contains(GAME) && !text.contains(OTHER), "{text}");
        assert!(!text.contains("friend.doing"), "{text}");
    }
    assert_eq!(heard(&mut t.device).await, [], "nor to alice's own devices");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_block_either_way_ends_it_at_once(pool: PgPool) {
    let t = Three::new(pool).await;
    let (alice, carol) = (t.c.s.alice, t.c.s.carol);
    // Each is blocked once: who blocks whom makes no difference.
    for (blocker, blocked) in [(&t.alice, carol), (&t.carol, alice)] {
        let mut friend = t.c.device(&t.carol).await;
        t.c.playing(&t.alice, Some(GAME)).await;
        assert_eq!(heard(&mut friend).await, [plays(alice, GAME)]);

        let path = format!("/v1/account/blocks/{blocked}");
        let r = t.c.ask(Method::PUT, blocker, &path, Value::Null).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
        assert_eq!(heard(&mut friend).await, [(alice, None)], "at once");
        t.c.playing(&t.alice, Some(OTHER)).await;
        assert_eq!(heard(&mut friend).await, [], "nor anything new");
        assert_eq!(heard(&mut t.c.device(&t.carol).await).await, []);

        // Even where a friendship is left under the block.
        t.c.friends_already(alice, carol).await;
        t.c.playing(&t.alice, Some(GAME)).await;
        assert_eq!(heard(&mut friend).await, []);
        assert_eq!(heard(&mut t.c.device(&t.carol).await).await, []);

        // Lifted, they aren't friends, so there's still nothing to see.
        let r = t.c.ask(Method::DELETE, blocker, &path, Value::Null).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
        assert_eq!(heard(&mut friend).await, []);
        assert_eq!(heard(&mut t.c.device(&t.carol).await).await, []);
        t.c.friends_already(alice, carol).await;
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_former_friend_hears_no_more_though_they_share_a_workspace(pool: PgPool) {
    let t = Three::new(pool).await;
    let (alice, bob) = (t.c.s.alice, t.c.s.bob);
    let mut colleague = t.c.device(&t.bob).await;
    t.c.playing(&t.alice, Some(GAME)).await;
    assert_eq!(heard(&mut colleague).await, []);

    let ask = json!({ "username": "alice" });
    let r = (t.c.ask(Method::POST, &t.bob, "/v1/friends/requests", ask)).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(
        heard(&mut colleague).await,
        [],
        "asking isn't being friends"
    );
    let path = format!("/v1/friends/requests/{bob}/accept");
    let r = t.c.ask(Method::POST, &t.alice, &path, Value::Null).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(heard(&mut colleague).await, [plays(alice, GAME)], "friends");

    let path = format!("/v1/friends/{bob}");
    let r = t.c.ask(Method::DELETE, &t.alice, &path, Value::Null).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(heard(&mut colleague).await, [(alice, None)], "at once");
    t.c.playing(&t.alice, Some(OTHER)).await;
    assert_eq!(heard(&mut colleague).await, []);
    assert_eq!(heard(&mut t.c.device(&t.bob).await).await, []);
}

#[sqlx::test(migrations = "./migrations")]
async fn do_not_disturb_and_invisible_end_it_and_keep_nothing(pool: PgPool) {
    let t = Three::new(pool).await;
    let alice = t.c.s.alice;
    let mut friend = t.c.device(&t.carol).await;
    for hidden in ["do_not_disturb", "invisible"] {
        t.c.playing(&t.alice, Some(GAME)).await;
        assert_eq!(heard(&mut friend).await, [plays(alice, GAME)]);
        t.c.show_as(&t.alice, "idle").await;
        assert_eq!(heard(&mut friend).await, [], "idle still shows it");

        t.c.show_as(&t.alice, hidden).await;
        assert_eq!(heard(&mut friend).await, [(alice, None)], "{hidden}");
        assert_eq!(t.c.srv.hub().doing_count(), 0, "{hidden}: not even held");
        // An app that says it all the same is answered as ever, and nobody hears.
        t.c.playing(&t.alice, Some(OTHER)).await;
        assert_eq!(heard(&mut friend).await, [], "{hidden}");
        assert_eq!(heard(&mut t.c.device(&t.carol).await).await, []);

        t.c.show_as(&t.alice, "online").await;
        assert_eq!(heard(&mut friend).await, [], "nothing comes back by itself");
    }
}

/// The choice is stored, and then the request is cut: friends hear of it all the same.
#[sqlx::test(migrations = "./migrations")]
async fn hiding_it_is_told_though_the_request_was_given_up_on(pool: PgPool) {
    let t = Three::new(pool.clone()).await;
    let alice = t.c.s.alice;
    let mut friend = t.c.device(&t.carol).await;
    for hidden in ["do_not_disturb", "invisible"] {
        t.c.playing(&t.alice, Some(GAME)).await;
        assert_eq!(heard(&mut friend).await, [plays(alice, GAME)]);

        // Who sees her can't be read for now.
        let mut held = pool.begin().await.unwrap();
        sqlx::query("LOCK TABLE friendships IN ACCESS EXCLUSIVE MODE")
            .execute(&mut *held)
            .await
            .unwrap();
        let asks = t.c.show_as(&t.alice, hidden);
        assert!(tokio::time::timeout(QUIET, asks).await.is_err(), "it waits");
        assert_eq!(t.c.srv.hub().doing_count(), 0, "{hidden}: dropped first");
        held.rollback().await.unwrap();

        assert_eq!(heard(&mut friend).await, [(alice, None)], "{hidden}");
        t.c.show_as(&t.alice, "online").await;
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn it_ends_with_the_connection_and_with_signing_out(pool: PgPool) {
    let mut t = Three::new(pool).await;
    let alice = t.c.s.alice;
    let mut friend = t.c.device(&t.carol).await;
    t.c.playing(&t.alice, Some(GAME)).await;
    assert_eq!(heard(&mut friend).await, [plays(alice, GAME)]);

    drop(t.device);
    assert_eq!(heard(&mut friend).await, [(alice, None)], "disconnected");
    t.c.playing(&t.alice, Some(GAME)).await;
    assert_eq!(
        heard(&mut friend).await,
        [],
        "a device that isn't connected"
    );
    t.device = t.c.device(&t.alice).await;
    assert_eq!(heard(&mut friend).await, [], "it says it again itself");

    t.c.playing(&t.alice, Some(OTHER)).await;
    assert_eq!(heard(&mut friend).await, [plays(alice, OTHER)]);
    let path = "/v1/sessions/current";
    let r = t.c.ask(Method::DELETE, &t.alice, path, Value::Null).await;
    assert!(r.status().is_success());
    assert_eq!(heard(&mut friend).await, [(alice, None)], "signed out");
    let r = t.c.try_playing(&t.alice, Some(GAME)).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(t.c.srv.hub().doing_count(), 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn of_two_devices_the_one_that_began_last_shows(pool: PgPool) {
    let t = Three::new(pool).await;
    let alice = t.c.s.alice;
    let mut friend = t.c.device(&t.carol).await;
    let second = t.c.login("alice").await;
    let second_device = t.c.device(&second).await;
    t.c.playing(&t.alice, Some(GAME)).await;
    t.c.playing(&second, Some(OTHER)).await;
    let both = [plays(alice, GAME), plays(alice, OTHER)];
    assert_eq!(heard(&mut friend).await, both);

    // The first says the same again, as it may: that isn't beginning anew.
    t.c.playing(&t.alice, Some(GAME)).await;
    assert_eq!(heard(&mut friend).await, []);
    drop(second_device);
    assert_eq!(
        heard(&mut friend).await,
        [plays(alice, GAME)],
        "what's left"
    );
    t.c.playing(&second, None).await;
    assert_eq!(heard(&mut friend).await, [], "one device ends only its own");
    t.c.playing(&t.alice, None).await;
    assert_eq!(heard(&mut friend).await, [(alice, None)]);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_name_is_held_to_the_rules_and_a_refused_one_ends_the_last(pool: PgPool) {
    let t = Three::new(pool).await;
    let alice = t.c.s.alice;
    let mut friend = t.c.device(&t.carol).await;
    let long = "x".repeat(65);
    for bad in [
        "",
        "  ",
        "Hades\nII",
        "Ha\u{200B}des",
        "\u{202E}sedaH",
        &long,
    ] {
        t.c.playing(&t.alice, Some(GAME)).await;
        let r = t.c.try_playing(&t.alice, Some(bad)).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{bad:?}");
        assert_eq!(error_code(r).await, "invalid_request");
        let told = heard(&mut friend).await;
        assert_eq!(told, [plays(alice, GAME), (alice, None)], "{bad:?}");
    }
    for doing in [
        json!({ "doing": { "kind": "listening", "name": "A song" } }),
        json!({}),
    ] {
        let r = (t.c.ask(Method::PUT, &t.alice, "/v1/account/doing", doing)).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    }
    t.c.playing(&t.alice, Some(&format!("  {GAME} "))).await;
    assert_eq!(heard(&mut friend).await, [plays(alice, GAME)], "trimmed");
    let longest = "\u{1F3AE}".repeat(64);
    t.c.playing(&t.alice, Some(&longest)).await;
    assert_eq!(heard(&mut friend).await, [plays(alice, &longest)]);
}

#[sqlx::test(migrations = "./migrations")]
async fn saying_it_is_limited_and_ending_it_never_is(pool: PgPool) {
    let config = Config {
        sends_per_user: (3, Duration::from_secs(60)),
        ..Config::default()
    };
    let t = Three::with(pool, config).await;
    let alice = t.c.s.alice;
    let mut friend = t.c.device(&t.carol).await;
    // Statuses count in the same limit.
    t.c.show_as(&t.alice, "idle").await;
    t.c.playing(&t.alice, Some(GAME)).await;
    t.c.playing(&t.alice, None).await;
    t.c.playing(&t.alice, Some(OTHER)).await;
    heard(&mut friend).await;
    let r = t.c.try_playing(&t.alice, Some(GAME)).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    // What it said before is over, so that doesn't stay up.
    assert_eq!(heard(&mut friend).await, [(alice, None)]);
    for _ in 0..5 {
        t.c.playing(&t.alice, None).await;
    }
    assert_eq!(heard(&mut friend).await, []);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_from_before_neither_says_nor_hears_it(pool: PgPool) {
    let t = Three::new(pool).await;
    let older = ["resume.v1", "presence.v1", "friends.v1"];
    let mut friend = t.c.gateway_with(&t.carol, &older).await;
    t.c.playing(&t.alice, Some(GAME)).await;
    t.c.playing(&t.alice, None).await;
    for text in texts(&mut friend).await {
        assert!(!text.contains("friend.doing"), "{text}");
    }
    let body = json!({ "doing": { "kind": "playing", "name": GAME } });
    let r = (t.c.http.put(t.c.url("/v1/account/doing")).json(&body))
        .bearer_auth(&t.alice)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "as an unknown route");
    assert_eq!(t.c.srv.hub().doing_count(), 0);
}

/// A bot is nobody's friend, and its connection is another one. Even with a friendship made
/// by hand it hears nothing, and it can say nothing.
#[sqlx::test(migrations = "./migrations")]
async fn bots_are_never_told(pool: PgPool) {
    let t = Three::new(pool).await;
    let id = "com.yapptest.listener";
    let bot = t.c.bot_app(&t.alice, id, &apps::SCOPES, "").await;
    let bot_user: uuid::Uuid = sqlx::query_scalar("SELECT id FROM users WHERE kind = 'bot'")
        .fetch_one(&t.c.pool)
        .await
        .unwrap();
    (t.c.friends_already(t.c.s.alice, UserId::from_uuid(bot_user))).await;
    let mut ws = bot_gateway::gateway(&t.c, &bot.token).await;
    t.c.playing(&t.alice, Some(GAME)).await;
    for text in texts(&mut ws).await {
        assert!(!text.contains(GAME), "{text}");
    }
    let r = t.c.try_playing(&bot.token, Some(GAME)).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
}

/// Every row of every table, and an export with all in it, while somebody plays.
#[sqlx::test(migrations = "./migrations")]
async fn its_in_no_table_and_no_export(pool: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        exports: yapp_server::account::export::ExportConfig {
            dir: dir.path().to_owned(),
            every: Duration::from_millis(50),
            ..Default::default()
        },
        ..Config::default()
    };
    let t = Three::with(pool, config).await;
    let mut friend = t.c.device(&t.carol).await;
    t.c.playing(&t.alice, Some(GAME)).await;
    assert_eq!(heard(&mut friend).await, [plays(t.c.s.alice, GAME)]);

    // Of the one who plays, and of the friend who's told.
    for token in [&t.alice, &t.carol] {
        let path = "/v1/account/export";
        let body = json!({ "password": PW });
        let r = t.c.ask(Method::POST, token, path, body).await;
        assert_eq!(r.status(), StatusCode::ACCEPTED);
        let zip = async || {
            let path = "/v1/account/export/download";
            t.c.ask(Method::GET, token, path, Value::Null).await
        };
        assert!(comes_true(async || zip().await.status() == StatusCode::OK).await);
        let bytes = zip().await.bytes().await.unwrap();
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        for i in 0..archive.len() {
            let mut data = Vec::new();
            archive.by_index(i).unwrap().read_to_end(&mut data).unwrap();
            let text = String::from_utf8_lossy(&data);
            assert!(!text.contains(GAME), "in the export: {text}");
        }
    }

    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables \
         WHERE table_schema = 'public' AND table_type = 'BASE TABLE'",
    )
    .fetch_all(&t.c.pool)
    .await
    .unwrap();
    let holding = async |what: &str| {
        let mut holding = Vec::new();
        for table in &tables {
            let sql = format!("SELECT count(*) FROM \"{table}\" x WHERE strpos(x::text, $1) > 0");
            let rows: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
                .bind(what)
                .fetch_one(&t.c.pool)
                .await
                .unwrap();
            if rows > 0 {
                holding.push(table.clone());
            }
        }
        holding
    };
    assert!(holding("alice").await.contains(&"users".to_owned()));
    assert_eq!(holding(GAME).await, [""; 0]);
}

// ---- the hub alone: what comes in between ---------------------------------------------

/// A connection of `user`'s that's told what friends do, once [`Hub::doings_for`] was asked.
fn joins(
    hub: &Hub,
    user: UserId,
    session: SessionId,
) -> (
    ConnId,
    tokio::sync::mpsc::Receiver<yapp_server::hub::EncodedFrame>,
    KillSwitch,
) {
    let (tx, rx) = tokio::sync::mpsc::channel(4);
    let (conn, kill) = (hub.next_conn_id(), KillSwitch::new());
    hub.register(Registration {
        session,
        ..hub::registration(conn, user, tx, kill.clone())
    });
    (conn, rx, kill)
}

fn game(name: &str) -> DoingDto {
    DoingDto {
        kind: DoingKind::Playing,
        name: name.into(),
    }
}

/// The list of friends was read just before a friendship ended or began, or a block landed.
#[test]
fn a_list_of_friends_that_was_read_too_early_is_corrected() {
    let hub = Hub::new(8);
    let [alice, ex, new, blocked, friend] = std::array::from_fn(|_| UserId::new());
    let device = SessionId::new();
    let _alice = joins(&hub, alice, device);
    let mut others = [ex, new, blocked, friend].map(|user| {
        let (conn, rx, _kill) = joins(&hub, user, SessionId::new());
        assert_eq!(hub.doings_for(conn, user), []);
        rx
    });
    let read = Watchers::now(vec![ex, blocked, friend]);
    // They still share a workspace, so they see each other's status.
    hub.friendship_changed(alice, ex, false, true);
    hub.friendship_changed(new, alice, true, false);
    hub.block_changed(blocked, alice, true, false);
    for rx in &mut others {
        while rx.try_recv().is_ok() {}
    }
    hub.set_doing(alice, device, game(GAME), &read);
    let told = others.map(|mut rx| rx.try_recv().is_ok());
    assert_eq!(told, [false, true, false, true], "ex, new, blocked, friend");
}

/// A device that connects is told once, by the list it asks for. Before that nothing waits in
/// its queue, however many friends begin to play.
#[test]
fn a_device_is_told_of_changes_only_once_it_has_what_is() {
    let hub = Hub::new(4);
    let alice = UserId::new();
    let (conn, mut rx, kill) = joins(&hub, alice, SessionId::new());
    let friends: Vec<(UserId, SessionId)> =
        (0..20).map(|_| (UserId::new(), SessionId::new())).collect();
    let _held: Vec<_> = (friends.iter())
        .map(|(user, device)| {
            let held = joins(&hub, *user, *device);
            hub.set_doing(*user, *device, game(GAME), &Watchers::now(vec![alice]));
            held
        })
        .collect();
    assert!(!kill.is_killed() && rx.try_recv().is_err());
    assert_eq!(hub.doings_for(conn, alice).len(), 20);
    hub.clear_doing(friends[0].0, friends[0].1);
    assert!(rx.try_recv().is_ok(), "from then on as it happens");
    hub.unregister(conn);
    assert_eq!(hub.doings_for(conn, alice), [], "and never once it's gone");
}

/// The connection before it may not be seen to be dead yet, and the person may have turned it
/// off meanwhile.
#[test]
fn a_device_that_connects_again_starts_with_nothing() {
    let hub = Hub::new(8);
    let (alice, friend, device) = (UserId::new(), UserId::new(), SessionId::new());
    let friends = Watchers::now(vec![friend]);
    let _before = joins(&hub, alice, device);
    hub.set_doing(alice, device, game(GAME), &friends);
    assert_eq!(hub.doing_count(), 1);
    let _again = joins(&hub, alice, device);
    assert_eq!(hub.doing_count(), 0);
    let (conn, _rx, _kill) = joins(&hub, friend, SessionId::new());
    assert_eq!(hub.doings_for(conn, friend), []);

    // Signed out, it ends before the connection does, and what it was just saying is too late.
    hub.set_doing(alice, device, game(GAME), &friends);
    assert_eq!(hub.doing_count(), 1);
    hub.revoke_session(device);
    assert_eq!(hub.doing_count(), 0);
    hub.set_doing(alice, device, game(GAME), &friends);
    assert_eq!(hub.doing_count(), 0);
}

/// Another device connects with a choice that this one hasn't heard of yet.
#[test]
fn a_newer_choice_that_a_device_brings_ends_it_too() {
    let hub = Hub::new(8);
    let (alice, device) = (UserId::new(), SessionId::new());
    let _device = joins(&hub, alice, device);
    let friends = Watchers::now(vec![UserId::new()]);
    hub.set_doing(alice, device, game(GAME), &friends);
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    hub.register(Registration {
        chosen: Presence::Invisible.into(),
        presence_rev: 1,
        ..hub::registration(hub.next_conn_id(), alice, tx, KillSwitch::new())
    });
    assert_eq!(hub.doing_count(), 0);
}
