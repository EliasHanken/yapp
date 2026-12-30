//! What games keep, a store for each account and game. A game's own program (`games.program.v1`)
//! could know somebody again by what its page stored. So a game that has one keeps things apart
//! for each community, only where you said yes to being known there, and in a new store once you
//! took that back. As a guest it keeps nothing: the store goes with the window.
//!
//! The game window makes and deletes them: on a Mac they're the system's, elsewhere a folder.
//! Here is which there are.
//!
//! Two names stand for a store: an empty file among the account's own, which goes when the
//! account signs out or the server takes the game away, and a folder in `game-stores`. A
//! folder without such a file is lost, and forgotten at the next look: right after, or when
//! the app starts. So it's enough that a file goes, whatever deletes it.

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind::NotFound;
use std::path::Path;
use std::sync::{Mutex as Lock, MutexGuard, PoisonError};

use sha2::{Digest as _, Sha256};
use tokio::sync::Mutex;
use yapp_domain::{AppId, GameId, WorkspaceId};
use yapp_protocol::game_program::KnownToDto;
use yapp_web_game::link::{Start, StoreId};

use super::window::{self, GameWindow};
use crate::error::{ClientError, Result};
use crate::kept_files::KeptFiles;

/// How the name of an account's folder for games ends, after its id.
pub(super) const GAMES: &str = "-games";
/// The account's names of its stores, in that folder.
const NAMES: &str = "stores";

/// Making a store and forgetting the lost ones take turns.
static TURN: Mutex<()> = Mutex::const_new(());

/// The stores windows play with now, and how many each: they aren't lost, whatever is written
/// down. After a crash there are none.
static IN_USE: Lock<Option<HashMap<StoreId, usize>>> = Lock::new(None);

fn in_use() -> MutexGuard<'static, Option<HashMap<StoreId, usize>>> {
    IN_USE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A store a window plays with, for as long as this is held.
pub(super) struct InUse(pub(super) StoreId);

impl InUse {
    fn of(store: StoreId) -> InUse {
        *in_use().get_or_insert_default().entry(store).or_default() += 1;
        InUse(store)
    }
}

impl Drop for InUse {
    fn drop(&mut self) {
        let mut in_use = in_use();
        let stores = in_use.get_or_insert_default();
        if let Some(count) = stores.get_mut(&self.0) {
            *count -= 1;
            if *count == 0 {
                stores.remove(&self.0);
            }
        }
    }
}

/// That the program of `app` may know you in one community, said at one moment: what it's called
/// may change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Yes {
    pub at: WorkspaceId,
    pub app: AppId,
    pub since: time::OffsetDateTime,
}

impl From<&KnownToDto> for Yes {
    fn from(to: &KnownToDto) -> Yes {
        Yes {
            at: to.workspace_id,
            app: to.app_id,
            since: to.since,
        }
    }
}

/// Where a game keeps its things.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Keeps {
    /// No program serves it: in one store for this account, wherever it's played.
    Here,
    /// Its program knows you in one community since you said yes: in a store for that.
    KnownTo(Yes),
    /// To its program you're a guest: in one that goes with the window.
    Nothing,
}

/// The store of `game` for the account whose folder for games is `dir`: a name that tells
/// neither server, account nor game. A guest's is another each time.
pub(super) fn store_id(dir: &Path, game: GameId, keeps: &Keeps) -> StoreId {
    let part = |path: Option<&Path>| {
        let name = path.and_then(Path::file_name).unwrap_or_default();
        name.to_string_lossy().into_owned()
    };
    let (account, server) = (part(Some(dir)), part(dir.parent()));
    let named = match keeps {
        Keeps::Here => format!("yapp game store\n{server}\n{account}\n{game}"),
        Keeps::KnownTo(Yes { at, app, since }) => {
            let since = since.unix_timestamp_nanos();
            format!("yapp store with a program\n{server}\n{account}\n{game}\n{at}\n{app}\n{since}")
        }
        Keeps::Nothing => return StoreId(uuid::Uuid::new_v4().into_bytes()),
    };
    let hash = Sha256::digest(named);
    let mut id = [0; 16];
    id.copy_from_slice(&hash[..16]);
    StoreId(id)
}

/// Delete what's in `folder` under a name that `keep` doesn't want.
pub(super) fn keep_only(folder: &Path, keep: impl Fn(&str) -> bool) -> Result<()> {
    for (name, path) in entries(folder)? {
        if !keep(&name) {
            std::fs::remove_file(path)?;
        }
    }
    Ok(())
}

