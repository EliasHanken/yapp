//! Games (`games.v1`, ADR-0021): the ones the server offers, and playing one in the game
//! window, a program of its own ([`window`]).
//!
//! A game's package is kept beside the cache under its digest, and checked before it's kept. It
//! may come packed ([`sent`]).
//! What a game itself keeps is the window's to store; which stores there are, and forgetting
//! them, is in [`stores`]. Playing where others see it is in [`seats`], what the players' pages
//! say to each other in [`talk`] and [`table`], what a game says of how it goes in [`scores`],
//! and hearing in which web views games may be
//! played in [`word`].

pub(crate) mod known;
pub(crate) mod scores;
pub(crate) mod seats;
pub(crate) mod sent;
mod stores;
mod table;
pub mod talk;
mod window;
mod word;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::watch;
use yapp_domain::{AppId, ChannelId, GameDigest, GameId, UserId, WorkspaceId};
use yapp_protocol::game_program::KnownToDto;
use yapp_protocol::games::{GameDto, GameKind};
use yapp_web_game::link::inside::{PictureId, Place, ToPage};
use yapp_web_game::link::{Ask, End, Play, Start, StoreId};
pub use yapp_web_game::link::{OLDEST_MACOS, inside};
use yapp_web_game::package;
use yapp_web_game::page::RULES;

use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::error::{ClientError, Result};

use stores::Keeps;
use talk::Ears;
use window::{Asked, Asks, News};
pub use window::{GameWindow, MayOpen};
pub use word::GamesWord;
pub use yapp_web_game::held;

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
    /// It is, and too old for the walls round a game.
    OldWebView,
    /// The walls round a game haven't held in this computer's web view yet.
    Untried,
    /// Games were turned off before its window was there.
    TurnedOff,
    /// The package couldn't be fetched, or wasn't the approved one.
    NotFetched,
    /// Its window couldn't be opened safely, or at all.
    NotOpened,
}

/// Whether a game opens in a window of its own though it could be in the app's.
const GO_OUT: &str = "games.own_window";
/// Whether games may be in the app's window at all: off in case of trouble.
const INSIDE: &str = "games.try_inside";

#[derive(Default)]
pub(crate) struct Games(Mutex<Held>);

#[derive(Default)]
struct Held {
    /// `None` until the server said.
    list: Option<Listed>,
    plays: HashMap<GameId, Playing>,
    /// It's about to be asked for again ([`communities_changed`]).
    looks_soon: bool,
    /// The tables games talk at instead of the server's, in tests.
    tables: Option<Arc<dyn talk::Tables>>,
    /// Programs you're a guest of by your own word, until YAPP quits.
    guest_of: HashSet<known::ProgramThere>,
}

/// Before the list is asked for again as communities changed.
const GATHERS: Duration = Duration::from_secs(2);

#[derive(Clone)]
struct Listed {
    /// Those this app can play.
    playable: GameList,
    /// All there are, of kinds this app doesn't know too: what a game kept goes only with it.
    /// Each with the app whose program serves it, if there's one.
    ids: Arc<HashMap<GameId, Option<AppId>>>,
    digests: Arc<HashSet<String>>,
    /// The apps whose programs know you. `None`: that couldn't be fetched.
    known_to: Option<Arc<Vec<KnownToDto>>>,
}

impl Listed {
    fn of(mut games: Vec<GameDto>, known_to: Option<Vec<KnownToDto>>) -> Listed {
        let ids = games.iter().map(|game| (game.id, game.program)).collect();
        let digests = games.iter().map(|game| game.digest.to_string()).collect();
        games.retain(|game| game.kind == GameKind::Web);
        Listed {
            playable: Arc::new(games),
            ids: Arc::new(ids),
            digests: Arc::new(digests),
            known_to: known_to.map(Arc::new),
        }
    }

    /// The stores in which `game` keeps things for the account whose folder for games is `dir`.
    /// `None`: that isn't known.
    fn stores_of(&self, dir: &Path, game: GameId) -> Option<Vec<StoreId>> {
        let Some(app) = self.ids.get(&game).copied().flatten() else {
            return Some(vec![stores::store_id(dir, game, &Keeps::Here)]);
        };
        let known_to = self.known_to.as_ref()?.iter();
        let its = known_to.filter(|to| to.app_id == app);
        let stores = its.map(|to| stores::store_id(dir, game, &Keeps::KnownTo(to.into())));
        Some(stores.collect())
    }

