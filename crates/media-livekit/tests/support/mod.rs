//! What this crate's tests against a real LiveKit share: the LiveKit to use, YAPP's
//! server minting passes for it, people signed in with headless audio, and an [`Ear`]
//! for what each of them hears. How to run a LiveKit for them is at the top of
//! tests/calls.rs.
#![allow(dead_code)] // Each test binary uses part of it.

pub mod camera_rig;
pub mod netem;
pub mod onset;
pub mod relay;
pub mod tone;

use std::collections::HashMap;
use std::future::Future;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sqlx::PgPool;
use url::Url;
use yapp_client_core::call::{CallState, NoiseSuppression};
use yapp_client_core::{ClientConfig, ClientHandle, ConnectionState};
use yapp_domain::{ChannelKind, ChannelMedium, UserId};
use yapp_media_livekit::capture::{ScreenSource, TestScreens};
use yapp_media_livekit::{Headless, LiveKitEngine, Pace, SAMPLE_RATE, Say};
use yapp_protocol::version::VOICE_ASIDE;
use yapp_server::app::{AppState, Config, RunningServer, spawn};
use yapp_server::auth::hash_password;
use yapp_server::media::livekit::{ApiSecret, LiveKit, LiveKitConfig};
use yapp_server::testing::{Seeded, add_member, insert_user, seed_basic_with_hash};

pub const PW: &str = "pw-livekit-123";
/// Real connections over loopback: generous, for slow CI machines.
pub const T: Duration = Duration::from_secs(20);
/// A sample louder than this is the tone, not silence or comfort noise.
pub const LOUD: u16 = 2_000;
/// What the ear keeps of each person, to measure the tone.
const KEEP: usize = SAMPLE_RATE as usize / 2;
/// More of what is heard than this is the tone you listen for: it's that person you
/// hear, and not someone else or noise.
const TONE: f64 = 0.5;

pub struct LiveKitEnv {
    pub url: String,
    pub api_url: String,
    pub key: String,
    pub secret: String,
}

/// The LiveKit to test against, if one is configured; says so when it isn't.
pub fn livekit() -> Option<LiveKitEnv> {
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let Some(url) = var("YAPP_TEST_LIVEKIT_URL") else {
        eprintln!(
            "skipped: set YAPP_TEST_LIVEKIT_URL, YAPP_TEST_LIVEKIT_KEY and \
             YAPP_TEST_LIVEKIT_SECRET to run against a LiveKit (see tests/calls.rs's header)"
        );
        return None;
    };
    let api_url = var("YAPP_TEST_LIVEKIT_API_URL").unwrap_or_else(|| url.replacen("ws", "http", 1));
    Some(LiveKitEnv {
        url,
        api_url,
        key: var("YAPP_TEST_LIVEKIT_KEY").expect("YAPP_TEST_LIVEKIT_KEY with the URL"),
        secret: var("YAPP_TEST_LIVEKIT_SECRET").expect("YAPP_TEST_LIVEKIT_SECRET with the URL"),
    })
}

/// Whether `check` comes true within [`T`].
pub async fn eventually<F, Fut>(check: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    within(T, check).await
}

/// Whether `check` comes true within `limit`.
pub async fn within<F, Fut>(limit: Duration, check: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    poll(limit, Duration::from_millis(25), check).await
}

/// Whether `check`, which measures tones, comes true within [`T`]. Measuring takes a
/// few milliseconds and runs on the test's one thread, beside the tasks that must send
/// a frame every 10 ms: so it is asked less often.
pub async fn heard_eventually<F, Fut>(check: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    poll(T, Duration::from_millis(100), check).await
}

async fn poll<F, Fut>(limit: Duration, every: Duration, mut check: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if check().await {
            return true;
        }
        tokio::time::sleep(every).await;
    }
    false
}

/// What one participant hears from each other one.
#[derive(Default)]
pub struct Ear {
    by: Mutex<HashMap<String, Heard>>,
}

