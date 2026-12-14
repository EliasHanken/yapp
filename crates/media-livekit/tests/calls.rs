//! Two people in a voice channel hear each other through a real LiveKit: YAPP's server
//! mints the passes, client-core follows the seats, and this crate's engine carries the
//! audio and measures how the call is doing. Neither touches a microphone: each says a tone (alice 440 Hz, bob 660 Hz) and
//! records what it hears.
//!
//! Skipped unless a LiveKit is running, with `token_revocation` on. From the repository
//! root (LiveKit's documented dev key and secret, on 127.0.0.1 only):
//!
//! ```sh
//! docker run -d --name yapp-livekit-test \
//!   -p 127.0.0.1:17890:7880 -p 127.0.0.1:17891:17891 -p 127.0.0.1:17892:17892/udp \
//!   -v "$PWD/crates/media-livekit/tests/livekit.yaml:/livekit.yaml:ro" \
//!   livekit/livekit-server:v1.14.0 --dev --bind 0.0.0.0 --node-ip 127.0.0.1 --config /livekit.yaml
//! YAPP_TEST_LIVEKIT_URL=ws://127.0.0.1:17890 YAPP_TEST_LIVEKIT_KEY=devkey \
//!   YAPP_TEST_LIVEKIT_SECRET=secret cargo test -p yapp-media-livekit --test calls
//! docker rm -f yapp-livekit-test
//! ```
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sqlx::PgPool;
use url::Url;
use yapp_client_core::call::CallState;
use yapp_client_core::{ClientConfig, ClientHandle, ConnectionState};
use yapp_domain::{ChannelKind, ChannelMedium, UserId};
use yapp_media_livekit::{Headless, LiveKitEngine, SAMPLE_RATE};
use yapp_server::app::{AppState, Config, spawn};
use yapp_server::auth::hash_password;
use yapp_server::media::livekit::{ApiSecret, LiveKit, LiveKitConfig};
use yapp_server::media::{MediaBackend, Occupant};
use yapp_server::testing::seed_basic_with_hash;

const PW: &str = "pw-livekit-123";
/// Real connections over loopback: generous, for slow CI machines.
const T: Duration = Duration::from_secs(20);
/// A sample louder than this is the tone, not silence or comfort noise.
const LOUD: u16 = 2_000;
/// What the ear keeps of each person, to measure the tone.
const KEEP: usize = SAMPLE_RATE as usize / 2;

/// What one participant hears from each other one.
#[derive(Default)]
struct Ear {
    by: Mutex<HashMap<String, Heard>>,
}

#[derive(Default)]
struct Heard {
    last_loud: Option<Instant>,
    /// The last half second, oldest first.
    recent: Vec<i16>,
}

impl Ear {
    fn hear(self: &Arc<Self>) -> yapp_media_livekit::Hear {
        let ear = self.clone();
        Arc::new(move |who: &str, samples: &[i16]| {
            let mut by = ear.by.lock().unwrap();
            let heard = by.entry(who.to_owned()).or_default();
            if samples.iter().any(|s| s.unsigned_abs() > LOUD) {
                heard.last_loud = Some(Instant::now());
            }
            heard.recent.extend_from_slice(samples);
            let extra = heard.recent.len().saturating_sub(KEEP);
            heard.recent.drain(..extra);
        })
    }

    /// Whether `who` was heard loud after `since`.
    fn loud_since(&self, who: UserId, since: Instant) -> bool {
        let by = self.by.lock().unwrap();
        by.get(&who.to_string())
            .and_then(|h| h.last_loud)
            .is_some_and(|at| at > since)
    }

    /// The pitch of the last half second from `who`, by counting zero crossings.
    fn tone_of(&self, who: UserId) -> Option<f64> {
        let by = self.by.lock().unwrap();
        let recent = &by.get(&who.to_string())?.recent;
        if recent.len() < KEEP {
            return None;
        }
        let crossings = recent
            .windows(2)
            .filter(|w| (w[0] < 0) != (w[1] < 0))
            .count();
        Some(crossings as f64 / 2.0 / (recent.len() as f64 / f64::from(SAMPLE_RATE)))
    }
}

