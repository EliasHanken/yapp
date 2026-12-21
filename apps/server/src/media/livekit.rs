//! The LiveKit adapter of the media port (ADR-0009). A pass becomes a LiveKit access
//! token (an HS256 JWT with a `video` grant), and rooms are managed through LiveKit's
//! Twirp `RoomService`, called with a short-lived admin token for the room concerned.
//! Tried against a real LiveKit 1.14 in the media stack spike
//! (docs/research/livekit-spike.md). LiveKit must run with `token_revocation` on: taking
//! someone out also voids the tokens they hold, which [`LiveKit::revokes_tokens`] checks.

use std::fmt;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{KeyInit, Mac};
use serde_json::{Value, json};
use time::OffsetDateTime;
use yapp_protocol::http::MediaEngine;
use yapp_protocol::share::MediaSource;

use super::{BoxFuture, Credential, MediaBackend, Occupant, Pass, Present};

/// How long the server's own token for one call to LiveKit lasts.
const ADMIN_TTL: Duration = Duration::from_secs(60);
const CALL_TIMEOUT: Duration = Duration::from_secs(10);

/// LiveKit's API secret: never printed.
#[derive(Clone)]
pub struct ApiSecret(String);

impl ApiSecret {
    pub fn new(secret: String) -> Self {
        ApiSecret(secret)
    }
}

impl fmt::Debug for ApiSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiSecret(<redacted>)")
    }
}

/// How to reach a LiveKit server.
#[derive(Debug, Clone)]
pub struct LiveKitConfig {
    /// Where clients connect, such as `wss://media.example.org`.
    pub public_url: String,
    /// Where this server calls it, such as `http://127.0.0.1:7880`.
    pub api_url: String,
    pub api_key: String,
    pub api_secret: ApiSecret,
}

/// A LiveKit server, as a [`MediaBackend`].
pub struct LiveKit {
    config: LiveKitConfig,
    http: reqwest::Client,
}

impl fmt::Debug for LiveKit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveKit")
            .field("config", &self.config)
            .finish()
    }
}

impl LiveKit {
    pub fn new(config: LiveKitConfig) -> anyhow::Result<Self> {
        // The admin token goes to the configured server only.
        let http = crate::tls::service_client(CALL_TIMEOUT)?;
        Ok(LiveKit { config, http })
    }

    /// Whether this LiveKit voids a removed person's tokens (`token_revocation` on).
    /// Without it, someone taken out could rejoin with a token they still hold. Asked by
    /// taking out someone who isn't there: LiveKit answers 404 when it ignores the
    /// revocation, 200 when it records it.
    pub async fn revokes_tokens(&self) -> anyhow::Result<bool> {
        let nobody = Occupant {
            room: "yapp-revocation-check".into(),
            identity: "yapp-revocation-check".into(),
        };
        Ok(self.remove(&nobody).await?.is_some())
    }

    /// The tracks published in `room` now, as each publisher's identity and the track's
    /// source by LiveKit's name for it (such as "MICROPHONE" or "SCREEN_SHARE"). For
    /// tests that check what a call leaves behind.
    #[cfg(feature = "testing")]
    pub async fn published(&self, room: &str) -> anyhow::Result<Vec<(String, String)>> {
        let body = json!({ "room": room });
        let present = self.call("ListParticipants", Some(room), &body).await?;
        let participants = present
            .as_ref()
            .and_then(|p| p["participants"].as_array())
            .into_iter()
            .flatten();
        let mut tracks = Vec::new();
        for person in participants {
            let identity = person["identity"].as_str().unwrap_or_default();
            for track in person["tracks"].as_array().into_iter().flatten() {
                // Protobuf's JSON leaves out a field at its default: source 0, UNKNOWN.
                let source = track["source"].as_str().unwrap_or("UNKNOWN");
                tracks.push((identity.to_owned(), source.to_owned()));
            }
        }
        Ok(tracks)
    }

    /// Take `who` out of their room and void the tokens they hold as of now, so neither
    /// our pass nor the token LiveKit refreshed for them gets them back in. `None` if
    /// they weren't there.
    async fn remove(&self, who: &Occupant) -> anyhow::Result<Option<Value>> {
        let body = json!({
            "room": who.room,
            "identity": who.identity,
            "revokeTokenTs": OffsetDateTime::now_utc().unix_timestamp(),
        });
        self.call("RemoveParticipant", Some(&who.room), &body).await
    }

    /// Call `method` of LiveKit's room service, as an admin of `room` (or able to list
    /// rooms, without one). `None` if what it names isn't there.
    async fn call(
        &self,
        method: &str,
        room: Option<&str>,
        body: &Value,
    ) -> anyhow::Result<Option<Value>> {
        let now = OffsetDateTime::now_utc();
        let grant = match room {
            Some(room) => json!({ "room": room, "roomAdmin": true }),
            None => json!({ "roomList": true }),
        };
        let admin = json!({
            "iss": self.config.api_key,
            "nbf": now.unix_timestamp(),
            "exp": (now + ADMIN_TTL).unix_timestamp(),
            "video": grant,
        });
        let url = format!(
            "{}/twirp/livekit.RoomService/{method}",
            self.config.api_url.trim_end_matches('/')
        );
        let resp = self
            .http
            .post(url)
            .bearer_auth(sign(&self.config.api_secret, &admin))
            .json(body)
            .send()
            .await?;
        match resp.status() {
            s if s.is_success() => Ok(Some(resp.json().await?)),
            reqwest::StatusCode::NOT_FOUND => Ok(None),
            s => anyhow::bail!("LiveKit answered {s} to {method}"),
        }
    }
}

impl MediaBackend for LiveKit {
    fn engine(&self) -> MediaEngine {
        MediaEngine::LiveKit
    }

