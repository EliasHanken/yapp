//! From a call on one server to one on another with a real LiveKit (#1248, slice 3): one app, its
//! one engine and two YAPP servers. Nobody in the call you left hears you again. How to run it is
//! at the top of calls.rs.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::support;

use std::sync::Arc;
use std::time::Instant;

use sqlx::PgPool;
use support::{Ear, PW, eventually, goes_quiet, heard_eventually, livekit};
use yapp_client_core::call::{CallState, NoiseSuppression, OneCall};
use yapp_client_core::{ClientConfig, ClientHandle, ConnectionState};
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium};
use yapp_media_livekit::{Headless, LiveKitEngine, Pace};
use yapp_protocol::http::MediaEngine;
use yapp_server::app::{AppState, Config, RunningServer, spawn};
use yapp_server::auth::hash_password;
use yapp_server::media::livekit::{ApiSecret, LiveKit, LiveKitConfig};
use yapp_server::media::{
    BoxFuture, Connection, Credential, MaySend, MediaBackend, Occupant, Pass, Present, SpeakerPass,
};
use yapp_server::testing::seed_basic_with_hash;

/// The one LiveKit as a server of its own for `room`: a YAPP server takes out whoever it
/// doesn't know, and the other one's people are in there too.
#[derive(Debug)]
struct Its {
    livekit: Arc<LiveKit>,
    room: ChannelId,
}

impl MediaBackend for Its {
    fn engine(&self) -> MediaEngine {
        self.livekit.engine()
    }

    fn admit(&self, pass: &Pass) -> Credential {
        self.livekit.admit(pass)
    }

    fn admit_speaker(&self, pass: &SpeakerPass) -> Credential {
        self.livekit.admit_speaker(pass)
    }

    fn occupants(&self) -> BoxFuture<'_, anyhow::Result<Vec<Present>>> {
        Box::pin(async {
            let mut present = self.livekit.occupants().await?;
            present.retain(|p| p.who.room == self.room.to_string());
            Ok(present)
        })
    }

    fn restrict<'a>(
        &'a self,
        who: &'a Occupant,
        may: &'a MaySend,
    ) -> BoxFuture<'a, anyhow::Result<Option<Connection>>> {
        self.livekit.restrict(who, may)
    }

    fn evict<'a>(&'a self, who: &'a Occupant) -> BoxFuture<'a, anyhow::Result<()>> {
        self.livekit.evict(who)
    }
}

async fn serve(pool: &PgPool, media: Option<Its>) -> RunningServer {
    let config = Config {
        media: media.map(|media| Arc::new(media) as Arc<dyn MediaBackend>),
        ..Config::default()
    };
    let state = AppState::with_config(pool.clone(), config);
    spawn(state, "127.0.0.1:0".parse().unwrap()).await.unwrap()
}

/// Says a tone at `hz`.
fn saying(hz: f64, ear: &Arc<Ear>) -> Arc<LiveKitEngine> {
    Arc::new(LiveKitEngine::headless(Headless {
        say: Headless::tone(hz),
        hear: Some(ear.hear()),
        pace: Pace::Queued,
    }))
}

async fn signed_in(config: ClientConfig, name: &str) -> ClientHandle {
    let client = ClientHandle::login(config, name, PW, None).await.unwrap();
    client.set_noise_suppression(NoiseSuppression::Off);
    assert!(eventually(|| async { client.connection() == ConnectionState::Online }).await);
    client
}

async fn joins(client: &ClientHandle, room: ChannelId) {
    client.join_voice(room).await.unwrap();
    assert!(eventually(|| async { client.call_state() == CallState::Connected }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn going_over_to_another_server_is_heard_there_and_no_longer_here(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let _one = crate::one_call().await;
    let s = seed_basic_with_hash(&pool, &hash_password(PW).unwrap()).await;
    let livekit = Arc::new(
        LiveKit::new(LiveKitConfig {
            public_url: lk.url.clone(),
            api_url: lk.api_url.clone(),
            api_key: lk.key.clone(),
            api_secret: ApiSecret::new(lk.secret.clone()),
        })
        .unwrap(),
    );
    let dir = tempfile::tempdir().unwrap();
    let config = |server: &RunningServer, app: &str, engine: &Arc<LiveKitEngine>| {
        let origin = format!("http://{}", server.addr).parse().unwrap();
        ClientConfig {
            call_engine: Some(engine.clone()),
            ..ClientConfig::new(origin, dir.path().join(app))
        }
    };
    let [ear_a, ear_b, ear_bob] = [Ear::new(), Ear::new(), Ear::new()];

    // The rooms first, as each server's LiveKit is to have one.
    let first = serve(&pool, None).await;
    let maker = signed_in(config(&first, "maker", &saying(440.0, &ear_a)), "alice").await;
    let mut rooms = Vec::new();
    for name in ["here", "there"] {
        let room = (s.ws_a, name, ChannelKind::Public, ChannelMedium::Voice);
        let made = maker.create_channel(room.0, room.1, room.2, room.3).await;
        rooms.push(made.unwrap());
    }
    maker.shutdown().await;
    first.shutdown().await.unwrap();
    let its = |room| {
        let livekit = livekit.clone();
        Some(Its { livekit, room })
    };
    let (here, there) = (rooms[0], rooms[1]);
    let (a, b) = (
        serve(&pool, its(here)).await,
        serve(&pool, its(there)).await,
    );

    let alice_on_a = signed_in(config(&a, "alice-a", &saying(440.0, &ear_a)), "alice").await;
    let alice_on_b = signed_in(config(&b, "alice-b", &saying(550.0, &ear_b)), "alice").await;
    // Bob's app is one, with one engine.
    let (engine, one_call) = (saying(660.0, &ear_bob), OneCall::default());
    let bob_on = async |server: &RunningServer| {
        let config = ClientConfig {
            one_call: Some(one_call.clone()),
            ..config(server, "bob", &engine)
        };
        signed_in(config, "bob").await
    };
    let (bob_on_a, bob_on_b) = (bob_on(&a).await, bob_on(&b).await);

    joins(&alice_on_a, here).await;
    joins(&alice_on_b, there).await;
    joins(&bob_on_a, here).await;
    assert!(heard_eventually(|| async { ear_a.hears_tone(s.bob, 660.0) }).await);
    assert!(heard_eventually(|| async { ear_bob.hears_tone(s.alice, 440.0) }).await);
    assert!(!ear_b.hears_tone(s.bob, 660.0));

    joins(&bob_on_b, there).await;
    let over = Instant::now();
    assert!(heard_eventually(|| async { ear_b.hears_tone(s.bob, 660.0) }).await);
    assert!(heard_eventually(|| async { ear_bob.hears_tone(s.alice, 550.0) }).await);
    assert!(goes_quiet(&ear_a, s.bob, over).await, "and not here");
    assert_eq!(bob_on_a.call_state(), CallState::Idle);

    // And back.
    joins(&bob_on_a, here).await;
    let back = Instant::now();
    assert!(heard_eventually(|| async { ear_a.loud_since(s.bob, back) }).await);
    assert!(goes_quiet(&ear_b, s.bob, back).await);

    for client in [bob_on_a, bob_on_b, alice_on_a, alice_on_b] {
        client.leave_voice().await.ok();
        client.shutdown().await;
    }
    a.shutdown().await.unwrap();
    b.shutdown().await.unwrap();
}
