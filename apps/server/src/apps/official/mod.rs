//! YAPP's official apps (docs/plans/2026-12-22-official-bots.md, ADR-0016's 2026-12-22
//! amendment): the ones this program carries, and the way in for the process that runs
//! their bots (`yapp-server bots`).
//!
//! At each start, if there are any and the operator hasn't turned them off:
//!
//! 1. the server opens a listener of its own on a loopback address and a free port, for
//!    that process alone. What the process may ask is served there and **not** on the
//!    server's public address, so neither a proxy nor a server on the open internet can
//!    pass it on;
//! 2. it makes a random **start key** and writes both to a file ([`key_file`]) that only
//!    the two processes' users may read. The server keeps the key's hash, in memory;
//! 3. every token of an official app's bot from before stops working ([`registry`]), and
//!    the apps this program carries are registered.
//!
//! The process then follows the list of installations and trades the key for each one's
//! bot token ([`http`]). No person ever gets such a token.
//!
//! Whatever goes wrong here is logged and leaves the server running without official bots:
//! their apps are paused, so nobody can add or use one that nothing answers for.

pub mod http;
mod key_file;
mod registry;

use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use subtle::ConstantTimeEq as _;
use tokio::net::TcpListener;
use yapp_app_manifest::Manifest;
use yapp_app_manifest::developer::holds;
use yapp_protocol::official::{ID_PREFIX, StartKey};

use crate::app::AppState;
use crate::auth::{random_token, token_hash};
use crate::games::shipped;

/// Prefix of every start key, so a leaked one is recognizable.
const KEY_PREFIX: &str = "yapp_k_";
/// How long after it last asked the bots' process still counts as there.
const GONE_AFTER: Duration = Duration::from_secs(10);

/// What the operator and the program say about official bots.
#[derive(Debug, Clone)]
pub struct OfficialBots {
    /// Off with `--no-official-bots`.
    pub on: bool,
    /// Where the start key goes (`--bots-key-file`). None: nothing runs them here.
    pub key_file: Option<PathBuf>,
    /// The apps this program carries.
    pub carried: Vec<Manifest>,
    /// The pages of those that are a game's bot.
    pub pages: Vec<yapp_official_bots::Page>,
}

impl Default for OfficialBots {
    fn default() -> Self {
        OfficialBots {
            on: true,
            key_file: None,
            carried: Vec::new(),
            pages: Vec::new(),
        }
    }
}

impl OfficialBots {
    /// The apps in `manifests` (`yapp-app.toml` texts).
    pub fn carrying<'a>(
        manifests: impl IntoIterator<Item = &'a str>,
    ) -> anyhow::Result<Vec<Manifest>> {
        manifests
            .into_iter()
            .map(|toml| {
                let manifest = Manifest::from_toml(toml).context("an official app's manifest")?;
                anyhow::ensure!(
                    is_official_id(manifest.id().as_str()),
                    "an official app's id starts `{ID_PREFIX}`, not {}",
                    manifest.id()
                );
                Ok(manifest)
            })
            .collect()
    }

    /// The official app whose name `text` holds, or something that reads like it. The
    /// names stay taken while the bots are off.
    pub fn named_in(&self, text: &str) -> Option<&str> {
        self.carried
            .iter()
            .find(|m| holds(text, m.name()) || holds(text, m.id().last_segment()))
            .map(Manifest::name)
    }

    /// Where the start key goes, if there's anything to run here.
    fn runs(&self) -> Option<&std::path::Path> {
        (self.on && !self.carried.is_empty())
            .then_some(self.key_file.as_deref())
            .flatten()
    }
}

/// Whether `id` is one only official apps have.
pub fn is_official_id(id: &str) -> bool {
    id.starts_with(ID_PREFIX)
}

/// The bots' process, as the server knows it: by its key, and by when it last asked.
#[derive(Debug, Default)]
pub struct BotsProcess {
    /// The start key's hash; none until there's a key, and then nothing gets in.
    key_hash: OnceLock<Vec<u8>>,
    /// A process is asking now.
    asking: AtomicBool,
    last_asked: Mutex<Option<Instant>>,
    /// The operator has been told of a second process.
    told: AtomicBool,
}

impl BotsProcess {
    /// Whether `key` is this start's. Compared in constant time, though what's compared
    /// is a hash of 256 random bits.
    fn admits(&self, key: &str) -> bool {
        self.key_hash
            .get()
            .is_some_and(|hash| bool::from(hash.ct_eq(&token_hash(key))))
    }

    /// Whether the process is there: asking now, or a moment ago.
    pub fn running(&self) -> bool {
        self.asking.load(Ordering::Relaxed)
            || self
                .last_asked()
                .is_some_and(|at| at.elapsed() < GONE_AFTER)
    }

