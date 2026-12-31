//! The LiveKit adapter of the media port: passes are LiveKit access tokens (HS256 JWTs
//! with a `video` grant) and rooms are managed through its Twirp `RoomService`, called
//! with a short admin token. The media server here is a fake that records what it is
//! asked. The rules (who gets a pass, when people are taken out) are tested in
//! `media.rs`, against any backend.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::http::{HeaderMap, StatusCode};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{KeyInit, Mac};
use serde_json::{Value, json};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::MediaEngine;
use yapp_protocol::share::MediaSource;
use yapp_server::media::livekit::{ApiSecret, LiveKit, LiveKitConfig};
use yapp_server::media::{
    Connection, MaySend, MediaBackend, Occupant, Pass, Present, SPEAKS, SpeakerPass,
};

const KEY: &str = "test-key";
const SECRET: &str = "test-secret-that-is-long-enough-for-hs256";

/// The fake LiveKit's rooms (room → identities connected), who of them publishes a
/// camera, their further tracks, what it lets people do where that's told, each change of it, and each removal
/// it was asked for: (room, identity, bearer token).
#[derive(Clone, Default)]
struct Fake {
    rooms: Arc<Mutex<HashMap<String, Vec<String>>>>,
    cameras: Arc<Mutex<Vec<String>>>,
    tracks: Arc<Mutex<HashMap<String, Vec<Value>>>>,
    permissions: Arc<Mutex<HashMap<String, Value>>>,
    updates: Arc<Mutex<Vec<(Value, String)>>>,
    removals: Arc<Mutex<Vec<(String, String, String)>>>,
}

