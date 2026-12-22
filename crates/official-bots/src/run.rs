//! The process: one bot for each installation of an official app, for as long as it's
//! there.
//!
//! It holds nothing that outlives it. When the server restarts, its key and every token
//! are worthless: the process drops its bots, reads the new key file and starts again.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::task::JoinHandle;
use yapp_bot::gateway;
use yapp_domain::InstallationId;

use crate::OfficialBot;
use crate::server::Server;

/// How the process waits.
#[derive(Debug, Clone)]
pub struct Options {
    /// The first wait after something went wrong; it doubles up to `max_backoff`.
    pub min_backoff: Duration,
    /// The longest wait before trying the server again.
    pub max_backoff: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            min_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(60),
        }
    }
}

/// The longest wait before reading the key file again: the server may be back any moment,
/// and looking costs nothing.
const MAX_SERVER_WAIT: Duration = Duration::from_secs(5);

/// Run `bots` for the server that writes `key_file`, for ever. Returns only if there are
/// none to run.
pub async fn run(bots: &'static [OfficialBot], key_file: &Path, options: Options) {
    if bots.is_empty() {
        tracing::info!("this version comes with no official bots: nothing to run");
        return;
    }
    let mut wait = Wait::new(
        options.min_backoff,
        options.max_backoff.min(MAX_SERVER_WAIT),
    );
    loop {
        let started = Instant::now();
        let Err(e) = follow(bots, key_file, &options).await;
        // The bots stopped with `follow`: the server they spoke to is gone.
        let wait = wait.after(started.elapsed());
        tracing::info!(error = %format!("{e:#}"), wait_ms = wait.as_millis() as u64, "waiting for the server");
        tokio::time::sleep(wait).await;
    }
}

/// Follow one start of the server: run a bot for each installation it lists, until it
/// stops answering or refuses the key.
async fn follow(
    bots: &'static [OfficialBot],
    key_file: &Path,
    options: &Options,
) -> anyhow::Result<std::convert::Infallible> {
    let server = Arc::new(Server::from_file(key_file)?);
    let mut running: HashMap<InstallationId, Running> = HashMap::new();
    let mut rev: Option<String> = None;
    loop {
        let list = server.installations(rev.as_deref()).await?;
        if rev.as_ref() == Some(&list.rev) {
            continue;
        }
        running.retain(|id, _| list.installations.iter().any(|i| i.id == *id));
        for installation in list.installations {
            // One this program doesn't carry: the server is a newer one, mid-upgrade.
            let Some(bot) = bots.iter().find(|b| b.id == installation.app) else {
                continue;
            };
            running.entry(installation.id).or_insert_with(|| {
                Running(tokio::spawn(keep(
                    Arc::clone(&server),
                    bot,
                    installation.id,
                    options.clone(),
                )))
            });
        }
        tracing::info!(bots = running.len(), "running the official bots");
        rev = Some(list.rev);
    }
}

/// A bot's task, stopped when dropped.
struct Running(JoinHandle<()>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Keep `installation`'s bot running: with a new token each time the one before stopped
/// working (disabled and enabled again, say), waiting longer each time it won't.
async fn keep(
    server: Arc<Server>,
    bot: &'static OfficialBot,
    installation: InstallationId,
    options: Options,
) {
    let mut wait = Wait::new(options.min_backoff, options.max_backoff);
    loop {
        let started = Instant::now();
        let ended = match server.client(installation).await {
            Ok(client) => {
                let gateway = gateway::Options {
                    min_backoff: options.min_backoff,
                    max_backoff: options.max_backoff,
                    ..gateway::Options::default()
                };
                match gateway::run(Arc::new((bot.build)(client)), gateway).await {
                    Ok(()) => "it ended".to_owned(),
                    Err(e) => e.to_string(),
                }
            }
            Err(e) => format!("no token: {e:#}"),
        };
        let wait = wait.after(started.elapsed());
        tracing::info!(%installation, app = bot.id, why = ended, wait_ms = wait.as_millis() as u64, "a bot stopped");
        tokio::time::sleep(wait).await;
    }
}

/// Waits that double up to a cap, and start over after something ran for a while.
#[derive(Debug)]
struct Wait {
    min: Duration,
    max: Duration,
    next: Duration,
}

impl Wait {
    fn new(min: Duration, max: Duration) -> Wait {
        Wait {
            min,
            max: max.max(min),
            next: min,
        }
    }

    /// How long to wait after a try that lasted `ran`.
    fn after(&mut self, ran: Duration) -> Duration {
        if ran > self.max {
            self.next = self.min;
        }
        let wait = self.next;
        self.next = (self.next * 2).min(self.max);
        wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_double_to_a_cap_and_start_over_after_a_good_run() {
        let s = Duration::from_secs;
        let mut wait = Wait::new(s(1), s(5));
        let waits: Vec<u64> = (0..5).map(|_| wait.after(s(0)).as_secs()).collect();
        assert_eq!(waits, [1, 2, 4, 5, 5]);
        assert_eq!(wait.after(s(6)), s(1));
    }

    #[tokio::test]
    async fn with_no_bots_it_ends_at_once() {
        run(&[], Path::new("/nowhere"), Options::default()).await;
    }
}
