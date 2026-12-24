//! What games keep, a store for each account and game. The game window makes and deletes
//! them: on a Mac they're the system's, elsewhere a folder. Here is which there are.
//!
//! Two names stand for a store: an empty file among the account's own, which goes when the
//! account signs out or the server takes the game away, and a folder in `game-stores`. A
//! folder without such a file is lost, and forgotten at the next look: right after, or when
//! the app starts. So it's enough that a file goes, whatever deletes it.

use std::collections::HashSet;
use std::io::ErrorKind::NotFound;
use std::path::Path;

use sha2::{Digest as _, Sha256};
use tokio::sync::Mutex;
use yapp_domain::GameId;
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

/// The store of `game` for the account whose folder for games is `dir`: a name that tells
/// neither server, account nor game.
fn store_id(dir: &Path, game: GameId) -> StoreId {
    let part = |path: Option<&Path>| {
        let name = path.and_then(Path::file_name).unwrap_or_default();
        name.to_string_lossy().into_owned()
    };
    let (account, server) = (part(Some(dir)), part(dir.parent()));
    let hash = Sha256::digest(format!("yapp game store\n{server}\n{account}\n{game}"));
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

/// The account whose folder for games is `dir` lets go of all stores but those of `games`.
pub(super) fn keep_only_of(dir: &Path, games: &HashSet<GameId>) -> Result<()> {
    let names = games.iter().map(|game| store_id(dir, *game).to_string());
    let names: HashSet<_> = names.collect();
    keep_only(&dir.join(NAMES), |name| names.contains(name))
}

/// The account whose folder for games is `dir` lets go of the store of `game`.
fn let_go(dir: &Path, game: GameId) -> Result<()> {
    let store = store_id(dir, game).to_string();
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

/// The stores under `stores` that no account here has. An error if that can't be told: then
/// none is forgotten.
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
    Ok(lost)
}

impl GameWindow {
    /// Write down that the account whose folder for games is `dir` has a store for `game`.
    pub(super) async fn make_store(
        &self,
        files: &KeptFiles,
        dir: std::path::PathBuf,
        game: GameId,
    ) -> Result<StoreId> {
        let _turn = TURN.lock().await;
        let id = store_id(&dir, game);
        let folder = self.stores().join(id.to_string());
        // Nothing once the account has signed out.
        files
            .unless_ended(move || {
                let names = dir.join(NAMES);
                std::fs::create_dir_all(&names)?;
                std::fs::write(names.join(id.to_string()), "")?;
                std::fs::create_dir_all(folder)?;
                Ok(id)
            })
            .await
    }

    /// Delete what games kept for accounts that signed out, and games that were taken away.
    /// Call it when the app starts and when an account signed out. What can't be deleted now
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

    /// Delete what `game` kept for the account whose folder for games is `dir`, now. It keeps
    /// the store's name until that worked: without it the game would open with the old saves.
    pub(super) async fn forget_saves(
        &self,
        files: &KeptFiles,
        dir: std::path::PathBuf,
        game: GameId,
    ) -> Result<()> {
        let _turn = TURN.lock().await;
        self.empty(store_id(&dir, game)).await?;
        files.unless_ended(move || let_go(&dir, game)).await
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

    #[test]
    fn a_store_is_one_accounts_on_one_server_for_one_game() {
        let (game, other) = (GameId::new(), GameId::new());
        let elsewhere = ALICE.replace("/aa/", "/bb/");
        let ids = [
            store_id(Path::new(ALICE), game),
            store_id(Path::new(ALICE), other),
            store_id(Path::new(BOB), game),
            store_id(Path::new(&elsewhere), game),
        ];
        for (i, id) in ids.iter().enumerate() {
            assert!(!ids[..i].contains(id));
        }
        // Wherever the data folder is, and in the next version of the app.
        let moved = Path::new("/elsewhere").join(ALICE);
        assert_eq!(store_id(&moved, game), ids[0]);
    }

    #[test]
    fn only_a_store_without_an_account_is_lost() {
        let dir = tempfile::tempdir().unwrap();
        let stores = dir.path().join("game-stores");
        let make = |account: &str, game| {
            let account = dir.path().join(account);
            let id = store_id(&account, game);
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
        let_go(&dir.path().join(ALICE), other).unwrap();
        assert_eq!(lost(), [], "she never had that one");
        let_go(&dir.path().join(ALICE), game).unwrap();
        assert_eq!(lost(), [alices]);
        std::fs::remove_dir_all(dir.path().join(BOB)).unwrap();
        assert_eq!(lost().len(), 2);
        assert!(lost().contains(&bobs));
    }
}