/// The account whose folder for games is `dir` lets go of all stores but `these`.
pub(super) fn keep_only_these(dir: &Path, these: &HashSet<StoreId>) -> Result<()> {
    let names: HashSet<_> = these.iter().map(ToString::to_string).collect();
    keep_only(&dir.join(NAMES), |name| names.contains(name))
}

/// The account whose folder for games is `dir` lets go of `store`.
fn let_go(dir: &Path, store: StoreId) -> Result<()> {
    let store = store.to_string();
    keep_only(&dir.join(NAMES), |name| name != store)
}

/// The names in `folder`; none if it isn't there.
fn entries(folder: &Path) -> Result<Vec<(String, std::path::PathBuf)>> {
    let found = match std::fs::read_dir(folder) {
        Err(e) if e.kind() == NotFound => return Ok(Vec::new()),
        found => found?,
    };
    found
        .map(|entry| {
            let entry = entry?;
            Ok((
                entry.file_name().to_string_lossy().into_owned(),
                entry.path(),
            ))
        })
        .collect()
}

/// The stores under `stores` that no account here has, and nobody plays with. An error if that
/// can't be told: then none is forgotten.
fn lost(data_dir: &Path, stores: &Path) -> Result<Vec<StoreId>> {
    let mut lost: Vec<StoreId> = entries(stores)?
        .iter()
        .filter_map(|(name, _)| name.parse().ok())
        .collect();
    for (_, server) in entries(&data_dir.join("instances"))? {
        if !server.is_dir() {
            continue;
        }
        for (_, account) in entries(&server)?
            .into_iter()
            .filter(|(name, _)| name.ends_with(GAMES))
        {
            let names = entries(&account.join(NAMES))?;
            lost.retain(|id| !names.iter().any(|(name, _)| *name == id.to_string()));
        }
    }
    lost.retain(|id| !in_use().get_or_insert_default().contains_key(id));
    Ok(lost)
}

impl GameWindow {
    /// A store for `game`, which `keeps` its things there. Unless that's nothing, it's written
    /// down that the account whose folder for games is `dir` has it.
    pub(super) async fn make_store(
        &self,
        files: &KeptFiles,
        dir: std::path::PathBuf,
        game: GameId,
        keeps: Keeps,
    ) -> Result<InUse> {
        let _turn = TURN.lock().await;
        let id = store_id(&dir, game, &keeps);
        let in_use = InUse::of(id);
        let folder = self.stores().join(id.to_string());
        // Nothing once the account has signed out.
        files
            .unless_ended(move || {
                if keeps != Keeps::Nothing {
                    let names = dir.join(NAMES);
                    std::fs::create_dir_all(&names)?;
                    std::fs::write(names.join(id.to_string()), "")?;
                }
                std::fs::create_dir_all(folder)?;
                Ok(in_use)
            })
            .await
    }

    /// Delete what games kept for accounts that signed out, for guests, and games that were taken
    /// away. Call it when the app starts and when an account signed out. What can't be deleted now
    /// is tried again the next time.
    pub async fn forget_lost(&self) -> Result<()> {
        let _turn = TURN.lock().await;
        let (data_dir, stores) = (self.data_dir.clone(), self.stores());
        let looking = tokio::task::spawn_blocking(move || lost(&data_dir, &stores));
        let lost = looking.await.map_err(|_| ClientError::Closed)??;
        for store in lost {
            if let Err(e) = self.empty(store).await {
                tracing::warn!(error = %e, "what a game kept couldn't be deleted yet");
            }
        }
        Ok(())
    }

    /// Delete `store`, of the account whose folder for games is `dir`, now. It keeps
    /// the store's name until that worked: without it the game would open with the old saves.
    pub(super) async fn forget_saves(
        &self,
        files: &KeptFiles,
        dir: std::path::PathBuf,
        store: StoreId,
    ) -> Result<()> {
        let _turn = TURN.lock().await;
        self.empty(store).await?;
        files.unless_ended(move || let_go(&dir, store)).await
    }

