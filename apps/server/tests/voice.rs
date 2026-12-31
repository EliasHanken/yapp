//! Voice channels and who is in them (M2a slice 1): joining, leaving, mute and deafen,
//! seen live by everyone who can read the channel; held briefly through a dropped
//! connection; lost at once with access. No audio yet.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use yapp_domain::{ChannelId, SessionId, UserId, WorkspaceId};
use yapp_protocol::gateway::{ClientFrame, Hello, ServerFrame};
use yapp_protocol::http::{CreateChannelResponse, JoinVoiceResponse, VoiceStateDto};
use yapp_protocol::share::ShareKind;
use yapp_server::app::Config;
use yapp_server::hub::{Arrival, JoinRefused};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

const QUIET: Duration = Duration::from_millis(300);
const WAIT: Duration = Duration::from_secs(2);

/// Connect with `voice.v1` and return the socket and the voice snapshot after `ready`.
async fn connect(c: &Ctx, token: &str) -> (Ws, Vec<VoiceStateDto>) {
    let (ws, states, _) = connect_seated(c, token).await;
    (ws, states)
}

/// [`connect`], also returning where this device's seat is.
async fn connect_seated(c: &Ctx, token: &str) -> (Ws, Vec<VoiceStateDto>, Option<ChannelId>) {
    let (mut ws, _) = connect_with(c, token, &["resume.v1", "voice.v1"]).await;
    let states = match raw_frame(&mut ws, WAIT).await {
        Some(ServerFrame::VoiceSnapshot { states }) => states,
        other => panic!("expected voice.snapshot, got {other:?}"),
    };
    let seat = seat_frame(&mut ws).await;
    (ws, states, seat)
}

/// The next `voice.seat`, skipping anything else.
async fn seat_frame(ws: &mut Ws) -> Option<ChannelId> {
    loop {
        match raw_frame(ws, WAIT).await {
            Some(ServerFrame::VoiceSeat { channel_id }) => return channel_id,
            Some(_) => continue,
            None => panic!("expected voice.seat"),
        }
    }
}

async fn connect_with(c: &Ctx, token: &str, features: &[&str]) -> (Ws, ServerFrame) {
    let url = format!("ws://{}/v1/gateway", c.srv.addr);
    let mut ws = tokio_tungstenite::connect_async(url).await.unwrap().0;
    let hello = ClientFrame::Hello(Hello {
        protocol: 1,
        token: token.into(),
        features: features.iter().map(|f| (*f).to_owned()).collect(),
        resume: Default::default(),
        revisions: Default::default(),
    });
    ws.send(Message::text(serde_json::to_string(&hello).unwrap()))
        .await
        .unwrap();
    let ready = next_frame(&mut ws, WAIT).await.expect("ready");
    assert!(matches!(ready, ServerFrame::Ready(_)), "{ready:?}");
    (ws, ready)
}

/// The next frame others' voice changes would show in: your own seat's whereabouts
/// (`voice.seat`) are left to [`seat_frame`].
async fn next_frame(ws: &mut Ws, wait: Duration) -> Option<ServerFrame> {
    loop {
        match raw_frame(ws, wait).await {
            Some(ServerFrame::VoiceSeat { .. }) => continue,
            other => return other,
        }
    }
}

async fn raw_frame(ws: &mut Ws, wait: Duration) -> Option<ServerFrame> {
    loop {
        match tokio::time::timeout(wait, ws.next()).await {
            Ok(Some(Ok(Message::Text(t)))) => match ServerFrame::decode(&t).unwrap() {
                // Messages and read marks aren't what these tests watch.
                Some(
                    ServerFrame::MessageCreated { .. }
                    | ServerFrame::ReadUpdated { .. }
                    | ServerFrame::ChannelRevised { .. },
                ) => continue,
                other => return other,
            },
            Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => continue,
            _ => return None,
        }
    }
}

async fn expect(ws: &mut Ws, want: ServerFrame) {
    let got = next_frame(ws, WAIT).await;
    assert_eq!(got.as_ref(), Some(&want));
}

async fn expect_quiet(ws: &mut Ws, why: &str) {
    let frame = next_frame(ws, QUIET).await;
    assert!(frame.is_none(), "{why}: got {frame:?}");
}

