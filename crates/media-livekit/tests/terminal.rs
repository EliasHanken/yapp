//! A terminal shared in a call, through a real LiveKit (T91): what the sharer sends
//! arrives only while the server lets them share, and only at those it lists as watching.
//! Who that is, is tested without one, in `apps/server/tests/terminal.rs`.
//!
//! Skipped unless a LiveKit is running; see tests/calls.rs's header.
//! With `--test-threads=1`, as tests/time_out.rs.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod call;
#[path = "../../../apps/server/tests/support/peace.rs"]
mod peace;
#[path = "../../../apps/server/tests/support/mod.rs"]
mod support;
#[path = "../../../apps/server/tests/support/voice.rs"]
mod voice;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use call::{LiveKitEnv, livekit, within};
use livekit::prelude::*;
use reqwest::{Method, StatusCode};
use serde_json::json;
use sqlx::PgPool;
use support::{Ctx, Ws, next_matching};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::MediaGrantDto;
use yapp_server::app::Config;
use yapp_server::media::livekit::{ApiSecret, LiveKit, LiveKitConfig};

/// A server takes out whoever has no seat with it, the other test's people too.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const APP: &[&str] = &["voice.v1", "moderation.v1", "terminal.v1"];
const TERMINAL: &str = "/v1/voice/terminal";
/// Longer than any packet takes here.
const A_WHILE: Duration = Duration::from_millis(400);
/// How often the server checks the rooms here.
const CHECKED: Duration = Duration::from_secs(3);

/// A packet someone got: when, from whom, and what.
type Got = (Instant, String, Vec<u8>);

/// Someone's app, as far as terminals go: the gateway, and the media room.
struct Person {
    id: UserId,
    token: String,
    ws: Ws,
    room: Room,
    got: Arc<Mutex<Vec<Got>>>,
    /// What LiveKit renewed their pass to, newest last.
    renewed: Arc<Mutex<Vec<String>>>,
}

impl Person {
    async fn joins(c: &Ctx, id: UserId, token: String, lounge: ChannelId) -> Person {
        let ws = c.gateway_with(&token, APP).await;
        let pass = c.sit(&token, lounge).await.media.expect("a pass");
        let (got, renewed) = (Arc::default(), Arc::default());
        let room = enter(&pass, &pass.token, &got, &renewed).await;
        Person {
            id,
            token,
            ws,
            room,
            got,
            renewed,
        }
    }

    /// Send `what` to `whom`, as an app does with a line of its terminal.
    async fn send(&self, what: &str, whom: &[UserId]) {
        let packet = DataPacket {
            payload: what.into(),
            topic: Some("terminal".into()),
            reliable: true,
            destination_identities: whom.iter().map(|u| u.to_string().into()).collect(),
        };
        // Not allowed isn't an error here: LiveKit drops it.
        let _ = self.room.local_participant().publish_data(packet).await;
    }

    /// When `what` came, and from whom.
    fn heard(&self, what: &str) -> Option<(Instant, String)> {
        let got = self.got.lock().unwrap();
        let found = got.iter().find(|(_, _, bytes)| bytes == what.as_bytes());
        found.map(|(at, from, _)| (*at, from.clone()))
    }

    async fn hears(&self, what: &str) -> bool {
        within(Duration::from_secs(5), async || self.heard(what).is_some()).await
    }

    /// Who watches their terminal, once that's as many as `count`.
    async fn watched_by(&mut self, count: usize) -> Vec<UserId> {
        next_matching(&mut self.ws, "who watches", |f| match f {
            ServerFrame::TerminalWatchers { watchers, .. } => {
                (watchers.len() == count).then_some(watchers)
            }
            _ => None,
        })
        .await
    }
}

/// Connect to the media room of `pass` with `token`.
async fn enter(
    pass: &MediaGrantDto,
    token: &str,
    got: &Arc<Mutex<Vec<Got>>>,
    renewed: &Arc<Mutex<Vec<String>>>,
) -> Room {
    let options = RoomOptions::default();
    let (room, mut events) = Room::connect(&pass.url, token, options).await.unwrap();
    let (got, renewed) = (got.clone(), renewed.clone());
    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            match event {
                RoomEvent::DataReceived {
                    payload,
                    participant,
                    ..
                } => {
                    let from = participant.map(|p| p.identity().to_string());
                    let packet = (Instant::now(), from.unwrap_or_default(), payload.to_vec());
                    got.lock().unwrap().push(packet);
                }
                RoomEvent::TokenRefreshed { token } => renewed.lock().unwrap().push(token),
                _ => {}
            }
        }
    });
    room
}

async fn server(pool: PgPool, lk: &LiveKitEnv) -> Ctx {
    let livekit = LiveKit::new(LiveKitConfig {
        public_url: lk.url.clone(),
        api_url: lk.api_url.clone(),
        api_key: lk.key.clone(),
        api_secret: ApiSecret::new(lk.secret.clone()),
    });
    let config = Config {
        media: Some(Arc::new(livekit.unwrap())),
        media_reconcile: CHECKED,
        // Nobody is in a call from before: the checks begin at once.
        voice_reclaim: Duration::ZERO,
        ..Config::default()
    };
    Ctx::with_config(pool, config).await
}

/// Before the next test, whose people it would take out.
async fn stops(c: Ctx) {
    c.srv.shutdown().await.unwrap();
}

async fn share(c: &Ctx, who: &Person) {
    let r = c.ask(&who.token, Method::PUT, TERMINAL, &json!({})).await;
    let status = r.status();
    let said = r.text().await.unwrap_or_default();
    assert_eq!(status, StatusCode::OK, "{said}");
}

