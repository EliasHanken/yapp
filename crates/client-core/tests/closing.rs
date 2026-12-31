//! A client that's closed or signed out of waits for every task it started, so each of them
//! ends at once, whatever the connection or a call is doing: otherwise signing out never
//! returns, and what it should delete stays on this computer. A new task that `ClientHandle`
//! starts is held to this here without being named; one with waits of its own needs its
//! moment added to [`Moment`].
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, PW, eventually};
use url::Url;
use yapp_client_core::call::{
    AudioDeviceLists, BoxFuture, CallControls, CallEngine, CallError, CallEvents, Connected,
    DeviceSelection, MediaPass, PersonVolumes,
};
use yapp_client_core::{ClientConfig, ClientHandle, ConnectionState, LeftHere};
use yapp_domain::{ChannelKind, ChannelMedium};
use yapp_protocol::http::MediaEngine;
use yapp_server::media::{Credential, MediaBackend, Occupant, Pass, Present};

const T: Duration = support::PATIENCE;

/// An engine without devices that starts what it's asked and never finishes.
#[derive(Debug, Default)]
struct Slow {
    getting_ready: AtomicU32,
    connecting: AtomicU32,
}

impl CallEngine for Slow {
    fn kind(&self) -> MediaEngine {
        MediaEngine::LiveKit
    }

    fn audio_devices(&self) -> BoxFuture<'_, Result<AudioDeviceLists, CallError>> {
        Box::pin(async { Ok(AudioDeviceLists::default()) })
    }

    fn get_ready(&self) -> BoxFuture<'static, ()> {
        self.getting_ready.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::pending())
    }

    fn connect(
        &self,
        _: MediaPass,
        _: CallControls,
        _: PersonVolumes,
        _: DeviceSelection,
        _: CallEvents,
    ) -> BoxFuture<'_, Result<Connected, CallError>> {
        self.connecting.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::pending())
    }
}

/// A media server that lets anyone in, and has nobody.
#[derive(Debug)]
struct Open;

impl MediaBackend for Open {
    fn engine(&self) -> MediaEngine {
        MediaEngine::LiveKit
    }

    fn admit(&self, _: &Pass) -> Credential {
        Credential {
            url: "wss://media.example.test".into(),
            token: "pass".into(),
        }
    }

    fn admit_speaker(&self, _: &yapp_server::media::SpeakerPass) -> Credential {
        unreachable!("no bot plays here")
    }

    fn occupants(&self) -> yapp_server::media::BoxFuture<'_, anyhow::Result<Vec<Present>>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn restrict<'a>(
        &'a self,
        _: &'a Occupant,
        _: &'a yapp_server::media::MaySend,
    ) -> yapp_server::media::BoxFuture<'a, anyhow::Result<Option<yapp_server::media::Connection>>>
    {
        Box::pin(async { Ok(None) })
    }

    fn evict<'a>(
        &'a self,
        _: &'a Occupant,
    ) -> yapp_server::media::BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }
}

/// When a client is closed.
#[derive(Debug, Clone, Copy)]
enum Moment {
    /// Its session was ended elsewhere: the first request is refused, and it never gets
    /// online.
    SessionEnded,
    /// The server was never there.
    NeverThere,
    /// The server takes connections and says nothing.
    Silent,
    /// A second after it came online.
    JustOnline,
    /// The engine is getting ready, some seconds later.
    GettingReady,
    /// The connection was there, and is lost.
    Lost,
    /// A call is connecting.
    Calling,
}

const MOMENTS: [Moment; 7] = [
    Moment::SessionEnded,
    Moment::NeverThere,
    Moment::Silent,
    Moment::JustOnline,
    Moment::GettingReady,
    Moment::Lost,
    Moment::Calling,
];

/// Alice signs in and closes the app.
async fn signs_in(config: ClientConfig) {
    let alice = ClientHandle::login(config, "alice", PW, None).await;
    assert!(ends(alice.unwrap().shutdown()).await.is_some(), "closing");
}

/// What `closing` comes to, or `None` if it doesn't end: a test fails then, and never hangs.
async fn ends<O>(closing: impl Future<Output = O>) -> Option<O> {
    tokio::time::timeout(T, closing).await.ok()
}

