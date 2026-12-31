//! The LiveKit adapter of the media port (ADR-0009). A pass becomes a LiveKit access
//! token (an HS256 JWT with a `video` grant), and rooms are managed through LiveKit's
//! Twirp `RoomService`, called with a short-lived admin token for the room concerned.
//! Tried against a real LiveKit 1.14 in the media stack spike
//! (docs/research/livekit-spike.md). LiveKit must run with `token_revocation` on: taking
//! someone out also voids the tokens they hold, which [`LiveKit::revokes_tokens`] checks.

mod removals;

use std::fmt;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use hmac::{KeyInit, Mac};
use removals::{Removals, UnderWay};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use yapp_protocol::http::MediaEngine;
use yapp_protocol::share::MediaSource;

use super::{
    BoxFuture, Connection, Credential, MaySend, MediaBackend, NotItsWord, Occupant, Pass, Present,
    SPEAKS, SpeakerPass,
};

/// How long the server's own token for one call to LiveKit lasts.
const ADMIN_TTL: Duration = Duration::from_secs(60);
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
/// How long LiveKit gets to take someone out before it's asked anew. It answers within
/// moments, unless they were just leaving by themselves: then it finds nobody to tell, voids
/// nothing, and tells whoever is there under that name one to three seconds later (measured
/// on 1.14). Someone who pressed Leave and Join again would be the one. It stops when we hang
/// up, and asked anew it knows that they left.
const FIRST_GO: Duration = Duration::from_millis(300);
/// For how long LiveKit signs a message (`url_notifier.go`, 1.14); it tries one again for less.
const MESSAGE_TTL: i64 = 5 * 60;
/// How far its clock may be from ours: as far as it lets ours be from its own.
const CLOCKS_APART: i64 = 60;
/// How long a new pass waits for its person to be taken out: longer than both goes take.
const OUT_WITHIN: Duration = Duration::from_secs(1);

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
    removals: Removals,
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
        Ok(LiveKit {
            config,
            http,
            removals: Removals::default(),
        })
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

    /// Take `who` out of their room and void the tokens they hold, so neither our pass nor
    /// the token LiveKit renewed for them gets them back in. `None` if they weren't there.
    ///
    /// LiveKit voids tokens from before the second it's given, and renews someone's within
    /// moments of their connecting. So it's given the next second, and a pass made in what's
    /// left of this one says it's from then ([`MediaBackend::passes_from`]).
    async fn remove(&self, who: &Occupant) -> anyhow::Result<Option<Value>> {
        let removal = self.removals.begin(who, this_second());
        let first = self.remove_once(who, &removal);
        let first = match tokio::time::timeout(FIRST_GO, first).await {
            Ok(done) => {
                let done = done?;
                if this_second() < done.void_before {
                    return Ok(done.there);
                }
                // It took into the next second, and may have renewed a token in that.
                done.there
            }
            Err(_) => None,
        };
        let again = self.remove_once(who, &removal).await?;
        Ok(first.or(again.there))
    }

    async fn remove_once(&self, who: &Occupant, removal: &UnderWay<'_>) -> anyhow::Result<Removed> {
        let void_before = removal.void_before(this_second());
        let body = json!({
            "room": who.room,
            "identity": who.identity,
            "revokeTokenTs": void_before,
        });
        let there = self
            .call("RemoveParticipant", Some(&who.room), &body)
            .await?;
        Ok(Removed { there, void_before })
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

/// What LiveKit answered to taking someone out.
struct Removed {
    /// `None` if it says they weren't there.
    there: Option<Value>,
    /// Their tokens from before this second are void.
    void_before: i64,
}

fn this_second() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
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

    fn admit_speaker(&self, pass: &SpeakerPass) -> Credential {
        let who = Occupant::of(pass.bot, pass.room);
        let claims = json!({
            "iss": self.config.api_key,
            "sub": who.identity,
            "nbf": pass.not_before.unix_timestamp(),
            "exp": pass.expires_at.unix_timestamp(),
            // All of it said: to LiveKit, what a token leaves out is allowed.
            "video": {
                "room": who.room,
                "roomJoin": true,
                "canSubscribe": false,
                "canPublish": true,
                "canPublishData": false,
                "canUpdateOwnMetadata": false,
                "canPublishSources": [track_source(SPEAKS)],
            },
        });
        Credential {
            url: self.config.public_url.clone(),
            token: sign(&self.config.api_secret, &claims),
        }
    }

    fn passes_from<'a>(&'a self, who: &'a Occupant) -> BoxFuture<'a, OffsetDateTime> {
        Box::pin(async move {
            // Past that LiveKit isn't answering, and a pass is of little use either.
            let _ = tokio::time::timeout(OUT_WITHIN, self.removals.over(who)).await;
            let now = OffsetDateTime::now_utc();
            let from = self.removals.passes_from(who, now.unix_timestamp());
            OffsetDateTime::from_unix_timestamp(from).map_or(now, |from| from.max(now))
        })
    }

    fn occupants(&self) -> BoxFuture<'_, anyhow::Result<Vec<Present>>> {
        Box::pin(async move {
            let listed = self.call("ListRooms", None, &json!({})).await?;
            let mut everyone = Vec::new();
            for room in names(listed.as_ref(), "rooms", "name") {
                everyone.extend(self.in_room(&room).await?);
            }
            Ok(everyone)
        })
    }

    fn in_room<'a>(&'a self, room: &'a str) -> BoxFuture<'a, anyhow::Result<Vec<Present>>> {
        Box::pin(async move {
            let body = json!({ "room": room });
            let present = self.call("ListParticipants", Some(room), &body).await?;
            let participants = present
                .as_ref()
                .and_then(|p| p["participants"].as_array())
                .into_iter()
                .flatten();
            Ok(participants.filter_map(|p| person_in(room, p)).collect())
        })
    }

    fn restrict<'a>(
        &'a self,
        who: &'a Occupant,
        may: &'a MaySend,
    ) -> BoxFuture<'a, anyhow::Result<Option<Connection>>> {
        Box::pin(async move {
            let sources: Vec<String> = may
                .sources
                .iter()
                .filter_map(|s| track_source(*s))
                .map(str::to_uppercase)
                .collect();
            let body = json!({
                "room": who.room,
                "identity": who.identity,
                // All of it, each time: what's left out goes off.
                "permission": {
                    "canSubscribe": true,
                    // An empty list of sources would allow them all.
                    "canPublish": !sources.is_empty(),
                    "canPublishData": may.data,
                    "canPublishSources": sources,
                },
            });
            let updated = self
                .call("UpdateParticipant", Some(&who.room), &body)
                .await?;
            Ok(updated.as_ref().map(connection))
        })
    }

    fn evict<'a>(&'a self, who: &'a Occupant) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            self.remove(who).await?;
            Ok(())
        })
    }

    fn who_came(&self, signed: &str, body: &[u8]) -> Result<Option<Occupant>, NotItsWord> {
        let config = &self.config;
        let said = verified(&config.api_secret, signed).ok_or(NotItsWord)?;
        let now = this_second();
        let from = said["nbf"].as_i64().ok_or(NotItsWord)?;
        let until = said["exp"].as_i64().ok_or(NotItsWord)?;
        let of_now = from <= now + CLOCKS_APART
            && now < until + CLOCKS_APART
            && now < from + MESSAGE_TTL + CLOCKS_APART;
        // The secret signs passes too, which people hold: those say nothing of a body.
        let of_this = said["sha256"].as_str() == Some(&STANDARD.encode(Sha256::digest(body)));
        if said["iss"].as_str() != Some(&config.api_key) || !of_now || !of_this {
            return Err(NotItsWord);
        }
        Ok(serde_json::from_slice(body)
            .ok()
            .and_then(|event| came(&event)))
    }
}