#[derive(Default)]
struct Heard {
    last_loud: Option<Instant>,
    /// When each loud stretch began (loud after a tenth of a second without).
    onsets: Vec<Instant>,
    /// The last half second, oldest first.
    recent: Vec<i16>,
}

impl Ear {
    pub fn new() -> Arc<Ear> {
        Arc::default()
    }

    pub fn hear(self: &Arc<Self>) -> yapp_media_livekit::Hear {
        let ear = self.clone();
        Arc::new(move |who: &str, samples: &[i16]| {
            let mut by = ear.by.lock().unwrap();
            let heard = by.entry(who.to_owned()).or_default();
            if samples.iter().any(|s| s.unsigned_abs() > LOUD) {
                let now = Instant::now();
                if heard
                    .last_loud
                    .is_none_or(|at| now - at > Duration::from_millis(100))
                {
                    heard.onsets.push(now);
                }
                heard.last_loud = Some(now);
            }
            heard.recent.extend_from_slice(samples);
            let extra = heard.recent.len().saturating_sub(KEEP);
            heard.recent.drain(..extra);
        })
    }

    /// Whether `who` was heard loud after `since`.
    pub fn loud_since(&self, who: UserId, since: Instant) -> bool {
        let by = self.by.lock().unwrap();
        by.get(&who.to_string())
            .and_then(|h| h.last_loud)
            .is_some_and(|at| at > since)
    }

    /// When `who` was first heard loud at or after `since`, after a tenth of a second
    /// without.
    pub fn onset_after(&self, who: UserId, since: Instant) -> Option<Instant> {
        let by = self.by.lock().unwrap();
        let heard = by.get(&who.to_string())?;
        heard.onsets.iter().copied().find(|at| *at >= since)
    }

    /// How much of the last half second from `who` is a tone at `hz` (see
    /// [`tone::tone_share`]); `None` before half a second of them was heard.
    pub fn tone_share(&self, who: UserId, hz: f64) -> Option<f64> {
        // Measured outside the lock: the call's audio tasks hand frames in through it.
        let recent = {
            let by = self.by.lock().unwrap();
            by.get(&who.to_string())?.recent.clone()
        };
        (recent.len() >= KEEP).then(|| tone::tone_share(&recent, hz))
    }

    /// How loud the last half second from `who` was, in dB below full scale (RMS);
    /// `None` before half a second of them was heard.
    pub fn level(&self, who: UserId) -> Option<f64> {
        let by = self.by.lock().unwrap();
        let recent = &by.get(&who.to_string())?.recent;
        if recent.len() < KEEP {
            return None;
        }
        let power = recent.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / KEEP as f64;
        Some(10.0 * (power.max(1.0) / f64::from(i16::MAX).powi(2)).log10())
    }

    /// Whether `who` is heard now, saying their tone at `hz`.
    pub fn hears_tone(&self, who: UserId, hz: f64) -> bool {
        self.tone_share(who, hz).is_some_and(|share| share > TONE)
    }
}

/// `who` has stayed quiet to `ear` for a while, after `since`.
pub async fn goes_quiet(ear: &Ear, who: UserId, since: Instant) -> bool {
    // Audio already on its way still arrives for a moment.
    const SETTLE: Duration = Duration::from_millis(400);
    eventually(|| async {
        let quiet_from = Instant::now() - SETTLE;
        quiet_from > since && !ear.loud_since(who, quiet_from)
    })
    .await
}

async fn serve(pool: &PgPool, media: &Arc<LiveKit>, addr: SocketAddr) -> RunningServer {
    let config = Config {
        media: Some(media.clone()),
        ..Config::default()
    };
    spawn(AppState::with_config(pool.clone(), config), addr)
        .await
        .unwrap()
}

/// YAPP's server with LiveKit as its media server, and workspace A to call in.
pub struct Stack {
    pub media: Arc<LiveKit>,
    pub pool: PgPool,
    /// alice and bob are in workspace A.
    pub s: Seeded,
    /// `None` while it's stopped.
    srv: Option<RunningServer>,
    origin: Url,
    dir: tempfile::TempDir,
    password_hash: String,
}

