//! Reactions thrown at a spot in a call (`voice.react.v1`): who may throw one, at what, how
//! often, and whose device is told.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;
#[path = "support/voice.rs"]
mod voice;

use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, error_code, next_matching};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, Presence, ReactionEmoji, SessionId, UserId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::thrown::{MOST, ReactionThrownDto, Spot, ThrownAt};
use yapp_server::app::Config;
use yapp_server::hub::{Arrival, Blocks, EncodedFrame, Hub, KillSwitch, Registration};

/// An app that throws reactions, and shows others'.
const APP: &[&str] = &[
    "resume.v1",
    "directory.v1",
    "voice.v1",
    "share.v1",
    "voice.react.v1",
];
/// Long enough for a frame that was sent to have come.
const QUIET: Duration = Duration::from_millis(400);

/// As many as a test likes.
fn often() -> Config {
    Config {
        call_reactions_per_user: (1000, Duration::from_secs(1)),
        ..Config::default()
    }
}

fn at(user: UserId) -> Value {
    json!({
        "user_id": user,
        "at": "person",
        "spot": { "x": 2_500, "y": 7_500 },
        "emoji": "🎉",
    })
}

impl Ctx {
    async fn throw(&self, token: &str, body: &Value) -> Response {
        self.ask(token, Method::POST, "/v1/voice/reaction", body)
            .await
    }

    async fn throws(&self, token: &str, body: &Value) {
        let r = self.throw(token, body).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }
}

/// The next reaction `ws` is told of.
async fn told(ws: &mut Ws) -> ReactionThrownDto {
    next_matching(ws, "voice.reaction", |f| match f {
        ServerFrame::VoiceReaction(thrown) => Some(thrown),
        _ => None,
    })
    .await
}

/// `ws` isn't told of any.
async fn not_told(ws: &mut Ws, why: &str) {
    let deadline = tokio::time::Instant::now() + QUIET;
    while let Ok(Some(Ok(frame))) = tokio::time::timeout_at(deadline, ws.next()).await {
        if let Message::Text(t) = frame
            && let Ok(Some(frame)) = ServerFrame::decode(&t)
        {
            assert!(!matches!(frame, ServerFrame::VoiceReaction(_)), "{why}");
        }
    }
}

/// Alice and bob in the lounge, each with an app that throws.
struct Party {
    c: Ctx,
    lounge: ChannelId,
    alice: String,
    bob: String,
    alices: Ws,
    bobs: Ws,
}

impl Party {
    async fn with(pool: PgPool, config: Config) -> Party {
        let c = Ctx::with_config(pool, config).await;
        let (alice, bob) = (c.login("alice").await, c.login("bob").await);
        let lounge = c.room(&alice, c.s.ws_a, "lounge", "public").await;
        let alices = c.gateway_with(&alice, APP).await;
        let bobs = c.gateway_with(&bob, APP).await;
        c.sit(&alice, lounge).await;
        c.sit(&bob, lounge).await;
        Party {
            c,
            lounge,
            alice,
            bob,
            alices,
            bobs,
        }
    }

