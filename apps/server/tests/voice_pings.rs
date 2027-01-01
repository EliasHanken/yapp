//! Voice pings (fast voice slice 2a, `voice.ping.v1`, docs/plans/2026-12-20-fast-voice.md
//! "Ping on tiles"): the device holding a seat reports its round trip, and the room's
//! figures go out together a moment later to the devices holding that room's seats and
//! to no one else: not other readers of the channel, not other rooms, not your other
//! devices, not apps that don't speak the feature. Reports are clamped, limited, and
//! stop going out once their reporter goes quiet.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use futures_util::StreamExt;
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, PW, Ws, error_code};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, UserId, WorkspaceId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::CreateChannelResponse;
use yapp_protocol::ping::VoicePingDto;
use yapp_server::app::Config;

/// What an app that speaks voice pings asks for.
const FEATURES: &[&str] = &["resume.v1", "voice.v1", "voice.ping.v1"];
/// The server gathers reports this long in these tests.
const BATCH: Duration = Duration::from_millis(50);
/// Long enough for a batch to have gone out.
const QUIET: Duration = Duration::from_millis(400);

fn config() -> Config {
    Config {
        voice_ping_batch: BATCH,
        ..Config::default()
    }
}

/// `alice` and `bob` (signed in, connected with the feature), both seated in a new
/// voice channel of `ws_a`: (alice, bob, alice's socket, bob's socket, the room).
async fn two_in_a_call(c: &Ctx) -> (String, String, Ws, Ws, ChannelId) {
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let lounge = c.voice_channel(&alice, c.s.ws_a, "lounge").await;
    let alice_ws = c.gateway_with(&alice, FEATURES).await;
    let bob_ws = c.gateway_with(&bob, FEATURES).await;
    c.join(&alice, lounge).await;
    c.join(&bob, lounge).await;
    (alice, bob, alice_ws, bob_ws, lounge)
}

impl Ctx {
    async fn voice_channel(&self, token: &str, ws: WorkspaceId, name: &str) -> ChannelId {
        let body = json!({"name": name, "kind": "public", "medium": "voice"});
        let r = self
            .post_json(token, &format!("/v1/workspaces/{ws}/channels"), &body)
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<CreateChannelResponse>().await.unwrap().channel.id
    }

    async fn join(&self, token: &str, ch: ChannelId) {
        let r = self
            .http
            .put(self.url(&format!("/v1/channels/{ch}/voice")))
            .bearer_auth(token)
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
    }

