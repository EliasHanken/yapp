//! Camera in calls (`camera.v1`, docs/plans/2026-12-21-camera.md, slice 1): whose camera
//! is on shows in voice states, the way sharing does. Only the device holding the seat
//! may say its camera is on, only where the person may be seen, never while they're
//! timed out, and never past the room's cap; the camera ends with the seat. The pass
//! lists `camera` alongside the microphone and the share (tested in `media.rs`).
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use futures_util::StreamExt;
use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::{Ctx, Ws, error_code, next_matching};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, UserId, WorkspaceId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{CreateChannelResponse, VoiceStateDto};
use yapp_server::app::Config;

/// What an app watching voice asks for. Seeing cameras needs nothing more: older apps
/// ignore the field.
const FEATURES: &[&str] = &["resume.v1", "voice.v1"];
/// Long enough for a frame that was coming to have come.
const QUIET: Duration = Duration::from_millis(300);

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

    /// `PUT` (on) or `DELETE` (off) `/v1/voice/camera`, as an app naming `features`.
    async fn camera_as(&self, token: Option<&str>, on: bool, features: &str) -> reqwest::Response {
        let url = self.url("/v1/voice/camera");
        let r = if on {
            self.http.put(url)
        } else {
            self.http.delete(url)
        };
        let r = r.header("yapp-features", features);
        let r = match token {
            Some(token) => r.bearer_auth(token),
            None => r,
        };
        r.send().await.unwrap()
    }

    async fn camera(&self, token: &str, on: bool) -> reqwest::Response {
        self.camera_as(Some(token), on, "voice.v1, camera.v1").await
    }
}

/// The next voice state for `user`, skipping other frames.
async fn next_state(ws: &mut Ws, user: UserId) -> VoiceStateDto {
    next_matching(ws, "a voice state", |f| match f {
        ServerFrame::VoiceJoined(state) if state.user_id == user => Some(state),
        _ => None,
    })
    .await
}

/// The voice snapshot a new connection gets.
async fn snapshot(ws: &mut Ws) -> Vec<VoiceStateDto> {
    next_matching(ws, "voice.snapshot", |f| match f {
        ServerFrame::VoiceSnapshot { states } => Some(states),
        _ => None,
    })
    .await
}