    /// Those of all games.
    fn stores(&self, dir: &Path) -> Option<HashSet<StoreId>> {
        let each = self.ids.keys().map(|game| self.stores_of(dir, *game));
        let all: Option<Vec<_>> = each.collect();
        Some(all?.into_iter().flatten().collect())
    }
}

struct Playing {
    now: GameNow,
    /// Whether it was opened as a game that has a program.
    has_program: bool,
    /// The package it plays, if that came with the server as it was opened.
    came_with_server: Option<GameDigest>,
    /// Where its page keeps things, once that's known: who it is to the program.
    keeps: Option<Keeps>,
    /// As this window closes another one opens ([`starts_afresh`]).
    afresh: bool,
    /// Whether it was last asked to be inside the app, and its picture while it is.
    wanted_inside: bool,
    /// Where in the app that was.
    place: Option<Place>,
    picture: Option<PictureId>,
    /// Its page doesn't answer, and somebody is asked whether to wait or to close it.
    busy: bool,
    /// It's to be at a table, and as many games go on as the server carries.
    no_room: bool,
    asks: Asks,
    /// Says nothing, and is over once all of it has ended: for as many as wait for that.
    ended: watch::Receiver<()>,
    /// What a game that is only pretended was asked, for the test to look at.
    #[cfg(feature = "testing")]
    asked: Option<Asked>,
}

impl Playing {
    /// The picture to show. One that comes when nobody wants the game inside any more isn't.
    fn shown(&self) -> Option<PictureId> {
        self.picture.filter(|_| self.wanted_inside)
    }

    /// Its window closes, and no other one opens.
    fn leaves(&mut self) {
        self.afresh = false;
        self.asks.send(Ask::Leave);
    }
}

