//! The LiveKit adapter of the media port (ADR-0009). A pass becomes a LiveKit access
//! token (an HS256 JWT with a `video` grant), and rooms are managed through LiveKit's
//! Twirp `RoomService`, called with a short-lived admin token for the room concerned.
//! Not yet tried against a real LiveKit server: that is the media stack spike's job.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{KeyInit, Mac};
use serde_json::{Value, json};
use time::OffsetDateTime;
use yapp_protocol::http::MediaEngine;

use super::{BoxFuture, Credential, MediaBackend, Occupant, Pass};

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
        Ok(LiveKit { config, http })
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
        let claims = json!({
            "iss": self.config.api_key,
            "sub": who.identity,
            "nbf": pass.not_before.unix_timestamp(),
            "exp": pass.expires_at.unix_timestamp(),
            "video": {
                "room": who.room,
                "roomJoin": true,
                "canSubscribe": true,
                "canPublish": true,
                "canPublishData": false,
                "canPublishSources": ["microphone"],
            },
        });
        Credential {
            url: self.config.public_url.clone(),
            token: sign(&self.config.api_secret, &claims),
        }
    }

    fn occupants(&self) -> BoxFuture<'_, anyhow::Result<Vec<Occupant>>> {
        Box::pin(async move {
            let listed = self.call("ListRooms", None, &json!({})).await?;
            let mut everyone = Vec::new();
            for room in names(listed.as_ref(), "rooms", "name") {
                let body = json!({ "room": room });
                let present = self.call("ListParticipants", Some(&room), &body).await?;
                everyone.extend(
                    names(present.as_ref(), "participants", "identity")
                        .into_iter()
                        .map(|identity| Occupant {
                            room: room.clone(),
                            identity,
                        }),
                );
            }
            Ok(everyone)
        })
    }

    fn evict<'a>(&'a self, who: &'a Occupant) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            let body = json!({ "room": who.room, "identity": who.identity });
            self.call("RemoveParticipant", Some(&who.room), &body)
                .await?;
            Ok(())
        })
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