/// Whose arrival LiveKit's webhook `event` tells of, if it does.
fn came(event: &Value) -> Option<Occupant> {
    if event["event"] != "participant_joined" {
        return None;
    }
    Some(Occupant {
        room: event["room"]["name"].as_str()?.to_owned(),
        identity: event["participant"]["identity"].as_str()?.to_owned(),
    })
}

/// `person` of a `ListParticipants` reply about `room`; `None` without a name.
fn person_in(room: &str, person: &Value) -> Option<Present> {
    let sends = person["tracks"].as_array().into_iter().flatten();
    // Everyone we let in hears the room, but a bot that plays there.
    let (may_send, only_sends) = match permitted(&person["permission"]) {
        Some((true, may)) => (Some(may), None),
        Some((false, may)) => (None, Some(may)),
        None => (None, None),
    };
    Some(Present {
        who: Occupant {
            room: room.to_owned(),
            identity: person["identity"].as_str()?.to_owned(),
        },
        connection: connection(person),
        may_send,
        only_sends,
        sends: sends.map(sent).collect(),
    })
}

/// What `track` of a `ListParticipants` reply sends, if it is what its source says: sound
/// from a microphone or of a share, a picture from a camera or of a share. A picture that names
/// no source is a second screen ([`track_source`]). [`MediaSource::Unknown`] if it isn't, or has
/// no source we know.
fn sent(track: &Value) -> MediaSource {
    // Protobuf's JSON leaves out a field at its default: AUDIO, and UNKNOWN for a source.
    let kind = track["type"].as_str().unwrap_or("AUDIO");
    let name = track["source"].as_str().unwrap_or("UNKNOWN");
    let source = media_source(name).unwrap_or(MediaSource::Unknown);
    let as_it_says = match source {
        MediaSource::Microphone | MediaSource::ScreenShareAudio => kind == "AUDIO",
        MediaSource::ScreenShare | MediaSource::Camera | MediaSource::SecondScreen => {
            kind == "VIDEO"
        }
        MediaSource::Unknown => true,
    };
    match as_it_says {
        true => source,
        false => MediaSource::Unknown,
    }
}