impl Games {
    fn lock(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Close the windows of the games `which` says, and return once they're closed.
    async fn close(&self, which: impl Fn(&GameId) -> bool) {
        let endings: Vec<_> = {
            let mut held = self.lock();
            let those = held.plays.iter_mut().filter(|(id, _)| which(id));
            those
                .map(|(_, playing)| {
                    playing.leaves();
                    playing.ended.clone()
                })
                .collect()
        };
        for mut ended in endings {
            while ended.changed().await.is_ok() {}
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

/// Somebody or an app came to one of your communities, or went, or you did: games that come with
/// the server are offered where their bot is. One request for all that happens in a moment.
pub(crate) fn communities_changed(sh: &Arc<Shared>) {
    if !sh.server_games.load(Ordering::Relaxed) || sh.games.lock().looks_soon {
        return;
    }
    sh.games.lock().looks_soon = true;
    let sh = sh.clone();
    crate::spawning::spawn(async move {
        tokio::time::sleep(GATHERS).await;
        sh.games.lock().looks_soon = false;
        look_again(&sh);
    });
}

async fn fetch_list(sh: &Shared) -> Result<()> {
    let games = sh.api.games().await?;
    let known_to = match games.iter().any(|game| game.program.is_some()) {
        true => sh.api.known_to().await.ok(),
        false => Some(Vec::new()),
    };
    sh.games.lock().list = Some(Listed::of(games, known_to));
    let _ = sh.events.send(ClientEvent::GamesChanged);
    Ok(())
}

/// Say how it goes with `game` from now on.
fn now(sh: &Shared, game: GameId, now: GameNow) {
    if !now.is_on() {
        sh.game_scores.over(game);
    }
    // Before the event that follows, so whoever hears it finds the seats as they are.
    sh.game_seats.game_is(game, now);
    change(sh, game, |playing| {
        playing.now = now;
        if !now.is_on() {
            playing.picture = None;
            playing.busy = false;
            playing.no_room = false;
        }
    });
}

/// How it goes with `game`, from its window.
fn heard(sh: &Shared, game: GameId, news: News) {
    match news {
        // Through `now`, so the seats hear that it opened.
        News::Opened => now(sh, game, GameNow::Open),
        News::Inside(picture) => change(sh, game, |playing| playing.picture = Some(picture)),
        News::Outside => change(sh, game, |playing| playing.picture = None),
        News::Busy(busy) => change(sh, game, |playing| playing.busy = busy),
    }
}

fn change(sh: &Shared, game: GameId, to: impl FnOnce(&mut Playing)) {
    let changed = {
        let mut held = sh.games.lock();
        let Some(playing) = held.plays.get_mut(&game) else {
            return;
        };
        let is = |p: &Playing| (p.now, p.shown(), p.busy, p.no_room);
        let before = is(playing);
        to(playing);
        before != is(playing)
    };
    if changed {
        let _ = sh.events.send(ClientEvent::GameNowChanged { game });
    }
}

/// Whether `game` was opened here as one that has a program.
fn has_program(sh: &Shared, game: GameId) -> bool {
    let held = sh.games.lock();
    held.plays.get(&game).is_some_and(|p| p.has_program)
}

/// The app of `game`'s program, as last listed.
fn program_of(sh: &Shared, game: GameId) -> Option<AppId> {
    let held = sh.games.lock();
    held.list.as_ref()?.ids.get(&game).copied().flatten()
}

/// The package the window of `game` was opened with, if that came with the server: at a table the
/// server compares it, and gives such a page names where others hear of guests.
fn page_of_the_servers(sh: &Shared, game: GameId) -> Option<GameDigest> {
    let held = sh.games.lock();
    held.plays.get(&game)?.came_with_server.clone()
}

/// The package of `game`, if it comes with the server.
fn its_own(game: &GameDto) -> Option<GameDigest> {
    (game.comes_with_server).then(|| game.digest.clone())
}

/// `game` has a program now, and hadn't as its window opened here. That page may have read what
/// it once stored, wherever it was played: it closes, and the next one has a new store.
fn got_a_program(sh: &Arc<Shared>, game: GameId) {
    if let Some(playing) = sh.games.lock().plays.get_mut(&game) {
        playing.leaves();
    }
    look_again(sh);
}

/// The page of `game` that is open closes, and a new one opens where it was.
fn starts_afresh(sh: &Shared, game: GameId) {
    if let Some(playing) = sh.games.lock().plays.get_mut(&game) {
        playing.afresh = true;
        playing.asks.send(Ask::Leave);
    }
}

/// Whether the page of `game` that is open may be at a table with a program now: it's to the
/// program who it was as it opened. An error if that couldn't be asked.
///
/// If so, no yes was said or taken back since, on any device. Whoever takes one back later gets
/// up from the table, and one said later counts only from the next time they sit down.
async fn is_who_it_was(sh: &Shared, game: GameId) -> Result<bool> {
    let program = program_of(sh, game);
    let before = {
        let held = sh.games.lock();
        held.plays.get(&game).and_then(|p| p.keeps.clone())
    };
    let channel = sh.game_seats.shown().map(|place| place.channel);
    Ok(before == Some(keeps(sh, program, channel).await?))
}

/// Where a game with this `program` keeps its things now, if it's played in `channel`, or by
/// yourself.
async fn keeps(sh: &Shared, program: Option<AppId>, channel: Option<ChannelId>) -> Result<Keeps> {
    let Some(app) = program else {
        return Ok(Keeps::Here);
    };
    let Some(workspace) = channel.and_then(|channel| workspace_of(sh, channel)) else {
        return Ok(Keeps::Nothing);
    };
    // You may have said so, or taken it back, on another device since.
    let known_to = known::ask(sh).await?;
    let mut to = known_to.iter();
    let to = to.find(|to| (to.workspace_id, to.app_id) == (workspace, app));
    Ok(to.map_or(Keeps::Nothing, |to| Keeps::KnownTo(to.into())))
}

/// The community `channel` is in. `None` for a conversation.
fn workspace_of(sh: &Shared, channel: ChannelId) -> Option<WorkspaceId> {
    let me = &sh.user;
    let workspaces = (sh.cache.workspaces(me.id, &me.username, |_| false)).unwrap_or_default();
    let mut all = workspaces.iter();
    let it = all.find(|w| w.channels.iter().any(|c| c.id == channel));
    it.map(|w| w.id)
}

/// Whether `game` waits for the server to have room for one more that people play together.
fn waits_for_room(sh: &Shared, game: GameId, waits: bool) {
    change(sh, game, |playing| playing.no_room = waits);
}

/// The package of `game`, fetched if it isn't here yet.
async fn package_of(sh: &Shared, dir: &Path, game: &GameDto) -> Result<PathBuf> {
    let path = dir.join(PACKAGES).join(game.digest.as_str());
    let fetch = async {
        let odd = || ClientError::Corrupt("the game isn't the one that was approved".into());
        let most = RULES.max_bytes;
        let sent = sh.api.game_package(game, most).await?.ok_or_else(odd)?;
        let checking = tokio::task::spawn_blocking(move || {
            let bytes = sent.unpacked(most)?;
            Some((package::digest(&bytes), bytes))
        });
        let checked = checking.await.map_err(|_| ClientError::Closed)?;
        let (digest, bytes) = checked.ok_or_else(odd)?;
        match digest == game.digest.as_str() {
            true => Ok(bytes),
            false => Err(odd()),
        }
    };
    sh.kept_files.get(path, fetch).await
}

const PACKAGES: &str = "packages";

/// Fetch and play `game`, in `inside` of the app if there's one, until its window closes: how
/// it ended. `channel`: where others see it.
#[allow(clippy::too_many_arguments)] // One call, below.
async fn play(
    sh: &Arc<Shared>,
    window: &GameWindow,
    game: &GameDto,
    channel: Option<ChannelId>,
    inside: Option<Place>,
    mut asks: Asked,
    ears: Ears,
) -> GameNow {
    let dir = games_dir(&sh.cache_path, sh.user.id);
    let package = tokio::select! {
        package = package_of(sh, &dir, game) => package,
        () = asks.leaves() => return GameNow::Closed,
    };
    let package = match package {
        Ok(package) => package,
        Err(e) => {
            tracing::warn!(error = %e, "fetching a game failed");
            return GameNow::Stopped(GameStop::NotFetched);
        }
    };
    now(sh, game.id, GameNow::Opening);
    let keeps = keeps(sh, game.program, channel).await.unwrap_or_else(|e| {
        tracing::debug!(error = %e, "asking who knows you failed");
        Keeps::Nothing
    });
    if let Some(playing) = sh.games.lock().plays.get_mut(&game.id) {
        playing.keeps = Some(keeps.clone());
    }
    let made = window.make_store(&sh.kept_files, dir, game.id, keeps).await;
    let store = match made {
        Ok(store) => store,
        Err(e) => {
            tracing::warn!(error = %e, "no place for what a game keeps");
            return GameNow::Stopped(GameStop::NotOpened);
        }
    };
    let news = |news| heard(sh, game.id, news);
    let running = async {
        let file = tokio::fs::File::open(&package).await?;
        let size = file.metadata().await?.len();
        // Asked last, as fetching it took a while and `window` may be from long before.
        let Some(web_views) = window.may_open.web_views() else {
            return Ok(None);
        };
        let start = Start::Play(Play {
            size,
            digest: game.digest.to_string(),
            name: game.name.to_string(),
            store: store.0,
            stores: window.stores(),
            inside,
            web_views,
        });
        // Only now, with its window about to be there, can the game be at a table.
        let tables = sh.games.lock().tables.clone();
        let tables = tables.unwrap_or_else(|| Arc::new(table::AtTheServer(sh.clone())));
        let mut table = tables.open(game.id, ears);
        let run = window::run(&window.program, &start, Some(file), asks, news, &mut *table);
        run.await.map(Some)
    };
    let end = match running.await {
        Ok(Some(end)) => end,
        Ok(None) => return GameNow::Stopped(GameStop::TurnedOff),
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
        End::OldWebView => GameStop::OldWebView,
        End::Untried => GameStop::Untried,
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

/// What a game that starts afresh opens with.
struct Afresh {
    game: GameDto,
    inside: Option<Place>,
    asks: Asks,
    asked: Asked,
}

/// Whether another window of `game` opens now that one closed like this. Not if somebody closed
/// it meanwhile, or the server doesn't offer it any more.
fn opens_afresh(sh: &Shared, game: GameId, end: GameNow) -> Option<Afresh> {
    let mut held = sh.games.lock();
    let held = &mut *held;
    let playing = held.plays.get_mut(&game)?;
    let afresh = std::mem::take(&mut playing.afresh) && end == GameNow::Closed;
    let list = held.list.as_ref().filter(|_| afresh)?;
    let game = list.playable.iter().find(|g| g.id == game)?.clone();
    let (asks, asked) = window::asks();
    playing.asks = asks.clone();
    playing.has_program = game.program.is_some();
    playing.came_with_server = its_own(&game);
    (playing.keeps, playing.picture) = (None, None);
    (playing.busy, playing.no_room) = (false, false);
    Some(Afresh {
        game,
        inside: playing.place.filter(|_| playing.wanted_inside),
        asks,
        asked,
    })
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

    /// Those of [`Self::games`] to offer in `community`, or in a conversation for `None`.
    /// One that's open is there wherever you are, to be shown and stopped.
    pub fn games_in(&self, community: Option<WorkspaceId>) -> GameList {
        let offers = |game: &&GameDto| game.is_in(community) || self.game_now(game.id).is_on();
        Arc::new(self.games().iter().filter(offers).cloned().collect())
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

    /// Whether the page of `game` doesn't answer, and somebody should be asked whether to
    /// wait for it or to close it ([`Self::stop_game`]). A game in a window of its own asks
    /// there too; one inside the app can only be asked about here. Waiting needs no word: one
    /// that never answers is [`GameStop::Stuck`] after three minutes.
    /// [`ClientEvent::GameNowChanged`] says when that changes.
    pub fn game_is_busy(&self, game: GameId) -> bool {
        let held = self.shared.games.lock();
        held.plays.get(&game).is_some_and(|playing| playing.busy)
    }

    /// Whether `game` can't talk to the others who play it, as too many games go on at the
    /// server. It asks again by itself. [`ClientEvent::GameNowChanged`] says when that changes.
    pub fn game_waits_for_room(&self, game: GameId) -> bool {
        let held = self.shared.games.lock();
        held.plays.get(&game).is_some_and(|playing| playing.no_room)
    }

    /// The picture of `game`, while it's inside the app: for the system to show, and to be
    /// written down nowhere. `None` when the game has a window of its own, or isn't there.
    /// [`ClientEvent::GameNowChanged`] says when that changes.
    pub fn game_picture(&self, game: GameId) -> Option<PictureId> {
        let held = self.shared.games.lock();
        held.plays.get(&game).and_then(Playing::shown)
    }

    /// Play `game` in a window of its own, or show it if it's open. One that is inside the app
    /// stays there: [`Self::take_game_out`] gives it a window. Nobody else sees that you do,
    /// also if they did before ([`Self::play_game_in`]): from this call on, and not only once
    /// it's awaited.
    pub fn play_game(
        &self,
        game: GameId,
        window: GameWindow,
    ) -> impl Future<Output = Result<()>> + Send + use<> {
        self.begin_game(game, None, None, window)
    }

    /// Play `game` in `place` inside the app, or move it there with its page as it is. Where
    /// that can't be, it has a window of its own: once it's open, [`Self::game_picture`] tells.
    /// That window doesn't come to the front by itself: [`Self::show_game`] brings it.
    pub fn play_game_inside(&self, game: GameId, window: GameWindow, place: Place) -> Result<()> {
        self.open_game(game, window, Some(place))
    }

    fn open_game(&self, game: GameId, window: GameWindow, inside: Option<Place>) -> Result<()> {
        let sh = self.shared.clone();
        let shown = self.shown_game().filter(|place| place.game == game);
        let channel = shown.map(|place| place.channel);
        let mut held = self.shared.games.lock();
        if held.plays.get(&game).is_some_and(|p| p.now.is_on()) {
            drop(held);
            if inside.is_some() {
                change(&sh, game, |playing| {
                    playing.wanted_inside = true;
                    playing.place = inside;
                });
            }
            self.ask_game(game, inside.map_or(Ask::Show, Ask::In));
            return Ok(());
        }
        let list = held.list.as_ref().map(|list| list.playable.clone());
        let found = list.and_then(|list| list.iter().find(|g| g.id == game).cloned());
        let game = found.ok_or(ClientError::NotFound)?;
        let (asks, mut asked) = window::asks();
        let (id, has_program) = (game.id, game.program.is_some());
        let came_with_server = its_own(&game);
        let mut ears = Ears::of(asks.clone());
        let (mut game, mut channel, mut inside_now) = (game, channel, inside);
        let (goes_on, ended) = watch::channel(());
        let goes = async move {
            loop {
                let end = tokio::select! {
                    end = play(&sh, &window, &game, channel, inside_now, asked, ears) => end,
                    // Dropped, the window's process is ended.
                    () = sh.cancel.cancelled() => return now(&sh, id, GameNow::Closed),
                };
                let afresh = opens_afresh(&sh, id, end);
                now(&sh, id, afresh.as_ref().map_or(end, |_| GameNow::Fetching));
                // What a guest's page stored goes now, and at the next look if that fails.
                if let Err(e) = window.forget_lost().await {
                    tracing::warn!(error = %e, "looking for what games no longer keep failed");
                }
                let Some(next) = afresh else {
                    return;
                };
                (game, inside_now, asked) = (next.game, next.inside, next.asked);
                ears = Ears::of(next.asks);
                channel = sh.game_seats.shown().map(|place| place.channel);
            }
        };
        // The lock is held until it's written down: it can't end before that.
        crate::spawning::spawn(async move {
            goes.await;
            drop(goes_on);
        });
        held.plays.insert(
            id,
            Playing {
                now: GameNow::Fetching,
                has_program,
                came_with_server,
                keeps: None,
                afresh: false,
                wanted_inside: inside.is_some(),
                place: inside,
                picture: None,
                busy: false,
                no_room: false,
                asks,
                ended,
                #[cfg(feature = "testing")]
                asked: None,
            },
        );
        drop(held);
        let _ = (self.shared.events).send(ClientEvent::GameNowChanged { game: id });
        Ok(())
    }

    /// Whether you like games in a window of their own, also where they could be in the
    /// app's; on this device.
    pub fn games_go_out(&self) -> bool {
        self.kept(GO_OUT) == Some(true)
    }

    /// Keep that; on this device.
    pub fn keep_games_out(&self, out: bool) {
        self.keep(GO_OUT, out);
    }

    /// Whether games may be in the app's window, on this device, where they can be. They may
    /// until you say otherwise.
    pub fn games_inside(&self) -> bool {
        self.kept(INSIDE) != Some(false)
    }

    /// Keep that; on this device.
    pub fn let_games_inside(&self, inside: bool) {
        self.keep(INSIDE, inside);
    }

    /// What you chose, if you did.
    fn kept(&self, choice: &str) -> Option<bool> {
        let stored = self.shared.cache.pref(choice).ok().flatten();
        stored?.parse().ok()
    }

    fn keep(&self, choice: &str, yes: bool) {
        if let Err(e) = (self.shared.cache).queue_pref(choice, &yes.to_string()) {
            tracing::warn!(error = %e, "couldn't keep where games open");
        }
    }

    /// Bring `game`'s window to the front.
    pub fn show_game(&self, game: GameId) {
        self.ask_game(game, Ask::Show);
    }

    /// Whether the window of `game` has to be another one to be played at `place`. With a program
    /// it is unless others see it there now: what its page remembers and stored elsewhere, or
    /// before you got up, would tell the program who sits there.
    pub fn starts_afresh_at(&self, place: seats::GamePlace) -> bool {
        let is_open = self.game_now(place.game).is_on();
        let has_program = has_program(&self.shared, place.game);
        let closes = self.shared.game_seats.is_anew(place.game);
        is_open && has_program && (closes || self.shown_game() != Some(place))
    }

    /// Give `game` a window of its own, with its page as it is.
    pub fn take_game_out(&self, game: GameId) {
        change(&self.shared, game, |playing| {
            playing.wanted_inside = false;
            playing.picture = None;
        });
        self.ask_game(game, Ask::Out);
    }

    /// Tell the page of `game`, inside the app, what happens in its place.
    pub fn tell_game(&self, game: GameId, said: ToPage) {
        self.ask_game(game, Ask::Page(said));
    }

    /// Close `game`'s window. If it was closing to begin anew elsewhere, it doesn't.
    pub fn stop_game(&self, game: GameId) {
        self.shared.game_seats.not_anew(game);
        if let Some(playing) = self.shared.games.lock().plays.get_mut(&game) {
            playing.leaves();
        }
    }

    fn ask_game(&self, game: GameId, ask: Ask) {
        if let Some(playing) = self.shared.games.lock().plays.get(&game) {
            playing.asks.send(ask);
        }
    }

    /// Delete what this account has here of games the server took away: their windows close,
    /// then the packages go, and what the games kept. Call it when the list changed.
    pub async fn forget_gone_games(&self, window: &GameWindow) -> Result<()> {
        let Some(list) = self.shared.games.lock().list.clone() else {
            return Ok(());
        };
        (self.shared.games)
            .close(|id| !list.ids.contains_key(id))
            .await;
        (self.shared.games.lock().plays).retain(|id, _| list.ids.contains_key(id));
        let dir = games_dir(&self.shared.cache_path, self.shared.user.id);
        let packages = dir.join(PACKAGES);
        let tidying = self.shared.kept_files.unless_ended(move || {
            stores::keep_only(&packages, |name| list.digests.contains(name))?;
            match list.stores(&dir) {
                Some(these) => stores::keep_only_these(&dir, &these),
                None => Ok(()),
            }
        });
        tidying.await?;
        window.forget_lost().await
    }

    /// Close `game` and delete what it kept here for this account. An error if that may still
    /// be there: then nothing changed.
    pub async fn forget_saves(&self, game: GameId, window: &GameWindow) -> Result<()> {
        self.shared.games.close(|id| *id == game).await;
        let dir = games_dir(&self.shared.cache_path, self.shared.user.id);
        let list = self.shared.games.lock().list.clone();
        let stores = match list {
            Some(list) => list.stores_of(&dir, game),
            None => Some(vec![stores::store_id(&dir, game, &Keeps::Here)]),
        };
        for store in stores.ok_or(ClientError::SavesNotDeleted)? {
            let files = &self.shared.kept_files;
            window.forget_saves(files, dir.clone(), store).await?;
        }
        now(&self.shared, game, GameNow::Closed);
        Ok(())
    }

    /// Pretend the last connection said whether games there can have a program.
    #[cfg(feature = "testing")]
    pub fn pretend_server_has_game_programs(&self, has: bool) {
        let programs = &self.shared.server_game_programs;
        programs.store(has, Ordering::Relaxed);
    }

    /// Pretend the server offers `games`, as a connection would say.
    #[cfg(feature = "testing")]
    pub fn pretend_games(&self, games: Vec<GameDto>) {
        self.shared.server_games.store(true, Ordering::Relaxed);
        self.shared.games.lock().list = Some(Listed::of(games, Some(Vec::new())));
        let _ = self.shared.events.send(ClientEvent::GamesChanged);
    }

    /// The tables games talk at from now on, for those that open after this.
    #[cfg(feature = "testing")]
    pub fn pretend_game_tables(&self, tables: Arc<dyn talk::Tables>) {
        self.shared.games.lock().tables = Some(tables);
    }

    /// Pretend the server said that too many games go on, or no longer does.
    #[cfg(feature = "testing")]
    pub fn pretend_game_waits_for_room(&self, game: GameId, waits: bool) {
        waits_for_room(&self.shared, game, waits);
    }

    /// Pretend it goes so with `game`, without a window. One that goes on keeps its picture.
    #[cfg(feature = "testing")]
    pub fn pretend_game_now(&self, game: GameId, now: GameNow) {
        {
            let mut held = self.shared.games.lock();
            let playing = held.plays.entry(game).or_insert_with(|| {
                let (asks, asked) = window::asks();
                Playing {
                    has_program: false,
                    came_with_server: None,
                    keeps: None,
                    afresh: false,
                    now,
                    wanted_inside: false,
                    place: None,
                    picture: None,
                    busy: false,
                    no_room: false,
                    asks,
                    ended: watch::channel(()).1,
                    asked: Some(asked),
                }
            });
            playing.now = now;
            if !now.is_on() {
                (playing.picture, playing.busy) = (None, false);
            }
        }
        self.shared.game_seats.game_is(game, now);
        let _ = (self.shared.events).send(ClientEvent::GameNowChanged { game });
    }

    /// Pretend that `game`, a pretended one, was opened as one that has a program.
    #[cfg(feature = "testing")]
    pub fn pretend_game_has_a_program(&self, game: GameId) {
        if let Some(playing) = self.shared.games.lock().plays.get_mut(&game) {
            playing.has_program = true;
        }
    }

    /// Pretend the window of `game`, a pretended one, said that this is its picture inside the
    /// app, or that it has a window of its own; and whether its page doesn't answer.
    #[cfg(feature = "testing")]
    pub fn pretend_game_picture(&self, game: GameId, picture: Option<PictureId>, busy: bool) {
        change(&self.shared, game, |playing| {
            playing.wanted_inside |= picture.is_some();
            (playing.picture, playing.busy) = (picture, busy);
        });
    }

    /// What the window of `game`, a pretended one, was asked since the last time.
    #[cfg(feature = "testing")]
    pub fn pretend_game_was_asked(&self, game: GameId) -> Vec<String> {
        let mut held = self.shared.games.lock();
        let playing = held.plays.get_mut(&game);
        let asked = playing.and_then(|playing| playing.asked.as_mut());
        asked.map(Asked::so_far).unwrap_or_default()
    }
}
