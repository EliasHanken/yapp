//! The media service (M2a slice 2): passes into voice rooms, and taking people out of
//! them. The app server decides who may be in which room (a voice seat, see
//! [`crate::voice`]); the media server carries the audio. A pass is a short-lived token
//! for one room, the seat holder's identity and microphone audio only. When a seat ends,
//! for whatever reason, the media server is asked to remove that person from the room,
//! so a pass outliving the seat doesn't keep them in.
//!
//! The tokens and calls follow LiveKit's documented formats (an HS256 JWT with a `video`
//! grant; its Twirp `RoomService`), the direction in ADR-0009. Not yet tried against a
//! real LiveKit server: that is the media stack spike's job.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{KeyInit, Mac};
use serde_json::{Value, json};
use time::OffsetDateTime;
use tokio::sync::mpsc;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::MediaGrantDto;

use crate::app::AppState;
use crate::hub::Hub;

/// How long a pass lets you connect. The media server checks it only when connecting,
/// and removing someone doesn't void it, so it is kept just long enough to connect: a
/// pass left unused when the seat ends can't get anyone back in for long. Reconnecting
/// takes a fresh one.
pub const GRANT_TTL: Duration = Duration::from_secs(60);
/// How long the server's own pass for one call to the media server lasts.
const ADMIN_TTL: Duration = Duration::from_secs(60);
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
/// How often the media server's rooms are checked against the seats.
pub const RECONCILE_EVERY: Duration = Duration::from_secs(15);

/// The media server's shared secret: never printed.
#[derive(Clone)]
pub struct MediaSecret(String);

impl MediaSecret {
    pub fn new(secret: String) -> Self {
        MediaSecret(secret)
    }
}

impl fmt::Debug for MediaSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MediaSecret(<redacted>)")
    }
}

/// How to reach the media server.
#[derive(Debug, Clone)]
pub struct MediaConfig {
    /// Where clients connect, such as `wss://media.example.org`.
    pub public_url: String,
    /// Where this server calls it, such as `http://127.0.0.1:7880`.
    pub api_url: String,
    pub api_key: String,
    pub api_secret: MediaSecret,
}

/// The media service, when configured.
pub struct Media {
    config: MediaConfig,
    http: reqwest::Client,
}

impl fmt::Debug for Media {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Media")
            .field("config", &self.config)
            .finish()
    }
}

/// A voice channel's room name on the media server.
fn room_of(channel: ChannelId) -> String {
    channel.to_string()
}

impl Media {
    pub fn new(config: MediaConfig) -> anyhow::Result<Self> {
        let mut roots = rustls::RootCertStore::empty();
        for cert in rustls_native_certs::load_native_certs().certs {
            let _ = roots.add(cert);
        }
        let tls =
            rustls::ClientConfig::builder_with_provider(Arc::new(crate::tls::crypto_provider()))
                .with_safe_default_protocol_versions()?
                .with_root_certificates(roots)
                .with_no_client_auth();
        let http = reqwest::Client::builder()
            .tls_backend_preconfigured(tls)
            .timeout(CALL_TIMEOUT)
            .connect_timeout(CALL_TIMEOUT)
            // The admin token goes to the configured server only.
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Media { config, http })
    }

    /// A pass into `channel`'s room for `user`, valid from `now`.
    pub fn grant(&self, user: UserId, channel: ChannelId, now: OffsetDateTime) -> MediaGrantDto {
        let room = room_of(channel);
        let expires_at = now + GRANT_TTL;
        let claims = json!({
            "iss": self.config.api_key,
            "sub": user.to_string(),
            "nbf": now.unix_timestamp(),
            "exp": expires_at.unix_timestamp(),
            "video": {
                "room": room,
                "roomJoin": true,
                "canSubscribe": true,
                "canPublish": true,
                "canPublishData": false,
                "canPublishSources": ["microphone"],
            },
        });
        MediaGrantDto {
            url: self.config.public_url.clone(),
            room,
            token: sign(&self.config.api_secret, &claims),
            expires_at,
        }
    }

    /// Take `user` out of `channel`'s room. Someone not there is already out.
    pub async fn remove(&self, user: UserId, channel: ChannelId) -> anyhow::Result<()> {
        self.remove_identity(&room_of(channel), &user.to_string())
            .await
    }

    async fn remove_identity(&self, room: &str, identity: &str) -> anyhow::Result<()> {
        let body = json!({ "room": room, "identity": identity });
        self.call("RemoveParticipant", Some(room), &body).await?;
        Ok(())
    }

    /// Make the media server's rooms follow the seats: anyone in a room without a seat
    /// there is removed (a pass used after its seat ended, a removal that failed or was
    /// lost, a room that's no voice channel). Someone who just rejoined has their seat
    /// already, so they stay.
    pub async fn reconcile(&self, hub: &Hub) -> anyhow::Result<()> {
        let listed = self.call("ListRooms", None, &json!({})).await?;
        let rooms: Vec<String> = names(listed.as_ref(), "rooms", "name");
        for room in rooms {
            let channel = room.parse::<uuid::Uuid>().ok().map(ChannelId::from_uuid);
            let body = json!({ "room": room });
            let present = self.call("ListParticipants", Some(&room), &body).await?;
            for identity in names(present.as_ref(), "participants", "identity") {
                let user = identity.parse::<uuid::Uuid>().ok().map(UserId::from_uuid);
                let seated = match (user, channel) {
                    (Some(user), Some(channel)) => hub.voice_channel_of(user) == Some(channel),
                    _ => false,
                };
                if !seated {
                    self.remove_identity(&room, &identity).await?;
                }
            }
        }
        Ok(())
    }

    /// Call `method` of the media server's room service, as an admin of `room` (or able
    /// to list rooms, without one). `None` if what it names isn't there.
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
            s => anyhow::bail!("the media server answered {s} to {method}"),
        }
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
fn sign(secret: &MediaSecret, claims: &Value) -> String {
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

/// With a media service, take people out of a room whenever their seat there ends, and
/// check every room against the seats now and then, which also retries what failed.
pub fn spawn_revoker(state: AppState) {
    let Some(media) = state.media.clone() else {
        return;
    };
    let (tx, mut ended) = mpsc::unbounded_channel();
    state.hub.on_seat_end(tx);
    // Checking every room may take a while on a slow media server: it runs on its own,
    // so removals for seats that just ended never wait behind it.
    let (checker, check_media) = (state.clone(), media.clone());
    tokio::spawn(async move {
        let mut check = tokio::time::interval(checker.config.media_reconcile);
        check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = checker.shutdown.cancelled() => return,
                _ = check.tick() => {}
            }
            if let Err(e) = check_media.reconcile(&checker.hub).await {
                tracing::warn!(error = %e, "checking media rooms against seats failed");
            }
        }
    });
    tokio::spawn(async move {
        loop {
            let (user, channel) = tokio::select! {
                _ = state.shutdown.cancelled() => return,
                next = ended.recv() => match next {
                    Some(seat) => seat,
                    None => return,
                },
            };
            // Back in that room already (left and rejoined): they keep their place.
            if state.hub.voice_channel_of(user) == Some(channel) {
                continue;
            }
            if let Err(e) = media.remove(user, channel).await {
                tracing::warn!(error = %e, %user, %channel, "removing someone from a media room failed");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_never_prints() {
        let config = MediaConfig {
            public_url: "wss://m".into(),
            api_url: "http://m".into(),
            api_key: "k".into(),
            api_secret: MediaSecret::new("hunter2-secret".into()),
        };
        assert!(!format!("{config:?}").contains("hunter2"));
    }
}