/// LiveKit's id for the connection `person` has: a new one each time they connect.
fn connection(person: &Value) -> Connection {
    Connection(person["sid"].as_str().unwrap_or_default().to_owned())
}

/// Whether a participant's `permission` lets them receive anything, and what it lets them send;
/// `None` if LiveKit doesn't say.
fn permitted(permission: &Value) -> Option<(bool, MaySend)> {
    let permission = permission.as_object()?;
    let may = |what: &str| permission.get(what).and_then(Value::as_bool) == Some(true);
    let hears = may("can_subscribe");
    // Protobuf's JSON leaves out a field at its default: false, or an empty list.
    let data = may("can_publish_data");
    let may_publish = |sources| Some((hears, MaySend { sources, data }));
    if !may("can_publish") {
        return may_publish(Vec::new());
    }
    let listed = permission
        .get("can_publish_sources")
        .and_then(Value::as_array);
    let Some(listed) = listed.filter(|l| !l.is_empty()) else {
        // To LiveKit, no list means everything.
        return may_publish(super::SOURCES.map(|(source, _)| source).to_vec());
    };
    let names = listed.iter().filter_map(Value::as_str);
    may_publish(names.filter_map(media_source).collect())
}

/// The source LiveKit calls `name` in its replies: [`track_source`]'s, in capitals.
fn media_source(name: &str) -> Option<MediaSource> {
    let named = |s: &MediaSource| track_source(*s).is_some_and(|n| n.eq_ignore_ascii_case(name));
    super::SOURCES.iter().map(|(s, _)| *s).find(named)
}

