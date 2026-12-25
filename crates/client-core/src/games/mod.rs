//! Games (`games.v1`, ADR-0021): the ones the server offers, and playing one in the game
//! window, a program of its own ([`window`]).
//!
//! A game's package is kept beside the cache under its digest, and checked before it's kept.
//! What a game itself keeps is the window's to store; which stores there are, and forgetting
//! them, is in [`stores`]. Playing where others see it is in [`seats`].

pub(crate) mod seats;
mod stores;
mod window;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use yapp_domain::{GameId, UserId};
use yapp_protocol::games::{GameDto, GameKind};
pub use yapp_web_game::link::OLDEST_MACOS;
use yapp_web_game::link::{Ask, End, Play, Start};
use yapp_web_game::package;
use yapp_web_game::page::RULES;

use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::error::{ClientError, Result};

pub use window::GameWindow;

/// The server's games by name, those this app can play.
pub type GameList = Arc<Vec<GameDto>>;

/// How it goes with a game on this device ([`ClientHandle::game_now`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GameNow {
    #[default]
    Closed,
    /// Its package is on the way.
    Fetching,
    /// Its window is.
    Opening,
    Open,
    /// It ended, and not because somebody closed it.
    Stopped(GameStop),
}

impl GameNow {
    /// Whether it's there or on its way.
    pub fn is_on(self) -> bool {
        matches!(self, GameNow::Fetching | GameNow::Opening | GameNow::Open)
    }
}

/// Why a game ended by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameStop {
    /// It didn't answer for too long.
    Stuck,
    /// It took too much memory.
    TooBig,
    /// It kept too much here. It opens again only after [`ClientHandle::forget_saves`].
    TooFull,
    Crashed,
    /// This version of the system is too old for games.
    OldSystem,
    /// The system's web view isn't installed.
    NoWebView,
    /// The package couldn't be fetched, or wasn't the approved one.
    NotFetched,
    /// Its window couldn't be opened safely, or at all.
    NotOpened,
}

#[derive(Default)]
pub(crate) struct Games(Mutex<Held>);

#[derive(Default)]
struct Held {
    /// `None` until the server said.
    list: Option<Listed>,
    plays: HashMap<GameId, Playing>,
}

#[derive(Clone)]
struct Listed {
    /// Those this app can play.
    playable: GameList,
    /// All there are, of kinds this app doesn't know too: what a game kept goes only with it.
    ids: Arc<HashSet<GameId>>,
    digests: Arc<HashSet<String>>,
}

impl From<Vec<GameDto>> for Listed {
    fn from(mut games: Vec<GameDto>) -> Listed {
        let ids = games.iter().map(|game| game.id).collect();
        let digests = games.iter().map(|game| game.digest.to_string()).collect();
        games.retain(|game| game.kind == GameKind::Web);
        Listed {
            playable: Arc::new(games),
            ids: Arc::new(ids),
            digests: Arc::new(digests),
        }
    }
}

struct Playing {
    now: GameNow,
    asks: mpsc::UnboundedSender<Ask>,
    task: Option<JoinHandle<()>>,
}