fn state(user: UserId, channel: ChannelId, mute: bool, deaf: bool) -> VoiceStateDto {
    VoiceStateDto {
        user_id: user,
        channel_id: channel,
        self_mute: mute,
        self_deaf: deaf,
        sharing: None,
        camera: false,
        muted_by_staff: false,
        terminal: None,
        aside: None,
        second_share: None,
        asking: None,
    }
}

impl Ctx {
    async fn voice_channel(
        &self,
        token: &str,
        ws: WorkspaceId,
        name: &str,
        kind: &str,
    ) -> ChannelId {
        let body = json!({"name": name, "kind": kind, "medium": "voice"});
        let r = self
            .post_json(token, &format!("/v1/workspaces/{ws}/channels"), &body)
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<CreateChannelResponse>().await.unwrap().channel.id
    }

    async fn join_voice(&self, token: &str, ch: ChannelId) -> reqwest::Response {
        self.http
            .put(self.url(&format!("/v1/channels/{ch}/voice")))
            .bearer_auth(token)
            .json(&json!({}))
            .send()
            .await
            .unwrap()
    }

    async fn update_voice(&self, token: &str, body: serde_json::Value) -> StatusCode {
        self.http
            .patch(self.url("/v1/voice"))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn leave_voice(&self, token: &str) -> StatusCode {
        self.http
            .delete(self.url("/v1/voice"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn joining_muting_and_leaving_are_seen_live_by_readers_only(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let lounge = c.voice_channel(&alice, c.s.ws_a, "lounge", "public").await;
    let (mut bob_ws, before) = connect(&c, &bob).await;
    assert!(before.is_empty());
    let (mut carol_ws, _) = connect(&c, &carol).await;
    let (_alice_ws, _) = connect(&c, &alice).await;

    let joined = c.join_voice(&alice, lounge).await;
    assert_eq!(joined.status(), StatusCode::OK);
    let me = state(c.s.alice, lounge, false, false);
    assert_eq!(
        joined.json::<JoinVoiceResponse>().await.unwrap().states,
        vec![me]
    );
    expect(&mut bob_ws, ServerFrame::VoiceJoined(me)).await;
    expect_quiet(&mut carol_ws, "carol can't read ws_a").await;

    assert_eq!(
        c.update_voice(&alice, json!({"self_mute": true})).await,
        StatusCode::NO_CONTENT
    );
    expect(
        &mut bob_ws,
        ServerFrame::VoiceJoined(state(c.s.alice, lounge, true, false)),
    )
    .await;
    assert_eq!(
        c.update_voice(&alice, json!({"self_mute": false, "self_deaf": true}))
            .await,
        StatusCode::NO_CONTENT
    );
    expect(
        &mut bob_ws,
        ServerFrame::VoiceJoined(state(c.s.alice, lounge, true, true)),
    )
    .await;

    assert_eq!(c.leave_voice(&alice).await, StatusCode::NO_CONTENT);
    expect(
        &mut bob_ws,
        ServerFrame::VoiceLeft {
            user_id: c.s.alice,
            channel_id: lounge,
        },
    )
    .await;
    assert_eq!(
        c.leave_voice(&alice).await,
        StatusCode::NO_CONTENT,
        "again is fine"
    );
    assert_eq!(
        c.update_voice(&alice, json!({"self_mute": true})).await,
        StatusCode::NOT_FOUND,
        "not in voice"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn who_may_join_and_where(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, carol) = (c.login("alice").await, c.login("carol").await);
    let lounge = c.voice_channel(&alice, c.s.ws_a, "lounge", "public").await;
    let study = c.voice_channel(&alice, c.s.ws_a, "study", "public").await;

    assert_eq!(
        c.join_voice(&alice, lounge).await.status(),
        StatusCode::BAD_REQUEST,
        "this device isn't connected to the gateway"
    );
    let (_alice_ws, _) = connect(&c, &alice).await;
    let (_carol_ws, _) = connect(&c, &carol).await;
    assert_eq!(
        c.join_voice(&alice, c.s.a_general).await.status(),
        StatusCode::BAD_REQUEST,
        "a text channel has no voice room"
    );
    assert_eq!(
        c.join_voice(&carol, lounge).await.status(),
        StatusCode::NOT_FOUND,
        "carol can't read it"
    );

    let (mut bob_ws, _) = connect(&c, &c.login("bob").await).await;
    assert_eq!(c.join_voice(&alice, lounge).await.status(), StatusCode::OK);
    expect(
        &mut bob_ws,
        ServerFrame::VoiceJoined(state(c.s.alice, lounge, false, false)),
    )
    .await;
    assert_eq!(c.join_voice(&alice, study).await.status(), StatusCode::OK);
    expect(
        &mut bob_ws,
        ServerFrame::VoiceLeft {
            user_id: c.s.alice,
            channel_id: lounge,
        },
    )
    .await;
    expect(
        &mut bob_ws,
        ServerFrame::VoiceJoined(state(c.s.alice, study, false, false)),
    )
    .await;
}

#[sqlx::test(migrations = "./migrations")]
async fn connecting_shows_who_is_there_and_old_clients_hear_nothing(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let lounge = c.voice_channel(&alice, c.s.ws_a, "lounge", "public").await;
    let (mut old, _) = connect_with(&c, &bob, &["resume.v1"]).await;
    let (_alice_ws, _) = connect(&c, &alice).await;
    c.join_voice(&alice, lounge).await;
    let (_bob_ws, snapshot) = connect(&c, &bob).await;
    assert_eq!(snapshot, vec![state(c.s.alice, lounge, false, false)]);
    expect_quiet(&mut old, "no voice.v1, no voice frames").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_dropped_connection_keeps_you_in_voice_for_a_moment(pool: PgPool) {
    let config = Config {
        voice_grace: Duration::from_millis(600),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let lounge = c.voice_channel(&alice, c.s.ws_a, "lounge", "public").await;
    let (mut bob_ws, _) = connect(&c, &bob).await;
    let (alice_ws, _) = connect(&c, &alice).await;
    c.join_voice(&alice, lounge).await;
    expect(
        &mut bob_ws,
        ServerFrame::VoiceJoined(state(c.s.alice, lounge, false, false)),
    )
    .await;

    drop(alice_ws);
    expect_quiet(&mut bob_ws, "a blip isn't leaving").await;
    let (_again, snapshot) = connect(&c, &alice).await;
    assert_eq!(
        snapshot,
        vec![state(c.s.alice, lounge, false, false)],
        "still there"
    );
    expect_quiet(&mut bob_ws, "back in time").await;
    tokio::time::sleep(Duration::from_millis(900)).await;
    expect_quiet(&mut bob_ws, "a reconnected device stays").await;
    drop(_again);
    expect(
        &mut bob_ws,
        ServerFrame::VoiceLeft {
            user_id: c.s.alice,
            channel_id: lounge,
        },
    )
    .await;
}

#[sqlx::test(migrations = "./migrations")]
async fn losing_access_takes_you_out_of_voice_at_once(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let room = c
        .voice_channel(&alice, c.s.ws_a, "back-room", "private")
        .await;
    let add = c
        .http
        .put(c.url(&format!("/v1/channels/{room}/members/{}", c.s.bob)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(add.status().is_success(), "{}", add.status());
    let (mut alice_ws, _) = connect(&c, &alice).await;
    let (_bob_ws, _) = connect(&c, &bob).await;
    assert_eq!(c.join_voice(&bob, room).await.status(), StatusCode::OK);
    expect(
        &mut alice_ws,
        ServerFrame::VoiceJoined(state(c.s.bob, room, false, false)),
    )
    .await;

    let removed = c
        .http
        .delete(c.url(&format!("/v1/channels/{room}/members/{}", c.s.bob)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(removed.status().is_success());
    expect(
        &mut alice_ws,
        ServerFrame::VoiceLeft {
            user_id: c.s.bob,
            channel_id: room,
        },
    )
    .await;
    assert_eq!(
        c.update_voice(&bob, json!({"self_mute": true})).await,
        StatusCode::NOT_FOUND,
        "bob is out"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn channels_say_whether_they_are_voice(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let lounge = c.voice_channel(&alice, c.s.ws_a, "lounge", "public").await;
    let list: serde_json::Value = c.get(&alice, "/v1/workspaces").await.json().await.unwrap();
    let channels = list["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|w| w["channels"].as_array().unwrap().clone())
        .collect::<Vec<_>>();
    let lounge_json = channels
        .iter()
        .find(|ch| ch["id"] == json!(lounge))
        .unwrap();
    assert_eq!(lounge_json["medium"], "voice");
    let general = channels
        .iter()
        .find(|ch| ch["id"] == json!(c.s.a_general))
        .unwrap();
    assert!(general.get("medium").is_none(), "text is left out");
}

#[sqlx::test(migrations = "./migrations")]
async fn signing_out_leaves_voice_without_waiting(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let lounge = c.voice_channel(&alice, c.s.ws_a, "lounge", "public").await;
    let (mut bob_ws, _) = connect(&c, &bob).await;
    let (_alice_ws, _) = connect(&c, &alice).await;
    c.join_voice(&alice, lounge).await;
    expect(
        &mut bob_ws,
        ServerFrame::VoiceJoined(state(c.s.alice, lounge, false, false)),
    )
    .await;
    let out = c
        .http
        .delete(c.url("/v1/sessions/current"))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(out.status().is_success());
    expect(
        &mut bob_ws,
        ServerFrame::VoiceLeft {
            user_id: c.s.alice,
            channel_id: lounge,
        },
    )
    .await;
}

/// Her app gave up waiting, and she left: the join that comes through after that doesn't
/// put her in the room.
#[sqlx::test(migrations = "./migrations")]
async fn a_join_that_comes_through_after_you_left_gives_no_seat(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let lounge = c.voice_channel(&alice, c.s.ws_a, "lounge", "public").await;
    let (_ws, _) = connect(&c, &alice).await;
    let mut held = c.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE channels IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *held)
        .await
        .unwrap();
    let leaves = async {
        c.someone_waits().await;
        assert_eq!(c.leave_voice(&alice).await, StatusCode::NO_CONTENT);
        held.commit().await.unwrap();
    };
    let (joined, ()) = tokio::join!(c.join_voice(&alice, lounge), leaves);
    assert_eq!(joined.status(), StatusCode::BAD_REQUEST);
    assert_eq!(c.srv.state().hub.voice_channel_of(c.s.alice), None);

    assert_eq!(c.join_voice(&alice, lounge).await.status(), StatusCode::OK);
}

/// She asked twice, as when the first answer didn't come: whichever goes through first, the
/// one asked for later counts, also if the first took her out of another room. Leaving in
/// between is newer than what was asked for before it.
#[sqlx::test(migrations = "./migrations")]
async fn of_two_joins_the_one_asked_for_later_counts(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let [den, lounge, studio] = [
        c.voice_channel(&alice, c.s.ws_a, "den", "public").await,
        c.voice_channel(&alice, c.s.ws_a, "lounge", "public").await,
        c.voice_channel(&alice, c.s.ws_a, "studio", "public").await,
    ];
    let (_ws, _) = connect(&c, &alice).await;
    let (hub, user) = (&c.srv.state().hub, c.s.alice);
    let session = sqlx::query_scalar("SELECT id FROM sessions WHERE user_id = $1")
        .bind(user.as_uuid())
        .fetch_one(&c.pool)
        .await
        .map(SessionId::from_uuid)
        .unwrap();
    let asks = || Arrival::new(hub.seat_turn(), false, false);
    let lands = |room, asked| hub.join_voice(user, session, room, asked).map(|_| ());

    for in_order in [true, false] {
        lands(den, asks()).unwrap();
        let (older, newer) = (asks(), asks());
        if in_order {
            assert_eq!(lands(lounge, older.clone()), Ok(()));
        }
        assert_eq!(lands(studio, newer), Ok(()), "in order: {in_order}");
        assert_eq!(lands(lounge, older), Err(JoinRefused::Overtaken));
        assert_eq!(hub.voice_channel_of(user), Some(studio));
    }

    let (older, newer) = (asks(), asks());
    lands(lounge, older).unwrap();
    hub.leave_voice(user);
    assert_eq!(lands(studio, newer), Err(JoinRefused::Overtaken));
    assert_eq!(hub.voice_channel_of(user), None);
}

#[sqlx::test(migrations = "./migrations")]
async fn each_device_learns_whether_it_holds_your_seat(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (laptop, desktop) = (c.login("alice").await, c.login("alice").await);
    let lounge = c.voice_channel(&laptop, c.s.ws_a, "lounge", "public").await;
    let den = c.voice_channel(&laptop, c.s.ws_a, "den", "public").await;
    let (mut laptop_ws, _, seat) = connect_seated(&c, &laptop).await;
    assert_eq!(seat, None, "not in voice");
    let (mut desktop_ws, _, _) = connect_seated(&c, &desktop).await;

    assert!(c.join_voice(&laptop, lounge).await.status().is_success());
    assert_eq!(seat_frame(&mut laptop_ws).await, Some(lounge));
    assert_eq!(seat_frame(&mut desktop_ws).await, None, "not here");

    // The same room from the other device: only the seat's device changed.
    assert!(c.join_voice(&desktop, lounge).await.status().is_success());
    assert_eq!(seat_frame(&mut laptop_ws).await, None, "moved away");
    assert_eq!(seat_frame(&mut desktop_ws).await, Some(lounge));

    assert!(c.join_voice(&desktop, den).await.status().is_success());
    assert_eq!(seat_frame(&mut desktop_ws).await, Some(den));
    let (_again, _, seat) = connect_seated(&c, &desktop).await;
    assert_eq!(
        seat,
        Some(den),
        "a new connection of the device hears it too"
    );
    let (_other, _, seat) = connect_seated(&c, &laptop).await;
    assert_eq!(seat, None);

    assert_eq!(c.leave_voice(&desktop).await, StatusCode::NO_CONTENT);
    assert_eq!(seat_frame(&mut desktop_ws).await, None, "left");
}

// Screen sharing (M2b slice 1): who is sharing shows in voice states, the way muting
// does. Only the device holding the seat may say it shares, and only where the person
// may share; the share ends with the seat.

impl Ctx {
    async fn share(&self, token: &str, body: serde_json::Value) -> StatusCode {
        self.http
            .put(self.url("/v1/voice/share"))
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn stop_sharing(&self, token: &str) -> StatusCode {
        self.http
            .delete(self.url("/v1/voice/share"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status()
    }
}

/// The next voice state for `user`, failing on anything else.
async fn next_state(ws: &mut Ws, user: UserId) -> VoiceStateDto {
    match next_frame(ws, WAIT).await {
        Some(ServerFrame::VoiceJoined(state)) if state.user_id == user => state,
        other => panic!("expected {user}'s voice state, got {other:?}"),
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn sharing_is_seen_live_by_readers_only_and_ends_with_the_seat(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let lounge = c.voice_channel(&alice, c.s.ws_a, "lounge", "public").await;
    let (mut bob_ws, _) = connect(&c, &bob).await;
    let (mut carol_ws, _) = connect(&c, &carol).await;
    let (_alice_ws, _) = connect(&c, &alice).await;
    c.join_voice(&alice, lounge).await;
    next_state(&mut bob_ws, c.s.alice).await;

    let before = time::OffsetDateTime::now_utc();
    assert_eq!(
        c.share(&alice, json!({"kind": "window"})).await,
        StatusCode::NO_CONTENT
    );
    let after = time::OffsetDateTime::now_utc();
    let shown = next_state(&mut bob_ws, c.s.alice).await;
    let share = shown.sharing.expect("bob sees alice sharing");
    assert_eq!(share.kind, Some(ShareKind::Window));
    // The wire keeps whole seconds' precision and better; allow for rounding.
    assert!(
        share.since >= before - time::Duration::seconds(1) && share.since <= after,
        "since when: {:?}",
        share.since
    );
    assert_eq!(
        shown,
        VoiceStateDto {
            sharing: Some(share),
            ..state(c.s.alice, lounge, false, false)
        }
    );
    expect_quiet(&mut carol_ws, "carol can't read ws_a").await;
    let (_late, snapshot) = connect(&c, &bob).await;
    assert_eq!(
        snapshot,
        vec![shown],
        "a new connection's snapshot says so too"
    );

    assert_eq!(
        c.update_voice(&alice, json!({"self_mute": true})).await,
        StatusCode::NO_CONTENT
    );
    let muted = next_state(&mut bob_ws, c.s.alice).await;
    assert_eq!(
        (muted.self_mute, muted.sharing),
        (true, Some(share)),
        "muting keeps the share"
    );

    assert_eq!(
        c.share(&alice, json!({"kind": "screen"})).await,
        StatusCode::NO_CONTENT
    );
    let switched = next_state(&mut bob_ws, c.s.alice).await.sharing.unwrap();
    assert_eq!(
        switched.kind,
        Some(ShareKind::Screen),
        "switched to a screen"
    );
    assert_eq!(switched.since, share.since, "still the same share");

    assert_eq!(c.stop_sharing(&alice).await, StatusCode::NO_CONTENT);
    assert_eq!(next_state(&mut bob_ws, c.s.alice).await.sharing, None);
    assert_eq!(
        c.stop_sharing(&alice).await,
        StatusCode::NO_CONTENT,
        "stopping twice is fine"
    );
    expect_quiet(&mut bob_ws, "nothing changed").await;

    assert_eq!(c.share(&alice, json!({})).await, StatusCode::NO_CONTENT);
    let unknown = next_state(&mut bob_ws, c.s.alice).await.sharing.unwrap();
    assert_eq!(unknown.kind, None, "the app may not know what it shares");
    assert_eq!(c.leave_voice(&alice).await, StatusCode::NO_CONTENT);
    expect(
        &mut bob_ws,
        ServerFrame::VoiceLeft {
            user_id: c.s.alice,
            channel_id: lounge,
        },
    )
    .await;
    c.join_voice(&alice, lounge).await;
    assert_eq!(
        next_state(&mut bob_ws, c.s.alice).await.sharing,
        None,
        "leaving ended the share"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn only_the_device_in_the_call_shares_and_only_in_that_room(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let alice_laptop = c.login("alice").await;
    let lounge = c.voice_channel(&alice, c.s.ws_a, "lounge", "public").await;
    let den = c.voice_channel(&alice, c.s.ws_a, "den", "public").await;
    let (mut bob_ws, _) = connect(&c, &bob).await;
    let (_alice_ws, _) = connect(&c, &alice).await;
    let (_laptop_ws, _) = connect(&c, &alice_laptop).await;
    assert_eq!(
        c.share(&alice, json!({"kind": "window"})).await,
        StatusCode::NOT_FOUND,
        "not in a call"
    );

    c.join_voice(&alice, lounge).await;
    next_state(&mut bob_ws, c.s.alice).await;
    assert_eq!(
        c.share(&alice_laptop, json!({"kind": "window"})).await,
        StatusCode::NOT_FOUND,
        "the seat is on another device"
    );
    expect_quiet(&mut bob_ws, "nobody shares").await;
    assert_eq!(c.stop_sharing(&alice_laptop).await, StatusCode::NO_CONTENT);
    expect_quiet(&mut bob_ws, "nothing to stop").await;

    c.share(&alice, json!({"kind": "window"})).await;
    let share = next_state(&mut bob_ws, c.s.alice).await.sharing;
    assert!(share.is_some());
    assert_eq!(c.stop_sharing(&alice_laptop).await, StatusCode::NO_CONTENT);
    expect_quiet(&mut bob_ws, "only the sharing device stops it").await;
    c.join_voice(&alice, lounge).await;
    assert_eq!(
        next_state(&mut bob_ws, c.s.alice).await.sharing,
        None,
        "joining again starts not sharing: the app says again if it still is"
    );
    c.share(&alice, json!({"kind": "window"})).await;
    assert!(next_state(&mut bob_ws, c.s.alice).await.sharing.is_some());

    c.join_voice(&alice, den).await;
    expect(
        &mut bob_ws,
        ServerFrame::VoiceLeft {
            user_id: c.s.alice,
            channel_id: lounge,
        },
    )
    .await;
    assert_eq!(
        next_state(&mut bob_ws, c.s.alice).await,
        state(c.s.alice, den, false, false),
        "moving to another room ends the share"
    );

    c.share(&alice, json!({"kind": "window"})).await;
    assert!(next_state(&mut bob_ws, c.s.alice).await.sharing.is_some());
    c.join_voice(&alice_laptop, den).await;
    assert_eq!(
        next_state(&mut bob_ws, c.s.alice).await,
        state(c.s.alice, den, false, false),
        "the seat moving to another device ends the share"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_removed_or_signed_out_person_cant_start_sharing(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let room = c
        .voice_channel(&alice, c.s.ws_a, "back-room", "private")
        .await;
    let add = c
        .http
        .put(c.url(&format!("/v1/channels/{room}/members/{}", c.s.bob)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(add.status().is_success());
    let (mut alice_ws, _) = connect(&c, &alice).await;
    let (_bob_ws, _) = connect(&c, &bob).await;
    c.join_voice(&bob, room).await;
    next_state(&mut alice_ws, c.s.bob).await;
    c.share(&bob, json!({"kind": "screen"})).await;
    assert!(next_state(&mut alice_ws, c.s.bob).await.sharing.is_some());

    let removed = c
        .http
        .delete(c.url(&format!("/v1/channels/{room}/members/{}", c.s.bob)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(removed.status().is_success());
    expect(
        &mut alice_ws,
        ServerFrame::VoiceLeft {
            user_id: c.s.bob,
            channel_id: room,
        },
    )
    .await;
    assert_eq!(
        c.share(&bob, json!({"kind": "screen"})).await,
        StatusCode::NOT_FOUND,
        "bob is out, and his share with him"
    );
    expect_quiet(&mut alice_ws, "no share from bob").await;

    c.join_voice(&alice, room).await;
    let out = c
        .http
        .delete(c.url("/v1/sessions/current"))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(out.status().is_success());
    assert_eq!(
        c.share(&alice, json!({"kind": "screen"})).await,
        StatusCode::UNAUTHORIZED,
        "a signed-out device can't"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_device_back_from_a_dropped_connection_starts_not_sharing(pool: PgPool) {
    let config = Config {
        voice_grace: Duration::from_secs(5),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let lounge = c.voice_channel(&alice, c.s.ws_a, "lounge", "public").await;
    let (mut bob_ws, _) = connect(&c, &bob).await;
    let (alice_ws, _) = connect(&c, &alice).await;
    c.join_voice(&alice, lounge).await;
    next_state(&mut bob_ws, c.s.alice).await;
    c.share(&alice, json!({"kind": "screen"})).await;
    assert!(next_state(&mut bob_ws, c.s.alice).await.sharing.is_some());

    drop(alice_ws);
    expect_quiet(&mut bob_ws, "a blip isn't leaving").await;
    let (_again, snapshot) = connect(&c, &alice).await;
    let not_sharing = state(c.s.alice, lounge, false, false);
    assert_eq!(
        next_state(&mut bob_ws, c.s.alice).await,
        not_sharing,
        "back, still seated, no longer shown sharing"
    );
    assert_eq!(snapshot, vec![not_sharing]);
}

#[sqlx::test(migrations = "./migrations")]
async fn showing_yourself_louder_is_rate_limited_but_going_quieter_never_is(pool: PgPool) {
    let config = Config {
        voice_changes_per_user: (3, Duration::from_secs(60)),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let lounge = c.voice_channel(&alice, c.s.ws_a, "lounge", "public").await;
    let (mut bob_ws, _) = connect(&c, &bob).await;
    let (_alice_ws, _) = connect(&c, &alice).await;
    c.join_voice(&alice, lounge).await;
    next_state(&mut bob_ws, c.s.alice).await;

    let mute = |on: bool| json!({ "self_mute": on });
    assert_eq!(
        c.share(&alice, json!({"kind": "window"})).await,
        StatusCode::NO_CONTENT
    );
    next_state(&mut bob_ws, c.s.alice).await;
    assert_eq!(
        c.update_voice(&alice, mute(true)).await,
        StatusCode::NO_CONTENT
    );
    next_state(&mut bob_ws, c.s.alice).await;
    assert_eq!(
        c.update_voice(&alice, mute(false)).await,
        StatusCode::NO_CONTENT
    );
    next_state(&mut bob_ws, c.s.alice).await;
    assert_eq!(
        c.share(&alice, json!({"kind": "screen"})).await,
        StatusCode::NO_CONTENT
    );
    next_state(&mut bob_ws, c.s.alice).await;

    assert_eq!(
        c.share(&alice, json!({"kind": "window"})).await,
        StatusCode::TOO_MANY_REQUESTS,
        "a fourth louder change within the minute"
    );
    assert_eq!(
        c.update_voice(&alice, mute(false)).await,
        StatusCode::TOO_MANY_REQUESTS
    );
    expect_quiet(&mut bob_ws, "refused changes reach no one").await;

    assert_eq!(c.stop_sharing(&alice).await, StatusCode::NO_CONTENT);
    assert_eq!(next_state(&mut bob_ws, c.s.alice).await.sharing, None);
    assert_eq!(
        c.update_voice(&alice, json!({"self_deaf": true})).await,
        StatusCode::NO_CONTENT
    );
    assert!(
        next_state(&mut bob_ws, c.s.alice).await.self_deaf,
        "going quieter always works"
    );
}