/// LiveKit's name for `source` in a token's `canPublishSources`, if it has one.
///
/// A second screen goes without a source, which LiveKit calls "unknown" and lets nobody send
/// who isn't given it. As a second "screen_share" older apps would receive both of whoever they
/// watch, in turns; what names no source they never ask for.
fn track_source(source: MediaSource) -> Option<&'static str> {
    match source {
        MediaSource::Microphone => Some("microphone"),
        MediaSource::ScreenShare => Some("screen_share"),
        MediaSource::ScreenShareAudio => Some("screen_share_audio"),
        MediaSource::Camera => Some("camera"),
        MediaSource::SecondScreen => Some("unknown"),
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

/// The claims of `token` if it's an HS256 JWT signed with `secret`. When it holds, and what
/// for, is the caller's to check.
fn verified(secret: &ApiSecret, token: &str) -> Option<Value> {
    let (signed, signature) = token.rsplit_once('.')?;
    let (header, claims) = signed.split_once('.')?;
    let signature = URL_SAFE_NO_PAD.decode(signature).ok()?;
    let mut mac = hmac::Hmac::<Sha256>::new_from_slice(secret.0.as_bytes()).ok()?;
    mac.update(signed.as_bytes());
    // Compares in constant time.
    mac.verify_slice(&signature).ok()?;
    let read = |part: &str| -> Option<Value> {
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).ok()?).ok()
    };
    (read(header)?["alg"] == "HS256").then(|| read(claims))?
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

    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use axum::Json;
    use axum::http::StatusCode;
    use axum::routing::post;

    /// A LiveKit room service that answers `RemoveParticipant` with `status` and keeps
    /// the bodies it was sent.
    async fn fake_livekit(status: StatusCode) -> (LiveKit, Arc<Mutex<Vec<Value>>>) {
        slow_livekit(status, Duration::ZERO).await
    }

    /// The same, taking `slow` for its first answer.
    async fn slow_livekit(status: StatusCode, slow: Duration) -> (LiveKit, Arc<Mutex<Vec<Value>>>) {
        livekit_that(move |before| async move {
            if before == 0 {
                tokio::time::sleep(slow).await;
            }
            status
        })
        .await
    }

    /// One that does as `answers` says, given how often it was asked before.
    async fn livekit_that<A, F>(answers: A) -> (LiveKit, Arc<Mutex<Vec<Value>>>)
    where
        A: Fn(usize) -> F + Clone + Send + Sync + 'static,
        F: Future<Output = StatusCode> + Send,
    {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let app = axum::Router::new().route(
            "/twirp/livekit.RoomService/RemoveParticipant",
            post(move |Json(body): Json<Value>| async move {
                let before = {
                    let mut log = log.lock().unwrap_or_else(|e| e.into_inner());
                    log.push(body);
                    log.len() - 1
                };
                (answers(before).await, Json(json!({})))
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

    fn someone() -> Occupant {
        Occupant {
            room: "room".into(),
            identity: "someone".into(),
        }
    }

    /// Before which second each removal it `saw` voided tokens.
    fn revoked(saw: &Mutex<Vec<Value>>) -> Vec<i64> {
        let saw = saw.lock().unwrap();
        let revoked = saw.iter().map(|body| body["revokeTokenTs"].as_i64());
        revoked.map(Option::unwrap).collect()
    }

    #[tokio::test]
    async fn taking_someone_out_also_voids_the_tokens_they_hold() {
        let (livekit, seen) = fake_livekit(StatusCode::OK).await;
        let before = OffsetDateTime::now_utc().unix_timestamp();
        livekit.evict(&someone()).await.unwrap();
        let after = OffsetDateTime::now_utc().unix_timestamp();
        // LiveKit refuses tokens from before the second it's given: those of this one too.
        let this_second = before + 1..=after + 1;
        let body = seen.lock().unwrap()[0].clone();
        assert_eq!(body["room"], "room");
        assert_eq!(body["identity"], "someone");
        let revoked = body["revokeTokenTs"]
            .as_i64()
            .expect("revokeTokenTs is sent");
        assert!(this_second.contains(&revoked), "{revoked} {this_second:?}");
    }

    /// A slow LiveKit may have renewed a token in the next second before it took them out.
    #[tokio::test]
    async fn a_removal_that_took_into_the_next_second_voids_that_ones_tokens_too() {
        let slow = Duration::from_millis(200);
        let (livekit, seen) = slow_livekit(StatusCode::OK, slow).await;
        let now = OffsetDateTime::now_utc();
        // Late in a second, so that it doesn't end in the same one.
        let late = now.replace_nanosecond(900_000_000).unwrap();
        let late = if late < now {
            late + Duration::from_secs(1)
        } else {
            late
        };
        tokio::time::sleep((late - now).unsigned_abs()).await;
        livekit.evict(&someone()).await.unwrap();
        let revoked = revoked(&seen);
        assert_eq!(revoked.len(), 2, "once more, not for ever");
        assert!(revoked[1] > revoked[0], "{revoked:?}");
    }

    /// As LiveKit 1.14 does when someone is just leaving by themselves: it finds nobody to
    /// tell, and tells whoever is there under that name later, unless we hung up.
    /// Asked again it knows that nobody is there.
    #[derive(Debug, Default)]
    struct JustLeaving {
        back_in: AtomicBool,
        taken_out: AtomicBool,
        asked: tokio::sync::Notify,
    }

    async fn livekit_as_they_leave(room: Arc<JustLeaving>) -> (LiveKit, Arc<Mutex<Vec<Value>>>) {
        livekit_that(move |before| {
            let room = room.clone();
            async move {
                if before > 0 {
                    return StatusCode::OK;
                }
                room.asked.notify_one();
                for _ in 0..3 {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    if room.back_in.load(Ordering::SeqCst) {
                        room.taken_out.store(true, Ordering::SeqCst);
                        return StatusCode::OK;
                    }
                }
                StatusCode::SERVICE_UNAVAILABLE
            }
        })
        .await
    }

    /// Leave, and Join pressed again right after.
    #[tokio::test]
    async fn someone_who_leaves_and_joins_again_isnt_taken_out_for_it() {
        let room = Arc::new(JustLeaving::default());
        let (livekit, seen) = livekit_as_they_leave(room.clone()).await;
        let livekit = Arc::new(livekit);
        let leaving = tokio::spawn({
            let livekit = livekit.clone();
            async move { livekit.evict(&someone()).await }
        });
        room.asked.notified().await;
        let from = livekit.passes_from(&someone()).await;
        room.back_in.store(true, Ordering::SeqCst);
        leaving.await.unwrap().unwrap();
        // Past when it would have told them.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert!(!room.taken_out.load(Ordering::SeqCst));
        let void_before = revoked(&seen).into_iter().max().unwrap();
        assert!(from.unix_timestamp() >= void_before, "a pass that's good");
        assert!(
            from < OffsetDateTime::now_utc() + Duration::from_secs(5),
            "and soon"
        );
    }

    #[tokio::test]
    async fn a_livekit_that_doesnt_answer_doesnt_keep_anyone_from_joining() {
        let (livekit, _) = slow_livekit(StatusCode::OK, Duration::from_secs(60)).await;
        let livekit = Arc::new(livekit);
        let _removal = livekit.removals.begin(&someone(), this_second());
        let asked = std::time::Instant::now();
        livekit.passes_from(&someone()).await;
        assert!(asked.elapsed() < OUT_WITHIN * 3);
    }

    #[tokio::test]
    async fn a_livekit_that_doesnt_revoke_tokens_is_found_out() {
        let (revoking, _) = fake_livekit(StatusCode::OK).await;
        assert!(revoking.revokes_tokens().await.unwrap());
        // With token_revocation off, LiveKit answers 404 for someone who isn't there.
        let (not_revoking, _) = fake_livekit(StatusCode::NOT_FOUND).await;
        assert!(!not_revoking.revokes_tokens().await.unwrap());
    }

    /// Only a picture may go without a source: that's a second screen, for those who may share.
    #[test]
    fn a_picture_without_a_source_is_a_second_screen_and_a_sound_without_one_is_nobodys() {
        assert_eq!(
            sent(&json!({ "type": "VIDEO" })),
            MediaSource::SecondScreen,
            "protobuf's JSON leaves out UNKNOWN"
        );
        assert_eq!(sent(&json!({})), MediaSource::Unknown, "AUDIO is left out");
        let camera_sound = json!({ "source": "CAMERA" });
        assert_eq!(sent(&camera_sound), MediaSource::Unknown);
        let newer = json!({ "type": "VIDEO", "source": "HOLOGRAM" });
        assert_eq!(sent(&newer), MediaSource::Unknown);
    }

    fn livekit() -> LiveKit {
        let config = LiveKitConfig {
            public_url: "ws://unused".into(),
            api_url: "http://unused".into(),
            api_key: "key".into(),
            api_secret: ApiSecret::new("secret".into()),
        };
        LiveKit::new(config).unwrap()
    }

    /// As LiveKit 1.14 signs `body`, `ago` seconds ago.
    fn signed_for(body: &[u8], ago: i64) -> Value {
        let from = this_second() - ago;
        json!({
            "iss": "key",
            "nbf": from,
            "exp": from + MESSAGE_TTL,
            "sha256": STANDARD.encode(Sha256::digest(body)),
        })
    }

    const JOINED: &[u8] = br#"{"event":"participant_joined","room":{"sid":"RM_1","name":"room"},"participant":{"sid":"PA_1","identity":"someone","state":"ACTIVE"},"id":"EV_1","createdAt":"1800000000"}"#;

    #[test]
    fn a_message_of_livekits_says_who_came() {
        let secret = ApiSecret::new("secret".into());
        let heard =
            |body: &[u8], ago| livekit().who_came(&sign(&secret, &signed_for(body, ago)), body);
        assert_eq!(heard(JOINED, 0), Ok(Some(someone())));
        assert_eq!(heard(JOINED, 200), Ok(Some(someone())), "tried again");
        for other in [
            &br#"{"event":"participant_left","room":{"name":"room"},"participant":{"identity":"someone"}}"#[..],
            br#"{"event":"participant_joined"}"#,
            b"not json",
            b"",
        ] {
            assert_eq!(heard(other, 0), Ok(None));
        }
    }

    #[test]
    fn a_message_isnt_believed_unless_livekit_signed_that_one_just_now() {
        let secret = ApiSecret::new("secret".into());
        let good = signed_for(JOINED, 0);
        let changed = |what: &str, to: Value| {
            let mut claims = good.clone();
            claims[what] = to;
            sign(&secret, &claims)
        };
        let good = sign(&secret, &good);
        let (body, signature) = good.rsplit_once('.').unwrap();
        let (_, claims) = body.split_once('.').unwrap();
        let unsigned = URL_SAFE_NO_PAD.encode(br#"{"alg":"none","typ":"JWT"}"#);
        let now = this_second();
        // A pass that someone in a call holds is signed with the same secret.
        let pass = livekit().admit(&Pass {
            user: yapp_domain::UserId::new(),
            channel: yapp_domain::ChannelId::new(),
            not_before: OffsetDateTime::now_utc(),
            expires_at: OffsetDateTime::now_utc() + Duration::from_secs(60),
            sources: Vec::new(),
        });
        for (token, why) in [
            (String::new(), "nothing"),
            ("a.b.c".into(), "no token"),
            (pass.token, "a pass"),
            (
                sign(&ApiSecret::new("other".into()), &signed_for(JOINED, 0)),
                "another's",
            ),
            (format!("{unsigned}.{claims}."), "unsigned"),
            (
                format!("{unsigned}.{claims}.{signature}"),
                "says it's unsigned",
            ),
            (sign(&secret, &signed_for(b"another", 0)), "of another body"),
            (sign(&secret, &signed_for(JOINED, 3600)), "old"),
            (sign(&secret, &signed_for(JOINED, -3600)), "not yet"),
            (changed("exp", json!(now + 86_400 * 365)), ""),
            (changed("nbf", Value::Null), "from when?"),
            (changed("exp", Value::Null), "for ever"),
            (changed("iss", json!("other")), "of another key"),
            (changed("sha256", Value::Null), "of no body"),
        ] {
            let heard = livekit().who_came(&token, JOINED);
            // One that's to last longer is still from just now.
            let expected = if why.is_empty() {
                Ok(Some(someone()))
            } else {
                Err(NotItsWord)
            };
            assert_eq!(heard, expected, "{why}");
        }
        let mut lasting = signed_for(JOINED, 3600);
        lasting["exp"] = json!(now + 86_400 * 365);
        let heard = livekit().who_came(&sign(&secret, &lasting), JOINED);
        assert_eq!(heard, Err(NotItsWord), "kept, and meant to last");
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