    async fn empty(&self, store: StoreId) -> Result<()> {
        let stores = self.stores();
        let folder = stores.join(store.to_string());
        if !window::forget(&self.program, &Start::Forget { store, stores }).await {
            return Err(ClientError::SavesNotDeleted);
        }
        match tokio::fs::remove_dir_all(folder).await {
            Err(e) if e.kind() != NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    const ALICE: &str = "instances/aa/0190a000-0000-7000-8000-000000000001-games";
    const BOB: &str = "instances/aa/0190a000-0000-7000-8000-000000000002-games";

    fn here(dir: &Path, game: GameId) -> StoreId {
        store_id(dir, game, &Keeps::Here)
    }

    fn known(at: WorkspaceId, app: AppId, second: i64) -> Keeps {
        Keeps::KnownTo(Yes {
            at,
            app,
            since: time::OffsetDateTime::from_unix_timestamp(second).unwrap(),
        })
    }

    #[test]
    fn a_game_with_a_program_has_a_store_for_each_community_and_yes() {
        let (dir, game) = (Path::new(ALICE), GameId::new());
        let ([one, other], app) = ([(); 2].map(|()| WorkspaceId::new()), AppId::new());
        let ids = [
            here(dir, game),
            store_id(dir, game, &known(one, app, 1)),
            store_id(dir, game, &known(other, app, 1)),
            store_id(dir, game, &known(one, app, 2)),
            store_id(dir, game, &known(one, AppId::new(), 1)),
            store_id(Path::new(BOB), game, &known(one, app, 1)),
            store_id(dir, game, &Keeps::Nothing),
            store_id(dir, game, &Keeps::Nothing),
        ];
        for (i, id) in ids.iter().enumerate() {
            assert!(!ids[..i].contains(id), "{i}");
        }
        assert_eq!(store_id(dir, game, &known(one, app, 1)), ids[1]);
    }

    #[test]
    fn a_store_somebody_plays_with_isnt_lost() {
        let dir = tempfile::tempdir().unwrap();
        let stores = dir.path().join("game-stores");
        std::fs::create_dir_all(dir.path().join("instances")).unwrap();
        let id = store_id(Path::new(ALICE), GameId::new(), &Keeps::Nothing);
        std::fs::create_dir_all(stores.join(id.to_string())).unwrap();
        let lost = || lost(dir.path(), &stores).unwrap();
        let (one, two) = (InUse::of(id), InUse::of(id));
        assert_eq!(lost(), []);
        drop(one);
        assert_eq!(lost(), []);
        drop(two);
        assert_eq!(lost(), [id]);
    }

    #[test]
    fn a_store_is_one_accounts_on_one_server_for_one_game() {
        let (game, other) = (GameId::new(), GameId::new());
        let elsewhere = ALICE.replace("/aa/", "/bb/");
        let ids = [
            here(Path::new(ALICE), game),
            here(Path::new(ALICE), other),
            here(Path::new(BOB), game),
            here(Path::new(&elsewhere), game),
        ];
        for (i, id) in ids.iter().enumerate() {
            assert!(!ids[..i].contains(id));
        }
        // Wherever the data folder is, and in the next version of the app.
        let moved = Path::new("/elsewhere").join(ALICE);
        assert_eq!(here(&moved, game), ids[0]);
    }

    #[test]
    fn only_a_store_without_an_account_is_lost() {
        let dir = tempfile::tempdir().unwrap();
        let stores = dir.path().join("game-stores");
        let make = |account: &str, game| {
            let account = dir.path().join(account);
            let id = here(&account, game);
            std::fs::create_dir_all(stores.join(id.to_string())).unwrap();
            std::fs::create_dir_all(account.join(NAMES)).unwrap();
            std::fs::write(account.join(NAMES).join(id.to_string()), "").unwrap();
            id
        };
        let (game, other) = (GameId::new(), GameId::new());
        let (alices, bobs) = (make(ALICE, game), make(BOB, game));
        std::fs::write(stores.join("something else"), "").unwrap();
        std::fs::write(dir.path().join("instances/known.json"), "").unwrap();
        let lost = || lost(dir.path(), &stores).unwrap();
        assert_eq!(lost(), []);
        let_go(&dir.path().join(ALICE), here(Path::new(BOB), other)).unwrap();
        assert_eq!(lost(), [], "she never had that one");
        let_go(&dir.path().join(ALICE), alices).unwrap();
        assert_eq!(lost(), [alices]);
        std::fs::remove_dir_all(dir.path().join(BOB)).unwrap();
        assert_eq!(lost().len(), 2);
        assert!(lost().contains(&bobs));
    }
}