impl Games {
    fn lock(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Close the windows of the games `which` says, and return once they're closed.
    async fn close(&self, which: impl Fn(&GameId) -> bool) {
        let tasks: Vec<_> = {
            let mut held = self.lock();
            let those = held.plays.iter_mut().filter(|(id, _)| which(id));
            those
                .filter_map(|(_, playing)| {
                    let _ = playing.asks.send(Ask::Leave);
                    playing.task.take()
                })
                .collect()
        };
        for task in tasks {
            let _ = task.await;
        }
    }

    /// The account is being closed here: so are its games.
    pub(crate) async fn end(&self) {
        self.close(|_| true).await;
    }
}

/// Where an account's packages and the names of its stores are, beside its cache.
fn games_dir(cache_path: &Path, user: UserId) -> PathBuf {
    cache_path.with_file_name(format!("{user}{}", stores::GAMES))
}

/// Ask for the list again: it may have changed while we weren't connected.
pub(crate) fn look_again(sh: &Arc<Shared>) {
    let sh = sh.clone();
    crate::spawning::spawn(async move {
        if let Err(e) = fetch_list(&sh).await {
            tracing::debug!(error = %e, "fetching the games failed");
        }
    });
}

async fn fetch_list(sh: &Shared) -> Result<()> {
    let games = sh.api.games().await?;
    sh.games.lock().list = Some(games.into());
    let _ = sh.events.send(ClientEvent::GamesChanged);
    Ok(())
}

/// Say how it goes with `game` from now on.
fn now(sh: &Shared, game: GameId, now: GameNow) {
    if let Some(playing) = sh.games.lock().plays.get_mut(&game) {
        playing.now = now;
    }
    sh.game_seats.game_is(game, now);
    let _ = sh.events.send(ClientEvent::GameNowChanged { game });
}

/// The package of `game`, fetched if it isn't here yet.
async fn package_of(sh: &Shared, dir: &Path, game: &GameDto) -> Result<PathBuf> {
    let path = dir.join(PACKAGES).join(game.digest.as_str());
    let fetch = async {
        let odd = || ClientError::Corrupt("the game isn't the one that was approved".into());
        let most = RULES.max_bytes;
        let bytes = sh.api.game_package(game, most).await?.ok_or_else(odd)?;
        let checking = tokio::task::spawn_blocking(move || (package::digest(&bytes), bytes));
        let (digest, bytes) = checking.await.map_err(|_| ClientError::Closed)?;
        match digest == game.digest.as_str() {
            true => Ok(bytes),
            false => Err(odd()),
        }
    };
    sh.kept_files.get(path, fetch).await
}

const PACKAGES: &str = "packages";

/// Fetch and play `game` until its window closes: how it ended.
async fn play(
    sh: &Shared,
    window: &GameWindow,
    game: &GameDto,
    mut asks: mpsc::UnboundedReceiver<Ask>,
) -> GameNow {
    let dir = games_dir(&sh.cache_path, sh.user.id);
    let package = tokio::select! {
        package = package_of(sh, &dir, game) => package,
        () = asked_to_leave(&mut asks) => return GameNow::Closed,
    };
    let package = match package {
        Ok(package) => package,
        Err(e) => {
            tracing::warn!(error = %e, "fetching a game failed");
            return GameNow::Stopped(GameStop::NotFetched);
        }
    };
    now(sh, game.id, GameNow::Opening);
    let made = window.make_store(&sh.kept_files, dir, game.id).await;
    let store = match made {
        Ok(store) => store,
        Err(e) => {
            tracing::warn!(error = %e, "no place for what a game keeps");
            return GameNow::Stopped(GameStop::NotOpened);
        }
    };
    let opened = || now(sh, game.id, GameNow::Open);
    let running = async {
        let file = tokio::fs::File::open(&package).await?;
        let start = Start::Play(Play {
            size: file.metadata().await?.len(),
            digest: game.digest.to_string(),
            name: game.name.to_string(),
            store,
            stores: window.stores(),
        });
        window::run(&window.program, &start, Some(file), asks, opened).await
    };
    let end = match running.await {
        Ok(end) => end,
        Err(e) => {
            tracing::warn!(error = %e, "the game window didn't work");
            End::Failed
        }
    };
    let stop = match end {
        End::Closed => return GameNow::Closed,
        End::Stuck => GameStop::Stuck,
        End::TooBig => GameStop::TooBig,
        End::TooFull => GameStop::TooFull,
        End::Crashed => GameStop::Crashed,
        End::OldSystem => GameStop::OldSystem,
        End::NoWebView => GameStop::NoWebView,
        End::Failed => GameStop::NotOpened,
        End::WrongPackage => {
            // Changed since it was kept: next time it's fetched again.
            if let Err(e) = tokio::fs::remove_file(&package).await {
                tracing::warn!(error = %e, "a spoilt package stays");
            }
            GameStop::NotFetched
        }
    };
    GameNow::Stopped(stop)
}

async fn asked_to_leave(asks: &mut mpsc::UnboundedReceiver<Ask>) {
    while !matches!(asks.recv().await, Some(Ask::Leave) | None) {}
}

impl ClientHandle {
    /// Whether the server has games: offer them only then, and with one on the list.
    pub fn server_has_games(&self) -> bool {
        self.shared.server_games.load(Ordering::Relaxed)
    }

    /// The server's games, as last fetched.
    pub fn games(&self) -> GameList {
        let list = self.shared.games.lock().list.clone();
        list.map(|list| list.playable).unwrap_or_default()
    }

    /// Fetch [`Self::games`] again. [`ClientEvent::GamesChanged`] says they're there.
    pub async fn fetch_games(&self) -> Result<()> {
        match self.server_has_games() {
            true => fetch_list(&self.shared).await,
            false => Err(ClientError::ServerOutdated),
        }
    }

    /// How it goes with `game` here. [`ClientEvent::GameNowChanged`] says when that changes.
    pub fn game_now(&self, game: GameId) -> GameNow {
        let held = self.shared.games.lock();
        held.plays.get(&game).map(|p| p.now).unwrap_or_default()
    }