async fn watch(c: &Ctx, who: &Person, whose: &Person) {
    let path = format!("{TERMINAL}/{}/watch", whose.id);
    let r = c.ask(&who.token, Method::PUT, &path, &json!({})).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_terminal_reaches_those_listed_while_its_shared(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let _one = ONE_AT_A_TIME.lock().await;
    let c = server(pool, &lk).await;
    let (alice, ws) = (c.login("alice").await, c.s.ws_a);
    let lounge = c.room(&alice, ws, "lounge", "public").await;
    let mut bob = Person::joins(&c, c.s.bob, c.login("bob").await, lounge).await;
    let (id, token) = c.joined("kim", ws, "member").await;
    let kim = Person::joins(&c, id, token, lounge).await;
    let (id, token) = c.joined("max", ws, "member").await;
    let max = Person::joins(&c, id, token, lounge).await;
    let everyone = [kim.id, max.id];

    bob.send("before", &everyone).await;
    tokio::time::sleep(A_WHILE).await;
    assert!(kim.heard("before").is_none(), "he may not send yet");

    let asked = Instant::now();
    share(&c, &bob).await;
    eprintln!("may send {:?} after asking", asked.elapsed());
    watch(&c, &kim, &bob).await;
    let listed = bob.watched_by(1).await;
    assert_eq!(listed, [kim.id]);
    let sent = Instant::now();
    bob.send("$ ls", &listed).await;
    assert!(kim.hears("$ ls").await);
    let (at, from) = kim.heard("$ ls").unwrap();
    eprintln!("there {:?} after sending", at - sent);
    assert_eq!(from, bob.id.to_string(), "LiveKit says who sent it");
    tokio::time::sleep(A_WHILE).await;
    assert!(max.heard("$ ls").is_none(), "max doesn't watch");
    kim.send("me too", &[bob.id]).await;
    tokio::time::sleep(A_WHILE).await;
    assert!(bob.heard("me too").is_none(), "watching isn't sending");

    // Off the list as she leaves, and out of the room.
    let path = "/v1/voice";
    let r = c.ask(&kim.token, Method::DELETE, path, &json!({})).await;
    assert!(r.status().is_success());
    assert!(bob.watched_by(0).await.is_empty());

    // Stopped: whatever a changed app sends, and to whom, goes nowhere.
    watch(&c, &max, &bob).await;
    bob.watched_by(1).await;
    bob.send("still on", &everyone).await;
    assert!(max.hears("still on").await);
    let r = c
        .ask(&bob.token, Method::DELETE, TERMINAL, &json!({}))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    tokio::time::sleep(A_WHILE).await;
    bob.send("after", &everyone).await;
    tokio::time::sleep(A_WHILE).await;
    assert!(max.heard("after").is_none());

    // Timed out in the middle of a share: the same.
    share(&c, &bob).await;
    bob.send("again", &everyone).await;
    assert!(max.hears("again").await);
    let done = c.time_out(&alice, ws, bob.id, 60).await;
    assert_eq!(done, StatusCode::NO_CONTENT);
    tokio::time::sleep(A_WHILE).await;
    bob.send("timed out", &everyone).await;
    tokio::time::sleep(A_WHILE).await;
    assert!(max.heard("timed out").is_none());
    for person in [bob, kim, max] {
        person.room.close().await.ok();
    }
    stops(c).await;
}

/// LiveKit renews the pass of whoever is connected with what they may do just then. One
/// from during a share lets its holder send again after it, until the rooms are checked.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_token_from_during_a_share_is_good_until_the_next_check(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let _one = ONE_AT_A_TIME.lock().await;
    let c = server(pool, &lk).await;
    let up = Instant::now();
    let alice = c.login("alice").await;
    let lounge = c.room(&alice, c.s.ws_a, "lounge", "public").await;
    let bob = Person::joins(&c, c.s.bob, c.login("bob").await, lounge).await;
    let kim = Person::joins(&c, c.s.alice, alice, lounge).await;
    bob.renewed.lock().unwrap().clear();
    share(&c, &bob).await;
    let kept = within(Duration::from_secs(5), async || {
        !bob.renewed.lock().unwrap().is_empty()
    });
    assert!(kept.await, "LiveKit renews his pass");
    let kept = bob.renewed.lock().unwrap().last().cloned().unwrap();
    // Half a second after a check, so that he's back and heard before the next one.
    let since = up.elapsed().as_secs_f64() % CHECKED.as_secs_f64();
    let next = CHECKED - Duration::from_secs_f64(since);
    tokio::time::sleep(next + Duration::from_millis(500)).await;
    c.ask(&bob.token, Method::DELETE, TERMINAL, &json!({}))
        .await;

    let pass: MediaGrantDto = c.media_pass(&bob.token).await.json().await.unwrap();
    bob.room.close().await.ok();
    let back = enter(&pass, &kept, &bob.got, &bob.renewed).await;
    let bob = Person { room: back, ..bob };
    let came = Instant::now();
    let mut last = None;
    for n in 0..80 {
        let what = format!("late {n}");
        bob.send(&what, &[kim.id]).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        if kim.heard(&what).is_some() {
            last = Some(came.elapsed());
        }
    }
    eprintln!("with a kept token, heard for {last:?}; the rooms are checked every {CHECKED:?}");
    let until = last.expect("the token works, which is why the rooms are checked");
    assert!(until < Duration::from_secs(5), "{until:?}");
    bob.room.close().await.ok();
    kim.room.close().await.ok();
    stops(c).await;
}