    /// Note that it's asking, until what this returns is dropped; `None` while another
    /// process is. Two would take each other's tokens for ever. A process that waits holds
    /// its place but for the moment between two requests, and one that ends gives it up at
    /// once, since its connection closes: so one that starts again finds it free.
    fn asks(&self) -> Option<Asking<'_>> {
        if self.asking.swap(true, Ordering::AcqRel) {
            if !self.told.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    "a second process for the official bots was turned away: stop one of them"
                );
            }
            return None;
        }
        Some(Asking(self))
    }

    fn last_asked(&self) -> std::sync::MutexGuard<'_, Option<Instant>> {
        self.last_asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

struct Asking<'a>(&'a BotsProcess);

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        *self.0.last_asked() = Some(Instant::now());
        self.0.asking.store(false, Ordering::Release);
    }
}

/// Get ready for the bots' process, as the module says. Called once, before the server
/// takes requests.
pub async fn start(state: &AppState) {
    let bots = &state.config.official_bots;
    let opened = match bots.runs() {
        Some(key_file) => match open(state, key_file).await {
            Ok(listener) => Some(listener),
            Err(e) => {
                tracing::error!(error = %format!("{e:#}"), "official bots can't run");
                None
            }
        },
        None => {
            tracing::info!(
                on = bots.on,
                carried = bots.carried.len(),
                "no official bots"
            );
            None
        }
    };
    if let Err(e) = registry::sync(&state.pool, &bots.carried, opened.is_some()).await {
        tracing::error!(error = %e, "official apps weren't registered: no official bots");
        return;
    }
    if let Some(listener) = opened {
        shipped::ship_all(state, shipped::AT_MOST).await;
        serve(state.clone(), listener);
    }
}

/// A listener for the process, and the key to it, written to `key_file`.
async fn open(state: &AppState, key_file: &std::path::Path) -> anyhow::Result<TcpListener> {
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .await
        .context("a loopback address for the bots' process")?;
    let start = StartKey {
        server: listener.local_addr()?,
        key: random_token(KEY_PREFIX)?,
    };
    key_file::write(key_file, &start)?;
    state
        .bots_process
        .key_hash
        .set(token_hash(&start.key))
        .map_err(|_| anyhow::anyhow!("a server starts once"))?;
    tracing::info!(server = %start.server, key_file = %key_file.display(), "ready for the official bots' process");
    Ok(listener)
}

fn serve(state: AppState, listener: TcpListener) {
    let stop = state.shutdown.clone();
    let app = crate::app::bots_router(state).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move {
        let served = axum::serve(listener, app)
            .with_graceful_shutdown(async move { stop.cancelled().await })
            .await;
        if let Err(e) = served {
            tracing::error!(error = %e, "the official bots' listener ended");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const GATHER: &str = "manifest = 1\nid = \"yapp.whos-in\"\nname = \"Who's in?\"\n\
                          version = \"1.0.0\"\nhost_api = \"^1\"\nscopes = []\n";

    #[test]
    fn only_this_starts_key_gets_in() {
        let process = BotsProcess::default();
        assert!(!process.admits(""), "no key yet: nobody");
        process.key_hash.set(token_hash("yapp_k_right")).unwrap();
        assert!(process.admits("yapp_k_right"));
        for wrong in ["", "yapp_k_", "yapp_k_wrong", "yapp_k_right "] {
            assert!(!process.admits(wrong), "{wrong:?}");
        }
        assert!(!format!("{process:?}").contains("right"));
    }

    #[test]
    fn it_runs_while_it_asks_and_a_moment_after() {
        let process = BotsProcess::default();
        assert!(!process.running());
        let asking = process.asks().unwrap();
        assert!(process.running());
        assert!(process.asks().is_none(), "one at a time");
        assert!(process.asks().is_none(), "nor does being refused free it");
        drop(asking);
        assert!(process.asks().is_some());
        assert!(process.running());
        *process.last_asked() = Instant::now().checked_sub(GONE_AFTER);
        assert!(!process.running());
    }

    #[test]
    fn an_official_bots_name_and_its_lookalikes_are_taken() {
        let bots = OfficialBots {
            carried: OfficialBots::carrying([GATHER]).unwrap(),
            ..OfficialBots::default()
        };
        for taken in [
            "Who's in?",
            "WHOS IN",
            "Whо’s in",
            "who's in? 2",
            "whos-in",
            "𝐖𝐡𝐨'𝐬 𝐢𝐧?",
            "Ⓦⓗⓞ’ⓢ ⓘⓝ",
        ] {
            assert_eq!(bots.named_in(taken), Some("Who's in?"), "{taken}");
        }
        for free in ["Polls", "Who", "in"] {
            assert_eq!(bots.named_in(free), None, "{free}");
        }
    }

    #[test]
    fn a_program_carries_only_ids_of_yapps_own() {
        let theirs = GATHER.replace("yapp.", "com.example.");
        assert!(OfficialBots::carrying([theirs.as_str()]).is_err());
    }
}