    /// Someone more in the lounge.
    async fn joined(&self, name: &str) -> (UserId, String, Ws) {
        let (id, token) = self.c.joined(name, self.c.s.ws_a, "member").await;
        let ws = self.c.gateway_with(&token, APP).await;
        self.c.sit(&token, self.lounge).await;
        (id, token, ws)
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_reaction_reaches_the_devices_in_that_call_only(pool: PgPool) {
    let mut p = Party::with(pool, often()).await;
    let c = &p.c;
    // Bob's laptop, dan in another room, and eve's older app.
    let laptop = c.login("bob").await;
    let mut laptops = c.gateway_with(&laptop, APP).await;
    let (_, dan) = c.joined("dan", c.s.ws_a, "member").await;
    let (_, eve) = c.joined("eve", c.s.ws_a, "member").await;
    let den = c.room(&p.alice, c.s.ws_a, "den", "public").await;
    let mut dans = c.gateway_with(&dan, APP).await;
    let mut eves = c.gateway_with(&eve, &["resume.v1", "voice.v1"]).await;
    c.sit(&dan, den).await;
    c.sit(&eve, p.lounge).await;

    c.throws(&p.alice, &at(c.s.bob)).await;
    let thrown = told(&mut p.bobs).await;
    assert_eq!((thrown.channel_id, thrown.by), (p.lounge, c.s.alice));
    assert_eq!((thrown.user_id, thrown.at), (c.s.bob, ThrownAt::Person));
    assert_eq!(thrown.spot, Spot { x: 2_500, y: 7_500 });
    assert_eq!(thrown.emoji.as_str(), "🎉");
    assert_eq!(told(&mut p.alices).await, thrown, "she sees her own");
    not_told(&mut laptops, "bob's call is on his other device").await;
    not_told(&mut dans, "dan is in another room").await;
    not_told(&mut eves, "eve's app doesn't know them").await;
    not_told(&mut p.bobs, "once is all").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn only_at_someone_in_your_call_from_the_device_in_it(pool: PgPool) {
    let mut p = Party::with(pool, often()).await;
    let c = &p.c;
    let not_found = StatusCode::NOT_FOUND;
    let laptop = c.login("alice").await;
    let r = c.throw(&laptop, &at(c.s.bob)).await;
    assert_eq!(r.status(), not_found, "the call is on her other device");
    let (dan_id, dan) = c.joined("dan", c.s.ws_a, "member").await;
    let r = c.throw(&dan, &at(c.s.bob)).await;
    assert_eq!(r.status(), not_found, "dan is in no call");
    let r = c.throw(&p.alice, &at(dan_id)).await;
    assert_eq!(r.status(), not_found, "nor is he there to throw at");

    let mut screen = at(c.s.bob);
    screen["at"] = json!("screen");
    let r = c.throw(&p.alice, &screen).await;
    assert_eq!(r.status(), not_found, "bob shares none");
    assert!(c.share(&p.bob).await.status().is_success());
    c.throws(&p.alice, &screen).await;
    assert_eq!(told(&mut p.bobs).await.at, ThrownAt::Screen);
    assert_eq!(told(&mut p.alices).await.at, ThrownAt::Screen);

    screen["at"] = json!("second_screen");
    let r = c.throw(&p.alice, &screen).await;
    assert_eq!(r.status(), not_found, "bob shares one alone");
    let window = json!({ "kind": "window" });
    let second = "/v1/voice/second-share";
    let r = c.ask(&p.bob, Method::PUT, second, &window).await;
    assert!(r.status().is_success());
    c.throws(&p.alice, &screen).await;
    assert_eq!(told(&mut p.bobs).await.at, ThrownAt::SecondScreen);

    for (field, bad) in [
        ("spot", json!({ "x": 10_001, "y": 0 })),
        ("spot", json!({ "x": 0.5, "y": 0 })),
        ("emoji", json!("hello")),
        ("emoji", json!(":party:")),
    ] {
        let mut body = at(c.s.bob);
        body[field] = bad.clone();
        let r = c.throw(&p.alice, &body).await;
        assert!(r.status().is_client_error(), "{field}: {bad}");
    }
    let mut newer = at(c.s.bob);
    newer["at"] = json!("table");
    assert_eq!(c.throw(&p.alice, &newer).await.status(), not_found);
    let body = at(c.s.bob);
    let old_app = c.post_json(&p.alice, "/v1/voice/reaction", &body).await;
    assert_eq!(error_code(old_app).await, "unknown_endpoint");
    not_told(&mut p.bobs, "nothing refused was thrown").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_may_not_speak_there_now_throws_nothing(pool: PgPool) {
    let mut p = Party::with(pool, often()).await;
    let (c, bob) = (&p.c, p.c.s.bob);
    let quiet = json!({ "self_mute": true });
    assert!(c.sound(&p.bob, quiet).await.status().is_success());
    c.throws(&p.bob, &at(c.s.alice)).await;
    assert_eq!(told(&mut p.alices).await.by, bob, "muted by himself");

    let refused = async |code: &str| {
        let r = c.throw(&p.bob, &at(c.s.alice)).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{code}");
        assert_eq!(error_code(r).await, code);
    };
    let mute = format!("/v1/workspaces/{}/voice-mutes/{bob}", c.s.ws_a);
    let for_an_hour = json!({ "minutes": 60 });
    let r = c.ask(&p.alice, Method::PUT, &mute, &for_an_hour).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    refused("voice_muted").await;
    c.ask(&p.alice, Method::DELETE, &mute, &Value::Null).await;
    let done = c.time_out(&p.alice, c.s.ws_a, bob, 60).await;
    assert_eq!(done, StatusCode::NO_CONTENT);
    refused("timed_out").await;
    not_told(&mut p.alices, "nothing refused was thrown").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_block_keeps_reactions_apart_and_isnt_given_away(pool: PgPool) {
    let mut p = Party::with(pool, often()).await;
    let (kim_id, kim, mut kims) = p.joined("kim").await;
    let c = &p.c;
    let (alice, bob) = (c.s.alice, c.s.bob);
    let block = format!("/v1/account/blocks/{bob}");
    let r = c.ask(&p.alice, Method::PUT, &block, &Value::Null).await;
    assert!(r.status().is_success());

    c.throws(&p.bob, &at(kim_id)).await;
    assert_eq!(told(&mut kims).await.by, bob);
    assert_eq!(told(&mut p.bobs).await.by, bob);
    not_told(&mut p.alices, "she blocked him").await;

    // At each other: kim would see it land on someone who doesn't.
    for (token, by, on) in [(&p.bob, bob, alice), (&p.alice, alice, bob)] {
        c.throws(token, &at(on)).await;
        let own = if by == bob {
            &mut p.bobs
        } else {
            &mut p.alices
        };
        assert_eq!(told(own).await.by, by, "they aren't told why not");
    }
    not_told(&mut kims, "neither is shown").await;
    not_told(&mut p.bobs, "nor to him").await;
    not_told(&mut p.alices, "nor to her").await;

    c.throws(&kim, &at(alice)).await;
    assert_eq!(told(&mut p.alices).await.by, kim_id);
    assert_eq!(told(&mut p.bobs).await.by, kim_id);
}

#[sqlx::test(migrations = "./migrations")]
async fn five_a_second_and_no_more(pool: PgPool) {
    let mut p = Party::with(pool, Config::default()).await;
    let c = &p.c;
    let body = at(c.s.bob);
    let throws = (0..MOST + 3).map(|_| c.throw(&p.alice, &body));
    let answers = futures_util::future::join_all(throws).await;
    let (thrown, refused): (Vec<_>, Vec<_>) =
        (answers.into_iter()).partition(|r| r.status() == StatusCode::NO_CONTENT);
    assert_eq!((thrown.len(), refused.len()), (MOST, 3));
    for r in refused {
        assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
        let body: Value = r.json().await.unwrap();
        assert_eq!(body["error"]["limit"], "call_reactions");
    }
    c.throws(&p.bob, &body).await;
    for _ in 0..MOST + 1 {
        told(&mut p.bobs).await;
    }
    not_told(&mut p.bobs, "what was refused").await;
}

/// A reaction is small and soon over: missing one is better than losing the connection.
#[tokio::test]
async fn whoever_is_behind_misses_one_and_stays_connected() {
    let hub = Hub::new(1);
    let room = ChannelId::new();
    let comes = || {
        let (user, session) = (UserId::new(), SessionId::new());
        let (tx, rx) = mpsc::channel(1);
        let kill = KillSwitch::new();
        hub.register(Registration {
            conn: hub.next_conn_id(),
            user,
            session,
            channels: vec![],
            channels_as_of: Instant::now(),
            tx,
            kill,
            chosen: Presence::Online.into(),
            presence_rev: 0,
            blocks: Blocks::default(),
            wants_presence: false,
            wants_voice: false,
            wants_typing: false,
            wants_directory: false,
            wants_calls: false,
            wants_threads: false,
            wants_thread_follows: false,
            wants_forums: false,
            wants_moderation: false,
            wants_reminders: false,
            wants_account: false,
            wants_profile_extras: false,
            wants_dm_requests: false,
            wants_voice_pings: false,
            wants_friends: false,
            wants_direct_calls: false,
            wants_inbox: false,
            wants_voice_host: false,
            wants_soundboard: false,
            wants_thrown: true,
            wants_terminals: false,
            wants_company: false,
            wants_asides: false,
            wants_passkeys: false,
            wants_events: false,
            wants_panels: false,
            wants_later: false,
            wants_games_together: false,
            wants_live_lines: false,
            wants_youtube_cards: false,
        });
        let arrival = Arrival::new(hub.seat_turn(), false, false);
        hub.join_voice(user, session, room, arrival).unwrap();
        (user, session, rx)
    };
    let (alice, device, mut alices) = comes();
    let (bob, _, mut bobs) = comes();
    let throw = |emoji: &str| {
        let thrown = ReactionThrownDto {
            channel_id: room,
            by: alice,
            user_id: bob,
            at: ThrownAt::Person,
            spot: Spot::MIDDLE,
            emoji: ReactionEmoji::parse(emoji).unwrap(),
        };
        hub.throw_reaction(device, thrown).unwrap();
    };
    let got = |queue: &mut mpsc::Receiver<EncodedFrame>| {
        std::iter::from_fn(|| queue.try_recv().ok()).count()
    };
    // Room for one each: she reads hers, and he doesn't.
    throw("🎉");
    assert_eq!(got(&mut alices), 1);
    throw("👍");
    assert_eq!(got(&mut alices), 1, "whoever keeps up has both");
    assert_eq!(hub.connection_count(), 2, "he's still connected");
    assert_eq!(got(&mut bobs), 1, "the second passed him by");
    throw("👀");
    assert_eq!(got(&mut bobs), 1, "and he has the next");
}
