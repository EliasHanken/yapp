//! Passes like our server's (`media/livekit.rs` `admit`), its room service, and people.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{KeyInit, Mac};
use livekit::{DataPacket, Room, RoomEvent, RoomOptions};
use serde_json::{Value, json};

pub const URL: &str = "ws://127.0.0.1:17893";
const API: &str = "http://127.0.0.1:17893";
pub const ROOM: &str = "terminal-spike";
pub const TOPIC: &str = "yapp.terminal";

fn sign(claims: &Value) -> String {
    let head = URL_SAFE_NO_PAD.encode(br#"{"alg":"HS256","typ":"JWT"}"#);
    let signed = format!("{head}.{}", URL_SAFE_NO_PAD.encode(claims.to_string()));
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(b"secret").unwrap();
    mac.update(signed.as_bytes());
    format!("{signed}.{}", URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes()))
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

/// What our server hands out today: no data.
pub fn pass(who: &str) -> String {
    sign(&json!({
        "iss": "devkey", "sub": who, "nbf": now() - 5, "exp": now() + 60,
        "video": { "room": ROOM, "roomJoin": true, "canSubscribe": true, "canPublish": true,
            "canPublishData": false, "canPublishSources": ["microphone", "screen_share", "screen_share_audio", "camera"] },
    }))
}

pub async fn admin(method: &str, body: Value) -> Result<Value> {
    let token = sign(&json!({
        "iss": "devkey", "sub": "admin", "nbf": now() - 5, "exp": now() + 60,
        "video": { "room": ROOM, "roomAdmin": true, "roomList": true },
    }));
    let r = reqwest::Client::new()
        .post(format!("{API}/twirp/livekit.RoomService/{method}"))
        .bearer_auth(token)
        .json(&body)
        .send()
        .await?;
    let status = r.status();
    let v: Value = r.json().await?;
    anyhow::ensure!(status.is_success(), "{method}: {status} {v}");
    Ok(v)
}

/// Lift or take back data for someone in the room; everything else as their pass had it.
pub async fn allow_data(who: &str, yes: bool) -> Result<Value> {
    let sources = ["MICROPHONE", "SCREEN_SHARE", "SCREEN_SHARE_AUDIO", "CAMERA"];
    admin("UpdateParticipant", json!({ "room": ROOM, "identity": who, "permission": {
        "canSubscribe": true, "canPublish": true, "canPublishData": yes, "canPublishSources": sources } })).await
}

#[derive(Default)]
pub struct Seen {
    /// When, from whom, topic, payload.
    pub data: Vec<(Instant, Option<String>, Option<String>, Vec<u8>)>,
    pub tokens: Vec<(Instant, String)>,
    pub other: Vec<(Instant, String)>,
}

pub struct Person {
    pub room: Room,
    pub seen: Arc<Mutex<Seen>>,
}

impl Person {
    pub async fn join(token: &str) -> Result<Person> {
        Self::join_with(token, |_, _| {}).await
    }

    pub async fn join_with(token: &str, mut on: impl FnMut(Option<String>, Vec<u8>) + Send + 'static) -> Result<Person> {
        let (room, mut events) = Room::connect(URL, token, RoomOptions::default()).await?;
        let seen = Arc::new(Mutex::new(Seen::default()));
        let s = seen.clone();
        tokio::spawn(async move {
            while let Some(e) = events.recv().await {
                let at = Instant::now();
                match e {
                    RoomEvent::DataReceived { payload, topic, participant, .. } => {
                        let from = participant.map(|p| p.identity().to_string());
                        on(from.clone(), payload.to_vec());
                        let mut s = s.lock().unwrap();
                        if s.data.len() < 100_000 {
                            s.data.push((at, from, topic, payload[..payload.len().min(64)].to_vec()));
                        }
                    }
                    RoomEvent::TokenRefreshed { token } => s.lock().unwrap().tokens.push((at, token)),
                    e => {
                        let name = format!("{e:?}");
                        let name = name.split([' ', '{', '(']).next().unwrap_or("").to_owned();
                        s.lock().unwrap().other.push((at, name));
                    }
                }
            }
        });
        Ok(Person { room, seen })
    }

    pub async fn send(&self, payload: Vec<u8>, to: &[&str]) -> Result<(), String> {
        self.room
            .local_participant()
            .publish_data(DataPacket {
                payload,
                topic: Some(TOPIC.into()),
                reliable: true,
                destination_identities: to.iter().map(|s| (*s).to_owned().into()).collect(),
            })
            .await
            .map_err(|e| e.to_string())
    }

    pub fn count(&self) -> usize {
        self.seen.lock().unwrap().data.len()
    }

    pub fn clear(&self) {
        self.seen.lock().unwrap().data.clear();
    }
}

/// The `video` grant a token carries, unverified.
pub fn grant(token: &str) -> Value {
    let body = token.split('.').nth(1).unwrap_or_default();
    let v: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(body).unwrap_or_default()).unwrap_or_default();
    json!({ "video": v["video"], "lives_s": v["exp"].as_u64().unwrap_or(0).saturating_sub(now()) })
}

pub async fn permission(who: &str) -> Result<Value> {
    Ok(admin("GetParticipant", json!({ "room": ROOM, "identity": who })).await?["permission"].clone())
}

pub fn percentiles(mut v: Vec<f64>) -> HashMap<&'static str, f64> {
    v.sort_by(f64::total_cmp);
    let at = |p: f64| v.get(((v.len() as f64 - 1.0) * p).round().max(0.0) as usize).copied().unwrap_or(f64::NAN);
    HashMap::from([("n", v.len() as f64), ("p50", at(0.5)), ("p95", at(0.95)), ("max", at(1.0))])
}