struct LiveKitEnv {
    url: String,
    api_url: String,
    key: String,
    secret: String,
}

/// The LiveKit to test against, if one is configured.
fn livekit() -> Option<LiveKitEnv> {
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let url = var("YAPP_TEST_LIVEKIT_URL")?;
    let api_url = var("YAPP_TEST_LIVEKIT_API_URL").unwrap_or_else(|| url.replacen("ws", "http", 1));
    Some(LiveKitEnv {
        url,
        api_url,
        key: var("YAPP_TEST_LIVEKIT_KEY").expect("YAPP_TEST_LIVEKIT_KEY with the URL"),
        secret: var("YAPP_TEST_LIVEKIT_SECRET").expect("YAPP_TEST_LIVEKIT_SECRET with the URL"),
    })
}

async fn eventually<F, Fut>(mut check: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let deadline = Instant::now() + T;
    while Instant::now() < deadline {
        if check().await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    false
}

/// `who` has stayed quiet to `ear` for a while, after `since`.
async fn goes_quiet(ear: &Ear, who: UserId, since: Instant) -> bool {
    // Audio already on its way still arrives for a moment.
    const SETTLE: Duration = Duration::from_millis(400);
    eventually(|| async {
        let quiet_from = Instant::now() - SETTLE;
        quiet_from > since && !ear.loud_since(who, quiet_from)
    })
    .await
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn two_people_hear_each_other_and_mute_deafen_leave_and_drops_act_on_it(pool: PgPool) {
    let Some(lk) = livekit() else {
        eprintln!(
            "skipped: set YAPP_TEST_LIVEKIT_URL, YAPP_TEST_LIVEKIT_KEY and \
             YAPP_TEST_LIVEKIT_SECRET to run against a LiveKit (see this file's header)"
        );
        return;
    };
    let media = Arc::new(
        LiveKit::new(LiveKitConfig {
            public_url: lk.url.clone(),
            api_url: lk.api_url.clone(),
            api_key: lk.key.clone(),
            api_secret: ApiSecret::new(lk.secret.clone()),
        })
        .unwrap(),
    );
    assert!(
        media.revokes_tokens().await.unwrap(),
        "LiveKit must run with token_revocation on (tests/livekit.yaml)"
    );
    let s = seed_basic_with_hash(&pool, &hash_password(PW).unwrap()).await;
    let config = Config {
        media: Some(media.clone()),
        ..Config::default()
    };
    let srv = spawn(
        AppState::with_config(pool, config),
        "127.0.0.1:0".parse().unwrap(),
    )
    .await
    .unwrap();
    let origin = Url::parse(&format!("http://{}", srv.addr)).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let sign_in = |user: &'static str, hz: f64, ear: &Arc<Ear>| {
        let engine = LiveKitEngine::headless(Headless {
            say: Headless::tone(hz),
            hear: Some(ear.hear()),
        });
        let config = ClientConfig {
            call_engine: Some(Arc::new(engine)),
            ..ClientConfig::new(origin.clone(), dir.path().join(user))
        };
        async move {
            let c = ClientHandle::login(config, user, PW).await.unwrap();
            assert!(eventually(|| async { c.connection() == ConnectionState::Online }).await);
            c
        }
    };
    let (alice_hears, bob_hears) = (Arc::new(Ear::default()), Arc::new(Ear::default()));
    let alice = sign_in("alice", 440.0, &alice_hears).await;
    let bob = sign_in("bob", 660.0, &bob_hears).await;
    let lounge = alice
        .create_channel(s.ws_a, "lounge", ChannelKind::Public, ChannelMedium::Voice)
        .await
        .unwrap();
    // bob's device reconnects for the new channel: join once it's back.
    assert!(eventually(|| async { bob.join_voice(lounge).await.is_ok() }).await);
    alice.join_voice(lounge).await.unwrap();
    let connected = |c: &ClientHandle| c.call_state() == CallState::Connected;
    assert!(eventually(|| async { connected(&alice) && connected(&bob) }).await);

    // Each hears the other's tone.
    let start = Instant::now();
    let pitch = |ear: &Arc<Ear>, who: UserId, hz: f64| {
        let ear = ear.clone();
        move || {
            let ear = ear.clone();
            async move { ear.tone_of(who).is_some_and(|f| (f - hz).abs() < 5.0) }
        }
    };
    assert!(
        eventually(pitch(&bob_hears, s.alice, 440.0)).await,
        "bob hears 440 Hz"
    );
    assert!(
        eventually(pitch(&alice_hears, s.bob, 660.0)).await,
        "alice hears 660 Hz"
    );
    eprintln!("both heard each other {:?} after joining", start.elapsed());

    // How the call is doing, measured on the real connection: the round trip, both
    // ways' bitrate, the codec, and the other person by name.
    let measured = |c: &ClientHandle, other: UserId| {
        let flowing = |b: Option<u32>| b.is_some_and(|b| b > 0);
        c.call_stats().is_some_and(|s| {
            s.round_trip.is_some()
                && flowing(s.sent_bitrate)
                && flowing(s.received.bitrate)
                && s.received.jitter.is_some()
                && s.received.loss.is_some()
                && s.codec.is_some()
                && s.people
                    .iter()
                    .any(|p| p.user == other && flowing(p.reception.bitrate))
        })
    };
    assert!(
        eventually(|| async { measured(&alice, s.bob) && measured(&bob, s.alice) }).await,
        "the call is measured: {:?}",
        alice.call_stats()
    );
    eprintln!("{}", alice.call_report());
    let speaking = || async { bob.is_speaking(s.alice) && alice.is_speaking(s.bob) };
    assert!(eventually(speaking).await, "and see each other speaking");

    // Mute stops sending; unmute brings it back on the same call.
    alice.set_self_mute(true).await.unwrap();
    assert!(
        goes_quiet(&bob_hears, s.alice, Instant::now()).await,
        "muted: bob hears nothing"
    );
    let not_speaking = || async { !bob.is_speaking(s.alice) };
    assert!(eventually(not_speaking).await, "nor sees alice speaking");
    let unmuted = Instant::now();
    alice.set_self_mute(false).await.unwrap();
    assert!(eventually(|| async { bob_hears.loud_since(s.alice, unmuted) }).await);

    // Deafen: bob hears nobody, and is muted too.
    bob.set_self_deaf(true).await.unwrap();
    let deafened = Instant::now();
    assert!(
        goes_quiet(&bob_hears, s.alice, deafened).await,
        "deafened: bob hears nothing"
    );
    assert!(
        goes_quiet(&alice_hears, s.bob, deafened).await,
        "and says nothing"
    );
    let undeafened = Instant::now();
    bob.set_self_deaf(false).await.unwrap();
    assert!(eventually(|| async { bob_hears.loud_since(s.alice, undeafened) }).await);
    assert!(eventually(|| async { alice_hears.loud_since(s.bob, undeafened) }).await);

    // A dropped call (here: LiveKit takes alice out, as for a lost connection, while
    // her seat stays) comes back with a fresh pass.
    let dropped = Instant::now();
    media.evict(&Occupant::of(s.alice, lounge)).await.unwrap();
    assert!(
        eventually(|| async { alice.call_state() != CallState::Connected }).await,
        "alice's call notices"
    );
    assert!(
        eventually(|| async {
            connected(&alice) && bob_hears.loud_since(s.alice, dropped + Duration::from_millis(500))
        })
        .await,
        "and comes back"
    );
    eprintln!("back {:?} after the drop", dropped.elapsed());

    // Leaving hangs up: bob stops hearing alice.
    alice.leave_voice().await.unwrap();
    let left = Instant::now();
    assert!(eventually(|| async { alice.call_state() == CallState::Idle }).await);
    assert!(goes_quiet(&bob_hears, s.alice, left).await);

    bob.leave_voice().await.unwrap();
    alice.shutdown().await;
    bob.shutdown().await;
    srv.shutdown().await.unwrap();
}