/// Alice's saved session opened again, as the app does when it starts, at `moment`.
async fn alice_at(moment: Moment, env: &Env, name: &str) -> (ClientHandle, FaultProxy) {
    let proxy = FaultProxy::start(env.addr).await;
    let engine = Arc::new(Slow::default());
    let origin = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        // Signing out tells the server first: that much it may wait for.
        request_timeout: Duration::from_secs(2),
        ..env.config(origin, name)
    };
    signs_in(ClientConfig {
        request_timeout: Duration::from_secs(30),
        call_engine: None,
        ..config.clone()
    })
    .await;
    match moment {
        Moment::SessionEnded => {
            let ended = "UPDATE sessions SET revoked_at = now() WHERE revoked_at IS NULL";
            sqlx::query(ended).execute(&env.pool).await.unwrap();
        }
        Moment::NeverThere => proxy.set_accepting(false),
        Moment::Silent => proxy.set_blackhole_downstream(true),
        _ => {}
    }
    let alice = ClientHandle::restore(config).await.unwrap().unwrap();
    let becomes = async |state: fn(&ConnectionState) -> bool| {
        let there = eventually(T, || async { state(&alice.connection()) }).await;
        assert!(there, "{moment:?}: {:?}", alice.connection());
    };
    match moment {
        Moment::SessionEnded => becomes(|s| *s == ConnectionState::AuthExpired).await,
        Moment::NeverThere | Moment::Silent => {
            tokio::time::sleep(Duration::from_millis(500)).await;
            assert_ne!(alice.connection(), ConnectionState::Online);
        }
        _ => becomes(|s| *s == ConnectionState::Online).await,
    }
    let begun = async |count: &AtomicU32| {
        let begun = eventually(T, || async { count.load(Ordering::SeqCst) > 0 }).await;
        assert!(begun, "{moment:?}");
    };
    match moment {
        Moment::JustOnline => tokio::time::sleep(Duration::from_secs(1)).await,
        Moment::GettingReady => begun(&engine.getting_ready).await,
        Moment::Lost => {
            proxy.set_accepting(false);
            proxy.cut_all().await;
            becomes(|s| *s != ConnectionState::Online).await;
        }
        Moment::Calling => {
            let room =
                (alice.create_channel(env.s.ws_a, name, ChannelKind::Public, ChannelMedium::Voice))
                    .await
                    .unwrap();
            alice.join_voice(room).await.unwrap();
            begun(&engine.connecting).await;
        }
        _ => {}
    }
    (alice, proxy)
}

async fn env(pool: PgPool) -> Env {
    let config = yapp_server::app::Config {
        media: Some(Arc::new(Open)),
        ..support::server_config()
    };
    Env::with_config(pool, config).await
}

/// What's kept of an account in `dir`: not the locks, which are empty.
fn kept(dir: &Path) -> Vec<String> {
    let mut kept = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            kept.extend(self::kept(&path));
        } else if std::fs::metadata(&path).unwrap().len() > 0 {
            kept.push(path.display().to_string());
        }
    }
    kept
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn signing_out_ends_and_leaves_nothing_whatever_goes_on(pool: PgPool) {
    let env = env(pool).await;
    let mut stuck = Vec::new();
    for moment in MOMENTS {
        let name = format!("out-{moment:?}");
        let (alice, _proxy) = alice_at(moment, &env, &name).await;
        let dir = env.dir.path().join(&name);
        assert!(!kept(&dir).is_empty(), "{moment:?}: nothing to delete");
        let Some(left) = ends(alice.logout()).await else {
            stuck.push((moment, kept(&dir).len()));
            continue;
        };
        assert_eq!(left.unwrap(), LeftHere::Nothing, "{moment:?}");
        assert_eq!(kept(&dir), Vec::<String>::new(), "{moment:?}");
    }
    assert!(stuck.is_empty(), "never out, with files left: {stuck:?}");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn closing_ends_whatever_goes_on(pool: PgPool) {
    let env = env(pool).await;
    let mut stuck = Vec::new();
    for moment in MOMENTS {
        let (alice, _proxy) = alice_at(moment, &env, &format!("close-{moment:?}")).await;
        if ends(alice.shutdown()).await.is_none() {
            stuck.push(moment);
        }
    }
    assert!(stuck.is_empty(), "never closed: {stuck:?}");
}

/// A session that ran out is signed out of without a client being opened, so there's no
/// task to wait for.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_session_that_ran_out_starts_nothing_to_wait_for(pool: PgPool) {
    let env = env(pool).await;
    let engine = Arc::new(Slow::default());
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        ..env.config(env.origin(), "ran-out")
    };
    signs_in(ClientConfig {
        call_engine: None,
        ..config.clone()
    })
    .await;
    let folder = yapp_client_core::paths::instance_dir(&config.data_dir, &config.server_origin);
    let session = folder.join("session.token");
    let saved = std::fs::read_to_string(&session).unwrap();
    let mut saved: serde_json::Value = serde_json::from_str(&saved).unwrap();
    saved["expires_at"] = "2020-01-01T00:00:00Z".into();
    std::fs::write(&session, saved.to_string()).unwrap();

    let dir = config.data_dir.clone();
    let left = ends(ClientHandle::logout_ended(config)).await;
    let left = left.expect("still signing out").unwrap();
    assert_eq!(left, Some(LeftHere::Nothing));
    assert_eq!(kept(&dir), Vec::<String>::new());
    assert_eq!(engine.getting_ready.load(Ordering::SeqCst), 0);
}