    /// Play `game` in a window of its own, or bring that to the front if it's open. Nobody else
    /// sees that you do, also if they did before ([`Self::play_game_in`]): from this call on,
    /// and not only once it's awaited.
    pub fn play_game(
        &self,
        game: GameId,
        window: GameWindow,
    ) -> impl Future<Output = Result<()>> + Send + use<> {
        self.hide_game(game);
        let client = self.clone();
        async move { client.open_game(game, window) }
    }

    fn open_game(&self, game: GameId, window: GameWindow) -> Result<()> {
        let sh = self.shared.clone();
        let mut held = self.shared.games.lock();
        if held.plays.get(&game).is_some_and(|p| p.now.is_on()) {
            drop(held);
            self.show_game(game);
            return Ok(());
        }
        let list = held.list.as_ref().map(|list| list.playable.clone());
        let found = list.and_then(|list| list.iter().find(|g| g.id == game).cloned());
        let game = found.ok_or(ClientError::NotFound)?;
        let (asks, asked) = mpsc::unbounded_channel();
        let id = game.id;
        // The lock is held until the task is written down: it can't end before that.
        let task = crate::spawning::spawn(async move {
            let end = tokio::select! {
                end = play(&sh, &window, &game, asked) => end,
                // Dropped, the window's process is ended.
                () = sh.cancel.cancelled() => GameNow::Closed,
            };
            now(&sh, id, end);
        });
        held.plays.insert(
            id,
            Playing {
                now: GameNow::Fetching,
                asks,
                task: Some(task),
            },
        );
        drop(held);
        let _ = (self.shared.events).send(ClientEvent::GameNowChanged { game: id });
        Ok(())
    }

    /// Bring `game`'s window to the front.
    pub fn show_game(&self, game: GameId) {
        self.ask_game(game, Ask::Show);
    }

    /// Close `game`'s window.
    pub fn stop_game(&self, game: GameId) {
        self.ask_game(game, Ask::Leave);
    }

    fn ask_game(&self, game: GameId, ask: Ask) {
        if let Some(playing) = self.shared.games.lock().plays.get(&game) {
            // Nobody hears it once the window is closed.
            let _ = playing.asks.send(ask);
        }
    }

    /// Delete what this account has here of games the server took away: their windows close,
    /// then the packages go, and what the games kept. Call it when the list changed.
    pub async fn forget_gone_games(&self, window: &GameWindow) -> Result<()> {
        let Some(list) = self.shared.games.lock().list.clone() else {
            return Ok(());
        };
        self.shared.games.close(|id| !list.ids.contains(id)).await;
        (self.shared.games.lock().plays).retain(|id, _| list.ids.contains(id));
        let dir = games_dir(&self.shared.cache_path, self.shared.user.id);
        let packages = dir.join(PACKAGES);
        let tidying = self.shared.kept_files.unless_ended(move || {
            stores::keep_only(&packages, |name| list.digests.contains(name))?;
            stores::keep_only_of(&dir, &list.ids)
        });
        tidying.await?;
        window.forget_lost().await
    }

    /// Close `game` and delete what it kept here for this account. An error if that may still
    /// be there: then nothing changed.
    pub async fn forget_saves(&self, game: GameId, window: &GameWindow) -> Result<()> {
        self.shared.games.close(|id| *id == game).await;
        let dir = games_dir(&self.shared.cache_path, self.shared.user.id);
        let files = &self.shared.kept_files;
        window.forget_saves(files, dir, game).await?;
        now(&self.shared, game, GameNow::Closed);
        Ok(())
    }

    /// Pretend the server offers `games`, as a connection would say.
    #[cfg(feature = "testing")]
    pub fn pretend_games(&self, games: Vec<GameDto>) {
        self.shared.server_games.store(true, Ordering::Relaxed);
        self.shared.games.lock().list = Some(games.into());
        let _ = self.shared.events.send(ClientEvent::GamesChanged);
    }

    /// Pretend it goes so with `game`, without a window.
    #[cfg(feature = "testing")]
    pub fn pretend_game_now(&self, game: GameId, now: GameNow) {
        let (asks, _) = mpsc::unbounded_channel();
        let playing = Playing {
            now,
            asks,
            task: None,
        };
        self.shared.games.lock().plays.insert(game, playing);
        self.shared.game_seats.game_is(game, now);
        let _ = (self.shared.events).send(ClientEvent::GameNowChanged { game });
    }
}