/// No voice frame comes for a moment.
async fn no_voice_frames(ws: &mut Ws, why: &str) {
    let deadline = tokio::time::Instant::now() + QUIET;
    while let Ok(Some(Ok(frame))) = tokio::time::timeout_at(deadline, ws.next()).await {
        if let Message::Text(t) = frame
            && let Ok(Some(frame)) = ServerFrame::decode(&t)
            && matches!(
                frame,
                ServerFrame::VoiceJoined(_) | ServerFrame::VoiceLeft { .. }
            )
        {
            panic!("{why}: got {frame:?}");
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_camera_is_seen_live_by_readers_only_and_ends_with_the_seat(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob, carol) = (
        c.login("alice").await,
        c.login("bob").await,
        c.login("carol").await,
    );
    let lounge = c.voice_channel(&alice, c.s.ws_a, "lounge").await;
    let den = c.voice_channel(&alice, c.s.ws_a, "den").await;
    let mut bob_ws = c.gateway_with(&bob, FEATURES).await;
    let mut carol_ws = c.gateway_with(&carol, FEATURES).await;
    let _alice_ws = c.gateway_with(&alice, FEATURES).await;
    c.join(&alice, lounge).await;
    assert!(!next_state(&mut bob_ws, c.s.alice).await.camera);

    assert_eq!(
        c.camera(&alice, true).await.status(),
        StatusCode::NO_CONTENT
    );
    let on = next_state(&mut bob_ws, c.s.alice).await;
    assert!(on.camera, "bob sees alice's camera on");
    assert_eq!((on.channel_id, on.sharing), (lounge, None));
    no_voice_frames(&mut carol_ws, "carol can't read ws_a").await;
    let mut late = c.gateway_with(&bob, FEATURES).await;
    assert_eq!(
        snapshot(&mut late).await,
        vec![on],
        "a new connection's snapshot says so too"
    );

    assert_eq!(
        c.camera(&alice, true).await.status(),
        StatusCode::NO_CONTENT
    );
    no_voice_frames(&mut bob_ws, "on again changes nothing").await;
    let muted = c
        .http
        .patch(c.url("/v1/voice"))
        .bearer_auth(&alice)
        .json(&json!({"self_mute": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(muted.status(), StatusCode::NO_CONTENT);
    let muted = next_state(&mut bob_ws, c.s.alice).await;
    assert!(muted.self_mute && muted.camera, "muting keeps the camera");

    assert_eq!(
        c.camera(&alice, false).await.status(),
        StatusCode::NO_CONTENT
    );
    assert!(!next_state(&mut bob_ws, c.s.alice).await.camera);
    assert_eq!(
        c.camera(&alice, false).await.status(),
        StatusCode::NO_CONTENT,
        "off twice is fine"
    );
    no_voice_frames(&mut bob_ws, "nothing changed").await;

    c.camera(&alice, true).await;
    assert!(next_state(&mut bob_ws, c.s.alice).await.camera);
    c.leave(&alice).await;
    c.join(&alice, lounge).await;
    assert!(
        !next_state(&mut bob_ws, c.s.alice).await.camera,
        "leaving ended it: a rejoin starts with the camera off"
    );

    c.camera(&alice, true).await;
    assert!(next_state(&mut bob_ws, c.s.alice).await.camera);
    c.join(&alice, lounge).await;
    assert!(
        !next_state(&mut bob_ws, c.s.alice).await.camera,
        "joining again from the same device starts off too: the app says again"
    );

    c.camera(&alice, true).await;
    assert!(next_state(&mut bob_ws, c.s.alice).await.camera);
    c.join(&alice, den).await;
    let moved = next_state(&mut bob_ws, c.s.alice).await;
    assert_eq!(
        (moved.channel_id, moved.camera),
        (den, false),
        "moving to another room ends it"
    );

    c.camera(&alice, true).await;
    assert!(next_state(&mut bob_ws, c.s.alice).await.camera);
    let alice_laptop = c.login("alice").await;
    let _laptop_ws = c.gateway_with(&alice_laptop, FEATURES).await;
    c.join(&alice_laptop, den).await;
    assert!(
        !next_state(&mut bob_ws, c.s.alice).await.camera,
        "the seat moving to another device ends it"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_camera_needs_a_seat_on_this_device_the_right_and_no_time_out(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let alice_laptop = c.login("alice").await;
    let (_, moderator) = c.joined("mona", c.s.ws_a, "moderator").await;
    let lounge = c.voice_channel(&alice, c.s.ws_a, "lounge").await;
    let mut bob_ws = c.gateway_with(&bob, FEATURES).await;
    let _alice_ws = c.gateway_with(&alice, FEATURES).await;
    let _laptop_ws = c.gateway_with(&alice_laptop, FEATURES).await;

    let r = c
        .camera_as(None, true, "voice.v1, camera.v1")
        .await
        .status();
    assert_eq!(r, StatusCode::UNAUTHORIZED, "signed in only");
    let r = c.camera(&alice, true).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND, "not in a call");

    c.join(&alice, lounge).await;
    next_state(&mut bob_ws, c.s.alice).await;
    let r = c.camera(&alice_laptop, true).await;
    assert_eq!(
        r.status(),
        StatusCode::NOT_FOUND,
        "the seat is on alice's other device"
    );
    no_voice_frames(&mut bob_ws, "a refused camera reaches no one").await;
    c.camera(&alice, true).await;
    assert!(next_state(&mut bob_ws, c.s.alice).await.camera);
    let r = c.camera(&alice_laptop, false).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    no_voice_frames(&mut bob_ws, "only the device in the call turns it off").await;

    // Timed out: they may listen, not be heard or seen.
    c.join(&bob, lounge).await;
    assert_eq!(
        c.time_out(&moderator, c.s.ws_a, c.s.bob, 60).await,
        StatusCode::NO_CONTENT
    );
    let r = c.camera(&bob, true).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN, "timed out");
    assert_eq!(error_code(r).await, "forbidden");
    assert_eq!(c.camera(&bob, false).await.status(), StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_room_cap_refuses_one_more(pool: PgPool) {
    let config = Config {
        voice_max_cameras: 2,
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let (dave_id, dave) = c.joined("dave", c.s.ws_a, "member").await;
    let (_, erin) = c.joined("erin", c.s.ws_a, "member").await;
    let lounge = c.voice_channel(&alice, c.s.ws_a, "lounge").await;
    let den = c.voice_channel(&alice, c.s.ws_a, "den").await;
    let mut watcher = c.gateway_with(&bob, FEATURES).await;
    let _sockets = [
        c.gateway_with(&alice, FEATURES).await,
        c.gateway_with(&dave, FEATURES).await,
        c.gateway_with(&erin, FEATURES).await,
    ];
    for who in [&alice, &bob, &dave] {
        c.join(who, lounge).await;
    }
    c.join(&erin, den).await;

    for who in [&alice, &bob] {
        assert_eq!(c.camera(who, true).await.status(), StatusCode::NO_CONTENT);
    }
    let r = c.camera(&dave, true).await;
    assert_eq!(r.status(), StatusCode::CONFLICT, "a third camera in lounge");
    assert_eq!(error_code(r).await, "cameras_full");
    assert_eq!(
        c.camera(&alice, true).await.status(),
        StatusCode::NO_CONTENT,
        "a camera already on stays on at the cap"
    );
    assert_eq!(
        c.camera(&erin, true).await.status(),
        StatusCode::NO_CONTENT,
        "another room has its own cap"
    );

    c.camera(&alice, false).await;
    assert_eq!(
        c.camera(&dave, true).await.status(),
        StatusCode::NO_CONTENT,
        "room again once one is off"
    );
    let dave_on = next_matching(&mut watcher, "dave's camera", |f| match f {
        ServerFrame::VoiceJoined(s) if s.user_id == dave_id && s.camera => Some(()),
        _ => None,
    })
    .await;
    assert_eq!(dave_on, ());
    c.leave(&bob).await;
    assert_eq!(
        c.camera(&alice, true).await.status(),
        StatusCode::NO_CONTENT,
        "a camera that left with its seat frees its place"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_device_back_from_a_dropped_connection_starts_with_the_camera_off(pool: PgPool) {
    let config = Config {
        voice_grace: Duration::from_secs(5),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let lounge = c.voice_channel(&alice, c.s.ws_a, "lounge").await;
    let mut bob_ws = c.gateway_with(&bob, FEATURES).await;
    let alice_ws = c.gateway_with(&alice, FEATURES).await;
    c.join(&alice, lounge).await;
    next_state(&mut bob_ws, c.s.alice).await;
    c.camera(&alice, true).await;
    assert!(next_state(&mut bob_ws, c.s.alice).await.camera);

    drop(alice_ws);
    no_voice_frames(&mut bob_ws, "a blip isn't leaving").await;
    let mut again = c.gateway_with(&alice, FEATURES).await;
    let back = next_state(&mut bob_ws, c.s.alice).await;
    assert_eq!(
        (back.channel_id, back.camera),
        (lounge, false),
        "back, still seated, camera off until the app says again"
    );
    assert_eq!(snapshot(&mut again).await, vec![back]);
}

#[sqlx::test(migrations = "./migrations")]
async fn turning_a_camera_on_is_rate_limited_but_off_never_is(pool: PgPool) {
    let config = Config {
        voice_changes_per_user: (2, Duration::from_secs(60)),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let lounge = c.voice_channel(&alice, c.s.ws_a, "lounge").await;
    let _alice_ws = c.gateway_with(&alice, FEATURES).await;
    c.join(&alice, lounge).await;

    for _ in 0..2 {
        assert_eq!(
            c.camera(&alice, true).await.status(),
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            c.camera(&alice, false).await.status(),
            StatusCode::NO_CONTENT
        );
    }
    let r = c.camera(&alice, true).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        c.camera(&alice, false).await.status(),
        StatusCode::NO_CONTENT,
        "turning it off is never limited"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_that_doesnt_name_the_feature_finds_no_such_route(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let lounge = c.voice_channel(&alice, c.s.ws_a, "lounge").await;
    let _alice_ws = c.gateway_with(&alice, FEATURES).await;
    c.join(&alice, lounge).await;
    for on in [true, false] {
        let r = c.camera_as(Some(&alice), on, "voice.v1, share.v1").await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        assert_eq!(error_code(r).await, "unknown_endpoint");
    }
}