async fn fake_livekit() -> (String, Fake) {
    let fake = Fake::default();
    let (listed, in_room, removing) = (fake.clone(), fake.clone(), fake.clone());
    let updating = fake.clone();
    let app = axum::Router::new()
        .route(
            "/twirp/livekit.RoomService/ListRooms",
            axum::routing::post(move || {
                let fake = listed.clone();
                async move {
                    let rooms = fake.rooms.lock().unwrap();
                    let names: Vec<Value> = rooms.keys().map(|n| json!({ "name": n })).collect();
                    Json(json!({ "rooms": names }))
                }
            }),
        )
        .route(
            "/twirp/livekit.RoomService/ListParticipants",
            axum::routing::post(move |Json(body): Json<Value>| {
                let fake = in_room.clone();
                async move {
                    let room = body["room"].as_str().unwrap_or_default();
                    let rooms = fake.rooms.lock().unwrap();
                    let cameras = fake.cameras.lock().unwrap();
                    let people: Vec<Value> = rooms
                        .get(room)
                        .into_iter()
                        .flatten()
                        .map(|i| {
                            // Protobuf's JSON leaves a field at its default out: type AUDIO.
                            let mut tracks = vec![json!({ "source": "MICROPHONE" })];
                            if cameras.contains(i) {
                                tracks.push(json!({ "type": "VIDEO", "source": "CAMERA" }));
                            }
                            let more = fake.tracks.lock().unwrap().get(i).cloned();
                            tracks.extend(more.unwrap_or_default());
                            let mut person = json!({ "sid": format!("PA_{i}"), "identity": i, "tracks": tracks });
                            if let Some(may) = fake.permissions.lock().unwrap().get(i) {
                                person["permission"] = may.clone();
                            }
                            person
                        })
                        .collect();
                    Json(json!({ "participants": people }))
                }
            }),
        )
        .route(
            "/twirp/livekit.RoomService/UpdateParticipant",
            axum::routing::post(move |headers: HeaderMap, Json(body): Json<Value>| {
                let fake = updating.clone();
                async move {
                    let auth = headers["authorization"].to_str().unwrap().to_owned();
                    let rooms = fake.rooms.lock().unwrap();
                    let there = body["room"].as_str().and_then(|r| rooms.get(r));
                    let identity = body["identity"].as_str().unwrap_or_default();
                    let is_there = there.is_some_and(|p| p.iter().any(|i| i == identity));
                    fake.updates.lock().unwrap().push((body.clone(), auth));
                    match is_there {
                        true => (StatusCode::OK, Json(json!({ "sid": format!("PA_{identity}") }))),
                        false => (StatusCode::NOT_FOUND, Json(json!({ "code": "not_found" }))),
                    }
                }
            }),
        )
        .route(
            "/twirp/livekit.RoomService/RemoveParticipant",
            axum::routing::post(move |headers: HeaderMap, Json(body): Json<Value>| {
                let fake = removing.clone();
                async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default()
                        .to_owned();
                    let room = body["room"].as_str().unwrap_or_default().to_owned();
                    let identity = body["identity"].as_str().unwrap_or_default().to_owned();
                    let mut rooms = fake.rooms.lock().unwrap();
                    let people = rooms.entry(room.clone()).or_default();
                    let was_there = people.contains(&identity);
                    people.retain(|p| *p != identity);
                    fake.removals.lock().unwrap().push((room, identity, auth));
                    if was_there {
                        (StatusCode::OK, Json(json!({})))
                    } else {
                        // What LiveKit answers for someone not in the room.
                        (StatusCode::NOT_FOUND, Json(json!({ "code": "not_found" })))
                    }
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    (format!("http://{addr}"), fake)
}

fn livekit(api_url: &str) -> LiveKit {
    LiveKit::new(LiveKitConfig {
        public_url: "wss://media.example.test".into(),
        api_url: api_url.into(),
        api_key: KEY.into(),
        api_secret: ApiSecret::new(SECRET.into()),
    })
    .unwrap()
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
        .expect("signed with the API secret");
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap()
}

fn pass(sources: Vec<MediaSource>) -> Pass {
    let now = OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap();
    Pass {
        user: UserId::new(),
        channel: ChannelId::new(),
        not_before: now,
        expires_at: now + time::Duration::seconds(60),
        sources,
    }
}

#[tokio::test]
async fn a_pass_is_a_signed_token_for_one_room_and_the_microphone() {
    let lk = livekit("http://127.0.0.1:9");
    assert_eq!(lk.engine(), MediaEngine::LiveKit);
    let pass = pass(vec![MediaSource::Microphone]);
    let now = pass.not_before;

    let cred = lk.admit(&pass);
    assert_eq!(cred.url, "wss://media.example.test");
    assert!(
        !format!("{cred:?}").contains(&cred.token),
        "never in debug output"
    );
    let claims = verified_claims(&cred.token);
    assert_eq!(claims["iss"], KEY);
    assert_eq!(claims["sub"], pass.user.to_string());
    assert_eq!(claims["nbf"], now.unix_timestamp());
    assert_eq!(claims["exp"], pass.expires_at.unix_timestamp());
    let video = &claims["video"];
    assert_eq!(video["room"], Occupant::of(pass.user, pass.channel).room);
    assert_eq!(video["roomJoin"], true);
    assert_eq!(video["canSubscribe"], true);
    assert_eq!(video["canPublish"], true);
    assert_eq!(
        video["canPublishSources"],
        json!(["microphone"]),
        "without sharing in the pass, LiveKit refuses a screen share"
    );
    assert!(video.get("roomAdmin").is_none(), "no admin powers");
}

#[tokio::test]
async fn a_pass_with_sharing_also_publishes_a_screen_and_its_sound() {
    let lk = livekit("http://127.0.0.1:9");
    let pass = pass(vec![
        MediaSource::Microphone,
        MediaSource::ScreenShare,
        MediaSource::ScreenShareAudio,
        MediaSource::SecondScreen,
    ]);
    let claims = verified_claims(&lk.admit(&pass).token);
    let video = &claims["video"];
    assert_eq!(video["canPublish"], true);
    assert_eq!(
        video["canPublishSources"],
        json!([
            "microphone",
            "screen_share",
            "screen_share_audio",
            "unknown"
        ]),
        "a second screen names no source"
    );
}

#[tokio::test]
async fn a_pass_that_sends_nothing_publishes_nothing() {
    let lk = livekit("http://127.0.0.1:9");
    let claims = verified_claims(&lk.admit(&pass(Vec::new())).token);
    assert_eq!(claims["video"]["canPublish"], false);
    assert_eq!(claims["video"]["canPublishSources"], json!([]));
    let unknown = pass(vec![MediaSource::Unknown]);
    let claims = verified_claims(&lk.admit(&unknown).token);
    assert_eq!(
        claims["video"]["canPublish"], false,
        "a source LiveKit has no name for grants nothing"
    );
}

#[tokio::test]
async fn a_pass_grants_its_own_room_and_nothing_wider() {
    let lk = livekit("http://127.0.0.1:9");
    let pass = pass(vec![MediaSource::Microphone, MediaSource::ScreenShare]);
    let claims = verified_claims(&lk.admit(&pass).token);
    let video = claims["video"].as_object().unwrap();
    assert_eq!(
        video["room"],
        pass.channel.to_string(),
        "this channel's room"
    );
    let mut granted: Vec<&str> = video.keys().map(String::as_str).collect();
    granted.sort_unstable();
    assert_eq!(
        granted,
        [
            "canPublish",
            "canPublishData",
            "canPublishSources",
            "canSubscribe",
            "room",
            "roomJoin"
        ],
        "no admin, listing, creating, recording or other rooms"
    );
}

/// T189: every grant is written out, as LiveKit allows what a token leaves out.
#[tokio::test]
async fn a_bots_pass_sends_one_sound_and_receives_nothing() {
    let lk = livekit("http://127.0.0.1:9");
    let now = OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap();
    let pass = SpeakerPass {
        bot: UserId::new(),
        room: ChannelId::new(),
        not_before: now,
        expires_at: now + time::Duration::minutes(1),
    };
    let claims = verified_claims(&lk.admit_speaker(&pass).token);
    let expected = json!({
        "iss": KEY,
        "sub": pass.bot.to_string(),
        "nbf": 1_800_000_000,
        "exp": 1_800_000_060,
        "video": {
            "room": pass.room.to_string(),
            "roomJoin": true,
            "canSubscribe": false,
            "canPublish": true,
            "canPublishData": false,
            "canUpdateOwnMetadata": false,
            "canPublishSources": ["screen_share_audio"],
        },
    });
    assert_eq!(claims, expected);
}

#[tokio::test]
async fn who_may_receive_nothing_is_read_apart_from_those_who_hear() {
    let (api, fake) = fake_livekit().await;
    let there = ("r1".to_owned(), vec!["bot".to_owned()]);
    fake.rooms.lock().unwrap().extend([there]);
    let sends = |sources: &[MediaSource], data| {
        let sources = sources.to_vec();
        Some(MaySend { sources, data })
    };
    let cases = [
        // By its pass. LiveKit leaves out what's false.
        (
            json!({ "can_publish": true, "can_publish_sources": ["SCREEN_SHARE_AUDIO"] }),
            None,
            sends(&[SPEAKS], false),
        ),
        (
            json!({ "can_publish": true, "can_publish_data": true,
                    "can_publish_sources": ["SCREEN_SHARE_AUDIO"] }),
            None,
            sends(&[SPEAKS], true),
        ),
        (
            json!({ "can_subscribe": true, "can_publish": true,
                    "can_publish_sources": ["SCREEN_SHARE_AUDIO"] }),
            sends(&[SPEAKS], false),
            None,
        ),
    ];
    for (permission, may_send, only_sends) in cases {
        let told = [("bot".to_owned(), permission.clone())];
        fake.permissions.lock().unwrap().extend(told);
        let seen = livekit(&api).occupants().await.unwrap();
        assert_eq!(seen[0].may_send, may_send, "{permission}");
        assert_eq!(seen[0].only_sends, only_sends, "{permission}");
    }
}

#[tokio::test]
async fn occupants_are_everyone_in_every_room_with_their_cameras() {
    let (api, fake) = fake_livekit().await;
    fake.rooms.lock().unwrap().extend([
        ("r1".to_owned(), vec!["a".to_owned(), "b".to_owned()]),
        ("r2".to_owned(), vec!["c".to_owned()]),
    ]);
    fake.cameras.lock().unwrap().push("b".to_owned());
    let mut seen = livekit(&api).occupants().await.unwrap();
    seen.sort_by(|x, y| (&x.who.room, &x.who.identity).cmp(&(&y.who.room, &y.who.identity)));
    let who = |room: &str, identity: &str, camera| Present {
        who: Occupant {
            room: room.into(),
            identity: identity.into(),
        },
        connection: Connection(format!("PA_{identity}")),
        may_send: None,
        only_sends: None,
        sends: match camera {
            true => vec![MediaSource::Microphone, MediaSource::Camera],
            false => vec![MediaSource::Microphone],
        },
    };
    assert_eq!(
        seen,
        vec![
            who("r1", "a", false),
            who("r1", "b", true),
            who("r2", "c", false)
        ]
    );
}

#[tokio::test]
async fn a_track_that_isnt_what_its_source_says_is_none_of_ours() {
    use MediaSource::{Camera, Microphone, ScreenShare, ScreenShareAudio, SecondScreen, Unknown};
    let (api, fake) = fake_livekit().await;
    let there = ("r1".to_owned(), vec!["a".to_owned()]);
    fake.rooms.lock().unwrap().extend([there]);
    let cases = [
        (json!({ "source": "MICROPHONE" }), Microphone),
        (json!({ "source": "SCREEN_SHARE_AUDIO" }), ScreenShareAudio),
        (
            json!({ "type": "VIDEO", "source": "SCREEN_SHARE" }),
            ScreenShare,
        ),
        (json!({ "type": "VIDEO", "source": "CAMERA" }), Camera),
        (json!({ "source": "CAMERA" }), Unknown),
        (json!({ "source": "SCREEN_SHARE" }), Unknown),
        (json!({ "type": "VIDEO", "source": "MICROPHONE" }), Unknown),
        (
            json!({ "type": "VIDEO", "source": "SCREEN_SHARE_AUDIO" }),
            Unknown,
        ),
        (json!({ "source": "SOMETHING_NEW" }), Unknown),
        (json!({}), Unknown),
        (json!({ "type": "VIDEO" }), SecondScreen),
    ];
    for (track, expected) in cases {
        let its = ("a".to_owned(), vec![track.clone()]);
        fake.tracks.lock().unwrap().extend([its]);
        let seen = livekit(&api).occupants().await.unwrap();
        assert_eq!(seen[0].sends, [Microphone, expected], "{track}");
    }
}

#[tokio::test]
async fn what_someone_may_publish_is_read_as_livekit_writes_it() {
    use MediaSource::{Camera, Microphone, ScreenShare, ScreenShareAudio, SecondScreen};
    let (api, fake) = fake_livekit().await;
    let cases = [
        // A list says which; no list means everything, and a field left out is false.
        (
            json!({ "can_subscribe": true, "can_publish": true,
                    "can_publish_sources": ["MICROPHONE", "SCREEN_SHARE", "SOMETHING_NEW"] }),
            Some(vec![Microphone, ScreenShare]),
        ),
        (
            json!({ "can_subscribe": true, "can_publish": true, "can_publish_sources": [] }),
            Some(vec![
                Microphone,
                ScreenShare,
                ScreenShareAudio,
                Camera,
                SecondScreen,
            ]),
        ),
        (json!({ "can_subscribe": true }), Some(vec![])),
        // Not as we know it: no guess, or everyone would be put right for nothing.
        (json!({ "canSubscribe": true, "canPublish": true }), None),
        (json!({}), None),
    ];
    for (permission, expected) in cases {
        let one = [("r1".to_owned(), vec!["a".to_owned()])];
        fake.rooms.lock().unwrap().extend(one);
        let told = [("a".to_owned(), permission.clone())];
        fake.permissions.lock().unwrap().extend(told);
        let seen = livekit(&api).occupants().await.unwrap();
        let may = seen[0].may_send.clone();
        assert!(!may.as_ref().is_some_and(|m| m.data), "{permission}");
        let sorted = |sources: Option<Vec<MediaSource>>| {
            sources.map(|s| {
                s.iter()
                    .map(|s| format!("{s:?}"))
                    .collect::<std::collections::BTreeSet<_>>()
            })
        };
        assert_eq!(
            sorted(may.map(|m| m.sources)),
            sorted(expected),
            "{permission}"
        );
    }
}

#[tokio::test]
async fn restricting_replaces_what_someone_may_publish_and_keeps_them_listening() {
    let (api, fake) = fake_livekit().await;
    let there = ("r1".to_owned(), vec!["a".to_owned()]);
    fake.rooms.lock().unwrap().extend([there]);
    let lk = livekit(&api);
    let occupant = |identity: &str| Occupant {
        room: "r1".into(),
        identity: identity.into(),
    };
    let share = MaySend {
        sources: vec![MediaSource::ScreenShare, MediaSource::ScreenShareAudio],
        data: false,
    };
    let nothing = MaySend::default();
    let there = Some(Connection("PA_a".into()));
    assert_eq!(lk.restrict(&occupant("a"), &share).await.unwrap(), there);
    assert_eq!(lk.restrict(&occupant("a"), &nothing).await.unwrap(), there);
    assert_eq!(
        lk.restrict(&occupant("gone"), &nothing).await.unwrap(),
        None
    );

    let updates = fake.updates.lock().unwrap();
    let permission = |i: usize| updates[i].0["permission"].clone();
    let expected = json!({
        "canSubscribe": true,
        "canPublish": true,
        "canPublishData": false,
        "canPublishSources": ["SCREEN_SHARE", "SCREEN_SHARE_AUDIO"],
    });
    assert_eq!(permission(0), expected);
    // LiveKit reads an empty list as everything, so nothing takes both.
    assert_eq!(permission(1)["canPublish"], false);
    assert_eq!(permission(1)["canPublishSources"], json!([]));
    assert_eq!(permission(1)["canSubscribe"], true);
    let claims = verified_claims(updates[0].1.strip_prefix("Bearer ").unwrap());
    assert_eq!(claims["video"]["roomAdmin"], true);
    assert_eq!(claims["video"]["room"], "r1", "of that room only");
}

/// The set LiveKit is sent replaces everything it held: what it left out would go off.
#[tokio::test]
async fn letting_someone_send_data_says_all_the_rest_too() {
    let (api, fake) = fake_livekit().await;
    let there = ("r1".to_owned(), vec!["a".to_owned()]);
    fake.rooms.lock().unwrap().extend([there]);
    let lk = livekit(&api);
    let a = Occupant {
        room: "r1".into(),
        identity: "a".into(),
    };
    let sharing = MaySend {
        sources: vec![MediaSource::Microphone, MediaSource::Camera],
        data: true,
    };
    lk.restrict(&a, &sharing).await.unwrap();
    let expected = json!({
        "canSubscribe": true,
        "canPublish": true,
        "canPublishData": true,
        "canPublishSources": ["MICROPHONE", "CAMERA"],
    });
    assert_eq!(fake.updates.lock().unwrap()[0].0["permission"], expected);

    // As it says so itself (tried on 1.14).
    let told = json!({ "can_subscribe": true, "can_publish": true, "can_publish_data": true,
                       "can_publish_sources": ["MICROPHONE", "CAMERA"] });
    fake.permissions
        .lock()
        .unwrap()
        .insert("a".to_owned(), told);
    let seen = lk.occupants().await.unwrap();
    assert_eq!(seen[0].may_send.as_ref(), Some(&sharing));
    let pass = pass(vec![MediaSource::Microphone]);
    let claims = verified_claims(&lk.admit(&pass).token);
    assert_eq!(claims["video"]["canPublishData"], false, "never in a pass");
}

#[tokio::test]
async fn evicting_asks_the_room_service_as_admin_of_that_room() {
    let (api, fake) = fake_livekit().await;
    fake.rooms
        .lock()
        .unwrap()
        .insert("r1".into(), vec!["a".into()]);
    let lk = livekit(&api);
    let a = Occupant {
        room: "r1".into(),
        identity: "a".into(),
    };

    lk.evict(&a).await.unwrap();
    lk.evict(&a)
        .await
        .expect("someone already out is not an error");

    let removals = fake.removals.lock().unwrap().clone();
    // Each asks once more if it took into the next second.
    assert!((2..=4).contains(&removals.len()), "{}", removals.len());
    for (room, identity, _) in &removals {
        assert_eq!((room.as_str(), identity.as_str()), ("r1", "a"));
    }
    let claims = verified_claims(removals[0].2.strip_prefix("Bearer ").unwrap());
    assert_eq!(claims["iss"], KEY);
    assert_eq!(claims["video"]["roomAdmin"], true);
    assert_eq!(claims["video"]["room"], "r1");
    let lasts = claims["exp"].as_i64().unwrap() - claims["nbf"].as_i64().unwrap();
    assert!(lasts > 0 && lasts <= 60, "a short admin token");
}