    async fn leave(&self, token: &str) {
        let r = self
            .http
            .delete(self.url("/v1/voice"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    async fn ping_with(&self, token: Option<&str>, body: Value) -> reqwest::Response {
        let r = self
            .http
            .put(self.url("/v1/voice/ping"))
            .header("yapp-features", "voice.ping.v1")
            .json(&body);
        let r = match token {
            Some(token) => r.bearer_auth(token),
            None => r,
        };
        r.send().await.unwrap()
    }

    async fn ping(&self, token: &str, rtt_ms: u64) -> StatusCode {
        self.ping_with(Some(token), json!({ "rtt_ms": rtt_ms }))
            .await
            .status()
    }

    /// Another member of `ws_a`, who can read its public channels: signed in, and who.
    async fn dave(&self) -> (String, UserId) {
        let hash = yapp_server::auth::hash_password(PW).unwrap();
        let dave = yapp_server::testing::insert_user(&self.pool, "dave", &hash).await;
        yapp_server::testing::add_member(&self.pool, self.s.ws_a, dave, "member").await;
        (self.login("dave").await, dave)
    }
}

/// The next `voice.pings` within `wait`, skipping other frames.
async fn pings_within(ws: &mut Ws, wait: Duration) -> Option<(ChannelId, Vec<VoicePingDto>)> {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let Ok(Some(Ok(frame))) = tokio::time::timeout_at(deadline, ws.next()).await else {
            return None;
        };
        if let Message::Text(t) = frame
            && let Ok(Some(ServerFrame::VoicePings { channel_id, pings })) = ServerFrame::decode(&t)
        {
            return Some((channel_id, pings));
        }
    }
}

async fn pings(ws: &mut Ws) -> (ChannelId, Vec<VoicePingDto>) {
    pings_within(ws, Duration::from_secs(2))
        .await
        .expect("voice.pings in time")
}

async fn no_pings(ws: &mut Ws, why: &str) {
    let got = pings_within(ws, QUIET).await;
    assert!(got.is_none(), "{why}: got {got:?}");
}

fn ping(user: UserId, rtt_ms: u32) -> VoicePingDto {
    VoicePingDto {
        user_id: user,
        rtt_ms,
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn pings_reach_only_the_devices_seated_in_that_call(pool: PgPool) {
    let c = Ctx::with_config(pool, config()).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let alice_laptop = c.login("alice").await;
    let (dave, dave_id) = c.dave().await;
    let lounge = c.voice_channel(&alice, c.s.ws_a, "lounge").await;
    let den = c.voice_channel(&alice, c.s.ws_a, "den").await;

    let mut alice_ws = c.gateway_with(&alice, FEATURES).await;
    let mut laptop_ws = c.gateway_with(&alice_laptop, FEATURES).await;
    let mut bob_ws = c.gateway_with(&bob, FEATURES).await;
    let mut bob_old = c.gateway_with(&bob, &["resume.v1", "voice.v1"]).await;
    let mut carol_ws = c.gateway_with(&carol, FEATURES).await;
    let mut dave_ws = c.gateway_with(&dave, FEATURES).await;
    c.join(&alice, lounge).await;
    c.join(&bob, lounge).await;
    c.join(&dave, den).await;

    assert_eq!(c.ping(&alice, 42).await, StatusCode::NO_CONTENT);
    let want = (lounge, vec![ping(c.s.alice, 42)]);
    assert_eq!(pings(&mut bob_ws).await, want, "bob is in the call");
    assert_eq!(
        pings(&mut alice_ws).await,
        want,
        "the same list to everyone"
    );
    no_pings(&mut laptop_ws, "alice's other device isn't in the call").await;
    no_pings(&mut bob_old, "an app without voice.ping.v1").await;
    no_pings(&mut carol_ws, "carol can't even read the channel").await;
    no_pings(&mut dave_ws, "dave reads it, but is in another room").await;

    assert_eq!(c.ping(&dave, 7).await, StatusCode::NO_CONTENT);
    assert_eq!(pings(&mut dave_ws).await, (den, vec![ping(dave_id, 7)]));
    no_pings(&mut bob_ws, "another room's figures stay there").await;
    no_pings(&mut alice_ws, "another room's figures stay there").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn only_the_device_holding_a_seat_may_report(pool: PgPool) {
    let c = Ctx::with_config(pool, config()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let alice_laptop = c.login("alice").await;
    let lounge = c.voice_channel(&alice, c.s.ws_a, "lounge").await;
    let _alice_ws = c.gateway_with(&alice, FEATURES).await;
    let _laptop_ws = c.gateway_with(&alice_laptop, FEATURES).await;
    let mut bob_ws = c.gateway_with(&bob, FEATURES).await;

    let r = c.ping_with(None, json!({"rtt_ms": 10})).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "signed in only");
    assert_eq!(
        c.ping(&alice, 10).await,
        StatusCode::NOT_FOUND,
        "not in voice"
    );

    c.join(&alice, lounge).await;
    c.join(&bob, lounge).await;
    assert_eq!(
        c.ping(&alice_laptop, 10).await,
        StatusCode::NOT_FOUND,
        "the seat is on alice's other device"
    );
    no_pings(&mut bob_ws, "a refused report reaches no one").await;

    for bad in [
        json!({"rtt_ms": -1}),
        json!({"rtt_ms": "12"}),
        json!({"rtt_ms": 1.5}),
        json!({}),
    ] {
        let r = c.ping_with(Some(&alice), bad.clone()).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{bad}");
        assert_eq!(error_code(r).await, "invalid_request");
    }
    no_pings(&mut bob_ws, "nor does a malformed one").await;

    c.leave(&alice).await;
    assert_eq!(c.ping(&alice, 10).await, StatusCode::NOT_FOUND, "left");
    no_pings(&mut bob_ws, "nothing from someone who left").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_round_trip_is_clamped(pool: PgPool) {
    let c = Ctx::with_config(pool, config()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let lounge = c.voice_channel(&alice, c.s.ws_a, "lounge").await;
    let _alice_ws = c.gateway_with(&alice, FEATURES).await;
    let mut bob_ws = c.gateway_with(&bob, FEATURES).await;
    c.join(&alice, lounge).await;
    c.join(&bob, lounge).await;

    assert_eq!(c.ping(&alice, 4_000_000_000).await, StatusCode::NO_CONTENT);
    assert_eq!(pings(&mut bob_ws).await.1, vec![ping(c.s.alice, 5_000)]);
    assert_eq!(c.ping(&alice, 0).await, StatusCode::NO_CONTENT);
    assert_eq!(
        pings(&mut bob_ws).await.1,
        vec![ping(c.s.alice, 0)],
        "loopback can round-trip in under a millisecond"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn reports_are_limited_per_person(pool: PgPool) {
    let config = Config {
        voice_pings_per_user: (2, Duration::from_secs(60)),
        ..config()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let lounge = c.voice_channel(&alice, c.s.ws_a, "lounge").await;
    let _alice_ws = c.gateway_with(&alice, FEATURES).await;
    let mut bob_ws = c.gateway_with(&bob, FEATURES).await;
    c.join(&alice, lounge).await;
    c.join(&bob, lounge).await;

    assert_eq!(c.ping(&alice, 10).await, StatusCode::NO_CONTENT);
    assert_eq!(c.ping(&alice, 20).await, StatusCode::NO_CONTENT);
    let r = c.ping_with(Some(&alice), json!({"rtt_ms": 30})).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(r.headers().contains_key("retry-after"));
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["error"]["limit"], "voice_pings");
    assert_eq!(
        pings(&mut bob_ws).await.1,
        vec![ping(c.s.alice, 20)],
        "the refused report changed nothing"
    );
    assert_eq!(
        c.ping(&bob, 15).await,
        StatusCode::NO_CONTENT,
        "each person has their own allowance"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn reports_go_out_together_and_end_with_the_seat(pool: PgPool) {
    let config = Config {
        voice_ping_batch: Duration::from_millis(300),
        ..config()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let lounge = c.voice_channel(&alice, c.s.ws_a, "lounge").await;
    let mut alice_ws = c.gateway_with(&alice, FEATURES).await;
    let mut bob_ws = c.gateway_with(&bob, FEATURES).await;
    c.join(&alice, lounge).await;
    c.join(&bob, lounge).await;

    c.ping(&alice, 10).await;
    c.ping(&bob, 30).await;
    let (a, b) = if c.s.alice < c.s.bob {
        (ping(c.s.alice, 10), ping(c.s.bob, 30))
    } else {
        (ping(c.s.bob, 30), ping(c.s.alice, 10))
    };
    let both = (lounge, vec![a, b]);
    assert_eq!(pings(&mut bob_ws).await, both, "one frame, sorted by user");
    no_pings(&mut bob_ws, "and only one").await;
    assert_eq!(pings(&mut alice_ws).await, both);

    // Leaving, then coming back: the seat starts over, without a figure.
    c.leave(&alice).await;
    c.join(&alice, lounge).await;
    c.ping(&bob, 31).await;
    assert_eq!(
        pings(&mut bob_ws).await,
        (lounge, vec![ping(c.s.bob, 31)]),
        "alice's old figure went with her seat"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_that_doesnt_name_the_feature_finds_no_such_route(pool: PgPool) {
    let c = Ctx::with_config(pool, config()).await;
    let (alice, _bob, _a, mut bob_ws, _) = two_in_a_call(&c).await;
    let r = c
        .http
        .put(c.url("/v1/voice/ping"))
        .bearer_auth(&alice)
        .json(&json!({"rtt_ms": 10}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert_eq!(error_code(r).await, "unknown_endpoint");
    no_pings(&mut bob_ws, "nothing was kept").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_quiet_reporters_figure_stops_going_out(pool: PgPool) {
    let config = Config {
        voice_ping_stale: Duration::from_millis(600),
        ..config()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob, _a, mut bob_ws, lounge) = two_in_a_call(&c).await;
    c.ping(&bob, 30).await;
    assert_eq!(pings(&mut bob_ws).await.1, vec![ping(c.s.bob, 30)]);
    // Bob's network dies: alice keeps reporting, bob doesn't.
    tokio::time::sleep(Duration::from_millis(700)).await;
    c.ping(&alice, 10).await;
    assert_eq!(
        pings(&mut bob_ws).await,
        (lounge, vec![ping(c.s.alice, 10)]),
        "bob's figure is too old to send"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn who_gets_a_batch_is_decided_when_it_goes(pool: PgPool) {
    let config = Config {
        voice_ping_batch: Duration::from_millis(400),
        ..config()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob, mut alice_ws, mut bob_ws, lounge) = two_in_a_call(&c).await;
    let (dave, _) = c.dave().await;
    let mut dave_ws = c.gateway_with(&dave, FEATURES).await;

    c.ping(&bob, 30).await;
    c.ping(&alice, 10).await;
    // Before the batch goes: alice leaves, dave joins.
    c.leave(&alice).await;
    c.join(&dave, lounge).await;
    assert_eq!(
        pings(&mut bob_ws).await,
        (lounge, vec![ping(c.s.bob, 30)]),
        "alice's figure went with her seat"
    );
    assert_eq!(
        pings(&mut dave_ws).await,
        (lounge, vec![ping(c.s.bob, 30)]),
        "dave is seated when it goes"
    );
    no_pings(&mut alice_ws, "alice left before it went").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn moving_to_another_room_takes_nothing_along(pool: PgPool) {
    let c = Ctx::with_config(pool, config()).await;
    // Made before anyone connects: a new channel resyncs connections without
    // `directory.v1`.
    let den = c
        .voice_channel(&c.login("alice").await, c.s.ws_a, "den")
        .await;
    let (alice, bob, mut alice_ws, mut bob_ws, lounge) = two_in_a_call(&c).await;
    c.ping(&alice, 10).await;
    assert_eq!(pings(&mut bob_ws).await.1, vec![ping(c.s.alice, 10)]);
    assert_eq!(pings(&mut alice_ws).await.1, vec![ping(c.s.alice, 10)]);

    c.join(&alice, den).await;
    c.ping(&bob, 30).await;
    assert_eq!(pings(&mut bob_ws).await, (lounge, vec![ping(c.s.bob, 30)]));
    no_pings(&mut alice_ws, "alice is in the den now").await;
    c.ping(&alice, 11).await;
    assert_eq!(
        pings(&mut alice_ws).await,
        (den, vec![ping(c.s.alice, 11)]),
        "the den starts with her new figure only"
    );
    no_pings(&mut bob_ws, "the den's figures stay there").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_dropped_device_keeps_its_figure_and_another_device_starts_over(pool: PgPool) {
    let config = Config {
        voice_grace: Duration::from_secs(10),
        ..config()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob, alice_ws, mut bob_ws, lounge) = two_in_a_call(&c).await;
    c.ping(&alice, 10).await;
    assert_eq!(pings(&mut bob_ws).await.1, vec![ping(c.s.alice, 10)]);

    // Alice's connection drops; her seat waits out the grace period with its figure
    // (until it's too old, `a_quiet_reporters_figure_stops_going_out`).
    drop(alice_ws);
    tokio::time::sleep(Duration::from_millis(200)).await;
    c.ping(&bob, 30).await;
    let (a, b) = (ping(c.s.alice, 10), ping(c.s.bob, 30));
    let both = if c.s.alice < c.s.bob {
        vec![a, b]
    } else {
        vec![b, a]
    };
    assert_eq!(pings(&mut bob_ws).await, (lounge, both));

    // Her laptop takes the seat: a new seat, without the old figure.
    let laptop = c.login("alice").await;
    let mut laptop_ws = c.gateway_with(&laptop, FEATURES).await;
    c.join(&laptop, lounge).await;
    c.ping(&bob, 31).await;
    let only_bob = (lounge, vec![ping(c.s.bob, 31)]);
    assert_eq!(pings(&mut bob_ws).await, only_bob);
    assert_eq!(
        pings(&mut laptop_ws).await,
        only_bob,
        "the laptop holds the seat"
    );
    assert_eq!(
        c.ping(&alice, 12).await,
        StatusCode::NOT_FOUND,
        "the old device no longer may"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_block_doesnt_hide_pings_in_a_shared_room(pool: PgPool) {
    // Voice states in a workspace channel aren't filtered by blocks (moderators handle
    // shared channels), so pings, which follow the seats, aren't either.
    let c = Ctx::with_config(pool, config()).await;
    let (alice, _bob, _alice_ws, mut bob_ws, lounge) = two_in_a_call(&c).await;
    let r = c
        .http
        .put(c.url(&format!("/v1/account/blocks/{}", c.s.bob)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());
    c.ping(&alice, 10).await;
    assert_eq!(
        pings(&mut bob_ws).await,
        (lounge, vec![ping(c.s.alice, 10)])
    );
}

#[test]
fn a_batch_that_went_out_lets_the_next_report_start_another() {
    use std::time::Instant;
    use yapp_server::hub::{Arrival, Hub, KillSwitch, PingReported, Registration};
    let hub = Hub::new(16);
    let (user, session) = (UserId::new(), yapp_domain::SessionId::new());
    let room = ChannelId::new();
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    hub.register(Registration {
        conn: hub.next_conn_id(),
        user,
        session,
        channels: vec![room],
        channels_as_of: Instant::now(),
        tx,
        kill: KillSwitch::new(),
        chosen: Default::default(),
        presence_rev: 0,
        blocks: Default::default(),
        wants_presence: false,
        wants_voice: true,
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
        wants_voice_pings: true,
        wants_friends: false,
        wants_direct_calls: false,
        wants_inbox: false,
        wants_voice_host: false,
        wants_soundboard: false,
        wants_thrown: false,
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
    let max_age = Duration::from_secs(15);
    let now = Instant::now();
    assert_eq!(
        hub.report_ping(user, session, 10, now),
        PingReported::First(room)
    );
    assert_eq!(hub.report_ping(user, session, 11, now), PingReported::Kept);
    hub.send_pings(room, now, max_age);
    assert_eq!(
        hub.report_ping(user, session, 12, now),
        PingReported::First(room),
        "nothing left waiting after a send"
    );
    hub.send_pings(room, now, max_age);
    hub.send_pings(room, now, max_age);
    assert_eq!(
        hub.report_ping(user, session, 13, now),
        PingReported::First(room)
    );
}
