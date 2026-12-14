//! Media tokens and revocation (M2a slice 2). With a media service configured, taking a
//! voice seat hands out a short-lived pass into that channel's room only; ending the
//! seat for any reason (leaving, losing access) asks the media server to remove you.
//! The media server here is a fake that records what it is asked.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::http::HeaderMap;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::SinkExt;
use hmac::{KeyInit, Mac};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::Ctx;
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, WorkspaceId};
use yapp_protocol::gateway::{ClientFrame, Hello};
use yapp_protocol::http::{CreateChannelResponse, JoinVoiceResponse, MediaGrantDto};
use yapp_server::app::{Config, Media, MediaConfig, MediaSecret};

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

const KEY: &str = "test-key";
const SECRET: &str = "test-secret-that-is-long-enough-for-hs256";

/// What the fake media server was asked to do: (room, identity) removals, with the
/// bearer token each came with; and who it says is in which room.
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<(String, String, String)>>>, Rooms);

/// The fake media server's rooms: room name → identities connected.
type Rooms = Arc<Mutex<std::collections::HashMap<String, Vec<String>>>>;

impl Asked {
    fn removals(&self) -> Vec<(String, String)> {
        let asked = self.0.lock().unwrap();
        asked
            .iter()
            .map(|(r, i, _)| (r.clone(), i.clone()))
            .collect()
    }
}