/// Someone signed in on their own device, saying a tone and listening.
pub struct Person {
    pub name: &'static str,
    pub id: UserId,
    pub hz: f64,
    pub client: ClientHandle,
    pub ear: Arc<Ear>,
}

impl Stack {
    pub async fn start(pool: PgPool, lk: &LiveKitEnv) -> Stack {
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
        let password_hash = hash_password(PW).unwrap();
        let s = seed_basic_with_hash(&pool, &password_hash).await;
        let srv = serve(&pool, &media, "127.0.0.1:0".parse().unwrap()).await;
        Stack {
            media,
            pool,
            s,
            origin: Url::parse(&format!("http://{}", srv.addr)).unwrap(),
            srv: Some(srv),
            dir: tempfile::tempdir().unwrap(),
            password_hash,
        }
    }

    /// The server stops, as on a deploy. LiveKit goes on.
    pub async fn stop_server(&mut self) {
        self.srv.take().unwrap().shutdown().await.unwrap();
    }

    /// The server starts again where it was.
    pub async fn start_server(&mut self) {
        let addr = self.origin.socket_addrs(|| None).unwrap()[0];
        self.srv = Some(serve(&self.pool, &self.media, addr).await);
    }

    /// `name` in workspace A: alice and bob are seeded there, anyone else is added.
    pub async fn member(&self, name: &'static str) -> UserId {
        match name {
            "alice" => self.s.alice,
            "bob" => self.s.bob,
            _ => {
                let id = insert_user(&self.pool, name, &self.password_hash).await;
                add_member(&self.pool, self.s.ws_a, id, "member").await;
                id
            }
        }
    }

    /// Signs `name` in on a device of their own that says a tone at `hz`.
    pub async fn sign_in(&self, name: &'static str, hz: f64) -> Person {
        self.sign_in_saying(name, hz, Headless::tone(hz)).await
    }

    /// Signs `name` in on a device of their own that says `say` (a tone at `hz`, at
    /// least now and then). Noise suppression is off: Strong takes a steady tone for
    /// noise, and the tests that listen for tones measure the call, not suppression.
    pub async fn sign_in_saying(&self, name: &'static str, hz: f64, say: Say) -> Person {
        self.sign_in_with(name, hz, say, NoiseSuppression::Off)
            .await
    }

    /// Signs `name` in on a device of their own that says `say`, with `noise`
    /// suppression.
    pub async fn sign_in_with(
        &self,
        name: &'static str,
        hz: f64,
        say: Say,
        noise: NoiseSuppression,
    ) -> Person {
        self.sign_in_device(name, hz, say, noise, None).await
    }

    /// Signs `name` in on a device of their own that says a tone at `hz` and shares
    /// from `screens`.
    pub async fn sign_in_sharing(
        &self,
        name: &'static str,
        hz: f64,
        screens: Arc<dyn ScreenSource>,
    ) -> Person {
        let say = Headless::tone(hz);
        self.sign_in_device(name, hz, say, NoiseSuppression::Off, Some(screens))
            .await
    }

    /// Signs `name` in on a device of their own that says `say` (with `hz` in it) and
    /// shares from `screens`.
    pub async fn sign_in_sharing_saying(
        &self,
        name: &'static str,
        hz: f64,
        say: Say,
        screens: Arc<dyn ScreenSource>,
    ) -> Person {
        self.sign_in_device(name, hz, say, NoiseSuppression::Off, Some(screens))
            .await
    }