    fn admit(&self, pass: &Pass) -> Credential {
        let who = Occupant::of(pass.user, pass.channel);
        let sources: Vec<&str> = pass
            .sources
            .iter()
            .filter_map(|s| track_source(*s))
            .collect();
        let claims = json!({
            "iss": self.config.api_key,
            "sub": who.identity,
            "nbf": pass.not_before.unix_timestamp(),
            "exp": pass.expires_at.unix_timestamp(),
            "video": {
                "room": who.room,
                "roomJoin": true,
                "canSubscribe": true,
                "canPublish": !sources.is_empty(),
                "canPublishData": false,
                "canPublishSources": sources,
            },
        });
        Credential {
            url: self.config.public_url.clone(),
            token: sign(&self.config.api_secret, &claims),
        }
    }

    fn occupants(&self) -> BoxFuture<'_, anyhow::Result<Vec<Present>>> {
        Box::pin(async move {
            let listed = self.call("ListRooms", None, &json!({})).await?;
            let mut everyone = Vec::new();
            for room in names(listed.as_ref(), "rooms", "name") {
                let body = json!({ "room": room });
                let present = self.call("ListParticipants", Some(&room), &body).await?;
                let participants = present
                    .as_ref()
                    .and_then(|p| p["participants"].as_array())
                    .into_iter()
                    .flatten();
                everyone.extend(participants.filter_map(|person| {
                    let identity = person["identity"].as_str()?.to_owned();
                    let camera = person["tracks"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|track| track["source"].as_str() == Some("CAMERA"));
                    Some(Present {
                        who: Occupant {
                            room: room.clone(),
                            identity,
                        },
                        camera,
                    })
                }));
            }
            Ok(everyone)
        })
    }

    fn evict<'a>(&'a self, who: &'a Occupant) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            self.remove(who).await?;
            Ok(())
        })
    }
}

/// LiveKit's name for `source` in a token's `canPublishSources`, if it has one.
fn track_source(source: MediaSource) -> Option<&'static str> {
    match source {
        MediaSource::Microphone => Some("microphone"),
        MediaSource::ScreenShare => Some("screen_share"),
        MediaSource::ScreenShareAudio => Some("screen_share_audio"),
        MediaSource::Camera => Some("camera"),
        MediaSource::Unknown => None,
    }
}

/// The `field` of each item in `reply[list]`.
fn names(reply: Option<&Value>, list: &str, field: &str) -> Vec<String> {
    reply
        .and_then(|r| r[list].as_array())
        .into_iter()
        .flatten()
        .filter_map(|item| item[field].as_str().map(str::to_owned))
        .collect()
}

/// `claims` as an HS256 JWT signed with `secret`.
fn sign(secret: &ApiSecret, claims: &Value) -> String {
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"HS256","typ":"JWT"}"#);
    let body = URL_SAFE_NO_PAD.encode(claims.to_string());
    let signed = format!("{header}.{body}");
    // HMAC takes a key of any length.
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret.0.as_bytes())
        .unwrap_or_else(|_| unreachable!("HMAC accepts any key length"));
    mac.update(signed.as_bytes());
    let signature = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    format!("{signed}.{signature}")
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::{Arc, Mutex};

    use axum::Json;
    use axum::http::StatusCode;
    use axum::routing::post;

    /// A LiveKit room service that answers `RemoveParticipant` with `status` and keeps
    /// the bodies it was sent.
    async fn fake_livekit(status: StatusCode) -> (LiveKit, Arc<Mutex<Vec<Value>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let app = axum::Router::new().route(
            "/twirp/livekit.RoomService/RemoveParticipant",
            post(move |Json(body): Json<Value>| {
                let log = log.clone();
                async move {
                    log.lock().unwrap_or_else(|e| e.into_inner()).push(body);
                    (status, Json(json!({})))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await });
        let config = LiveKitConfig {
            public_url: "ws://unused".into(),
            api_url: format!("http://{addr}"),
            api_key: "key".into(),
            api_secret: ApiSecret::new("secret".into()),
        };
        (LiveKit::new(config).unwrap(), seen)
    }

    #[tokio::test]
    async fn taking_someone_out_also_voids_the_tokens_they_hold() {
        let (livekit, seen) = fake_livekit(StatusCode::OK).await;
        let who = Occupant {
            room: "room".into(),
            identity: "someone".into(),
        };
        let before = OffsetDateTime::now_utc().unix_timestamp();
        livekit.evict(&who).await.unwrap();
        let after = OffsetDateTime::now_utc().unix_timestamp();
        let body = seen.lock().unwrap()[0].clone();
        assert_eq!(body["room"], "room");
        assert_eq!(body["identity"], "someone");
        let revoked = body["revokeTokenTs"]
            .as_i64()
            .expect("revokeTokenTs is sent");
        assert!((before..=after).contains(&revoked), "revoked as of now");
    }

    #[tokio::test]
    async fn a_livekit_that_doesnt_revoke_tokens_is_found_out() {
        let (revoking, _) = fake_livekit(StatusCode::OK).await;
        assert!(revoking.revokes_tokens().await.unwrap());
        // With token_revocation off, LiveKit answers 404 for someone who isn't there.
        let (not_revoking, _) = fake_livekit(StatusCode::NOT_FOUND).await;
        assert!(!not_revoking.revokes_tokens().await.unwrap());
    }

    #[test]
    fn a_secret_never_prints() {
        let config = LiveKitConfig {
            public_url: "wss://m".into(),
            api_url: "http://m".into(),
            api_key: "k".into(),
            api_secret: ApiSecret::new("hunter2-secret".into()),
        };
        assert!(!format!("{config:?}").contains("hunter2"));
    }
}