async fn fake_media_server() -> (String, Asked) {
    let asked = Asked::default();
    let recorded = asked.clone();
    let (listed, in_room) = (asked.1.clone(), asked.1.clone());
    let app = axum::Router::new()
        .route(
            "/twirp/livekit.RoomService/ListRooms",
            axum::routing::post(move || {
                let rooms = listed.clone();
                async move {
                    let names: Vec<Value> = rooms
                        .lock()
                        .unwrap()
                        .keys()
                        .map(|n| json!({ "name": n }))
                        .collect();
                    Json(json!({ "rooms": names }))
                }
            }),
        )
        .route(
            "/twirp/livekit.RoomService/ListParticipants",
            axum::routing::post(move |Json(body): Json<Value>| {
                let rooms = in_room.clone();
                async move {
                    let room = body["room"].as_str().unwrap_or_default();
                    let people: Vec<Value> = rooms
                        .lock()
                        .unwrap()
                        .get(room)
                        .into_iter()
                        .flatten()
                        .map(|i| json!({ "identity": i }))
                        .collect();
                    Json(json!({ "participants": people }))
                }
            }),
        )
        .route(
            "/twirp/livekit.RoomService/RemoveParticipant",
            axum::routing::post(move |headers: HeaderMap, Json(body): Json<Value>| {
                let recorded = recorded.clone();
                async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default()
                        .to_owned();
                    let (room, identity) = (
                        body["room"].as_str().unwrap_or_default().to_owned(),
                        body["identity"].as_str().unwrap_or_default().to_owned(),
                    );
                    if let Some(people) = recorded.1.lock().unwrap().get_mut(&room) {
                        people.retain(|p| *p != identity);
                    }
                    recorded.0.lock().unwrap().push((room, identity, auth));
                    Json(json!({}))
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    (format!("http://{addr}"), asked)
}

fn media_config(api_url: &str) -> Config {
    Config {
        media: Some(Arc::new(
            Media::new(MediaConfig {
                public_url: "wss://media.example.test".into(),
                api_url: api_url.into(),
                api_key: KEY.into(),
                api_secret: MediaSecret::new(SECRET.into()),
            })
            .unwrap(),
        )),
        ..Config::default()
    }
}

/// The claims of an HS256 JWT signed with [`SECRET`]; panics if the signature is wrong.
fn verified_claims(token: &str) -> Value {
    let parts: Vec<&str> = token.split('.').collect();
    assert_eq!(parts.len(), 3, "a JWT");
    let header: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
    assert_eq!(header["alg"], "HS256");
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(SECRET.as_bytes()).unwrap();
    mac.update(format!("{}.{}", parts[0], parts[1]).as_bytes());
    mac.verify_slice(&URL_SAFE_NO_PAD.decode(parts[2]).unwrap())
        .expect("signed with the media secret");
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap()
}

/// Keep a gateway connection open (a voice seat needs one).
async fn connect(c: &Ctx, token: &str) -> Ws {
    let url = format!("ws://{}/v1/gateway", c.srv.addr);
    let mut ws = tokio_tungstenite::connect_async(url).await.unwrap().0;
    let hello = ClientFrame::Hello(Hello {
        protocol: 1,
        token: token.into(),
        features: vec!["voice.v1".into()],
        resume: Default::default(),
        revisions: Default::default(),
    });
    ws.send(Message::text(serde_json::to_string(&hello).unwrap()))
        .await
        .unwrap();
    // Registered once the server has answered.
    use futures_util::StreamExt as _;
    let _ready = ws.next().await;
    ws
}

impl Ctx {
    async fn voice_room(&self, token: &str, ws: WorkspaceId, kind: &str) -> ChannelId {
        let body = json!({"name": "room", "kind": kind, "medium": "voice"});
        let r = self
            .post_json(token, &format!("/v1/workspaces/{ws}/channels"), &body)
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<CreateChannelResponse>().await.unwrap().channel.id
    }

    async fn join(&self, token: &str, ch: ChannelId) -> JoinVoiceResponse {
        let r = self
            .http
            .put(self.url(&format!("/v1/channels/{ch}/voice")))
            .bearer_auth(token)
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn media_token(&self, token: &str) -> reqwest::Response {
        self.http
            .post(self.url("/v1/voice/media-token"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }
}

async fn eventually(mut check: impl FnMut() -> bool) -> bool {
    for _ in 0..100 {
        if check() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

#[sqlx::test(migrations = "./migrations")]
async fn a_seat_comes_with_a_pass_into_that_room_only(pool: PgPool) {
    let (api, _) = fake_media_server().await;
    let c = Ctx::with_config(pool, media_config(&api)).await;
    let alice = c.login("alice").await;
    let room = c.voice_room(&alice, c.s.ws_a, "public").await;
    assert_eq!(
        c.media_token(&alice).await.status(),
        StatusCode::NOT_FOUND,
        "no seat, no pass"
    );
    let _ws = connect(&c, &alice).await;

    let grant: MediaGrantDto = c.join(&alice, room).await.media.expect("a media pass");
    assert_eq!(grant.url, "wss://media.example.test");
    assert_eq!(grant.room, room.to_string());
    assert!(
        !format!("{grant:?}").contains(&grant.token),
        "never in debug output"
    );
    let claims = verified_claims(&grant.token);
    assert_eq!(claims["iss"], KEY);
    assert_eq!(claims["sub"], c.s.alice.to_string());
    let video = &claims["video"];
    assert_eq!(video["room"], room.to_string());
    assert_eq!(video["roomJoin"], true);
    assert_eq!(video["canSubscribe"], true);
    assert_eq!(video["canPublish"], true);
    assert_eq!(video["canPublishSources"], json!(["microphone"]));
    assert!(video.get("roomAdmin").is_none(), "no admin powers");
    let (nbf, exp) = (
        claims["nbf"].as_i64().unwrap(),
        claims["exp"].as_i64().unwrap(),
    );
    assert!(
        exp > nbf && exp - nbf <= 60,
        "only for connecting: once the seat ends, an unused pass must not get anyone back in"
    );
    assert_eq!(exp, grant.expires_at.unix_timestamp());

    let other_device = c.login("alice").await;
    assert_eq!(
        c.media_token(&other_device).await.status(),
        StatusCode::NOT_FOUND,
        "only the device holding the seat"
    );
    let r = c.media_token(&alice).await;
    assert_eq!(r.status(), StatusCode::OK);
    let fresh: MediaGrantDto = r.json().await.unwrap();
    assert_eq!(fresh.room, room.to_string(), "for the room you're in");
}

#[sqlx::test(migrations = "./migrations")]
async fn without_a_media_service_there_is_no_pass(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.login("alice").await;
    let room = c.voice_room(&alice, c.s.ws_a, "public").await;
    let _ws = connect(&c, &alice).await;
    assert!(c.join(&alice, room).await.media.is_none());
    assert_eq!(c.media_token(&alice).await.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn leaving_or_losing_access_removes_you_from_the_room(pool: PgPool) {
    let (api, asked) = fake_media_server().await;
    let c = Ctx::with_config(pool, media_config(&api)).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let room = c.voice_room(&alice, c.s.ws_a, "private").await;
    let add = c
        .http
        .put(c.url(&format!("/v1/channels/{room}/members/{}", c.s.bob)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(add.status().is_success());
    let (_a, _b) = (connect(&c, &alice).await, connect(&c, &bob).await);
    c.join(&alice, room).await;
    c.join(&bob, room).await;
    assert!(asked.removals().is_empty(), "joining removes no one");

    let left = c
        .http
        .delete(c.url("/v1/voice"))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(left.status().is_success());
    let alice_out = (room.to_string(), c.s.alice.to_string());
    assert!(eventually(|| asked.removals() == vec![alice_out.clone()]).await);

    let removed = c
        .http
        .delete(c.url(&format!("/v1/channels/{room}/members/{}", c.s.bob)))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert!(removed.status().is_success());
    let bob_out = (room.to_string(), c.s.bob.to_string());
    assert!(eventually(|| asked.removals() == vec![alice_out.clone(), bob_out.clone()]).await);

    // The media server is asked with an admin pass for that room, signed with the secret.
    let auth = asked.0.lock().unwrap()[1].2.clone();
    let claims = verified_claims(auth.strip_prefix("Bearer ").unwrap());
    assert_eq!(claims["video"]["roomAdmin"], true);
    assert_eq!(claims["video"]["room"], room.to_string());
}

#[sqlx::test(migrations = "./migrations")]
async fn anyone_in_a_room_without_a_seat_there_is_removed(pool: PgPool) {
    let (api, asked) = fake_media_server().await;
    let config = Config {
        media_reconcile: Duration::from_millis(100),
        ..media_config(&api)
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let room = c.voice_room(&alice, c.s.ws_a, "public").await;
    let _ws = connect(&c, &alice).await;
    c.join(&alice, room).await;
    // Alice is seated; bob got in with a pass from an earlier seat (or a removal was
    // lost), and someone else is in a room for no channel at all.
    let stranger = "not-a-user".to_owned();
    asked.1.lock().unwrap().insert(
        room.to_string(),
        vec![c.s.alice.to_string(), c.s.bob.to_string()],
    );
    asked
        .1
        .lock()
        .unwrap()
        .insert("not-a-channel".into(), vec![stranger.clone()]);

    let out = |room: &str, who: &str| (room.to_owned(), who.to_owned());
    assert!(
        eventually(|| {
            let removed = asked.removals();
            removed.contains(&out(&room.to_string(), &c.s.bob.to_string()))
                && removed.contains(&out("not-a-channel", &stranger))
        })
        .await,
        "removed: {:?}",
        asked.removals()
    );
    assert!(
        !asked
            .removals()
            .contains(&out(&room.to_string(), &c.s.alice.to_string())),
        "the seated stay"
    );
}