    async fn sign_in_device(
        &self,
        name: &'static str,
        hz: f64,
        say: Say,
        noise: NoiseSuppression,
        screens: Option<Arc<dyn ScreenSource>>,
    ) -> Person {
        let id = self.member(name).await;
        let ear = Ear::new();
        let mut engine = LiveKitEngine::headless(Headless {
            say,
            hear: Some(ear.hear()),
            pace: Pace::Queued,
        });
        if let Some(screens) = screens {
            engine = engine.with_screens(screens);
        }
        let config = ClientConfig {
            call_engine: Some(Arc::new(engine)),
            ..ClientConfig::new(self.origin.clone(), self.device(name))
        };
        let client = ClientHandle::login(config, name, PW, None).await.unwrap();
        client.set_noise_suppression(noise);
        assert!(eventually(|| async { client.connection() == ConnectionState::Online }).await);
        Person {
            name,
            id,
            hz,
            client,
            ear,
        }
    }

    /// Signs `name` in on a device that says nothing, can share what is drawn
    /// ([`TestScreens`]), and gives `share_ear` what it plays of others' shares.
    pub async fn sign_in_listening(
        &self,
        name: &'static str,
        share_ear: yapp_media_livekit::Hear,
    ) -> Person {
        let id = self.member(name).await;
        let ear = Ear::new();
        let engine = LiveKitEngine::headless(Headless {
            say: Arc::new(|_, samples| samples.fill(0)),
            hear: Some(ear.hear()),
            pace: Pace::Live,
        })
        .with_screens(Arc::new(TestScreens::default()))
        .with_share_ear(share_ear);
        let config = ClientConfig {
            call_engine: Some(Arc::new(engine)),
            ..ClientConfig::new(self.origin.clone(), self.device(name))
        };
        let client = ClientHandle::login(config, name, PW, None).await.unwrap();
        assert!(eventually(|| async { client.connection() == ConnectionState::Online }).await);
        let hz = 0.0;
        Person {
            name,
            id,
            hz,
            client,
            ear,
        }
    }

    /// Signs `name` in on a device that says `say` and gives `hear` each piece it plays, with
    /// an app that knows side talk, also while the one we ship leaves it out.
    pub async fn sign_in_aside(
        &self,
        name: &'static str,
        say: Say,
        hear: yapp_media_livekit::Hear,
    ) -> ClientHandle {
        let engine = LiveKitEngine::headless(Headless {
            say,
            hear: Some(hear),
            pace: Pace::Live,
        });
        let mut config = ClientConfig {
            call_engine: Some(Arc::new(engine)),
            ..ClientConfig::new(self.origin.clone(), self.device(name))
        };
        if !config.features.contains(&VOICE_ASIDE) {
            config.features.push(VOICE_ASIDE);
        }
        let client = ClientHandle::login(config, name, PW, None).await.unwrap();
        client.set_noise_suppression(NoiseSuppression::Off);
        assert!(eventually(|| async { client.connection() == ConnectionState::Online }).await);
        client
    }

    /// Where YAPP's server is.
    pub fn origin(&self) -> &Url {
        &self.origin
    }

    fn device(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// `owner` makes a voice channel in workspace A; everyone joins it and is connected.
    pub async fn everyone_joins(
        &self,
        owner: &Person,
        people: &[&Person],
    ) -> yapp_domain::ChannelId {
        let lounge = owner
            .client
            .create_channel(
                self.s.ws_a,
                "lounge",
                ChannelKind::Public,
                ChannelMedium::Voice,
            )
            .await
            .unwrap();
        for p in people {
            // Others' devices reconnect for the new channel: join once they're back.
            assert!(
                eventually(|| async { p.client.join_voice(lounge).await.is_ok() }).await,
                "{} joins",
                p.name
            );
        }
        let connected = || async {
            people
                .iter()
                .all(|p| p.client.call_state() == CallState::Connected)
        };
        assert!(eventually(connected).await, "everyone's call is up");
        lounge
    }

    pub async fn shutdown(self, people: Vec<Person>) {
        for p in people {
            let _ = p.client.leave_voice().await;
            p.client.shutdown().await;
        }
        if let Some(srv) = self.srv {
            srv.shutdown().await.unwrap();
        }
    }
}
