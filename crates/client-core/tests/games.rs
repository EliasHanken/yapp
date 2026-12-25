//! Games from the client (`games.v1`, ADR-0021): fetched once and checked, played by a
//! program of their own, and forgotten with the game or the account. The program here is a
//! script that does what the real window says it does.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually, server_config};
use yapp_client_core::{ClientError, ClientHandle, GameNow, GameStop, GameWindow};
use yapp_domain::GameId;
use yapp_protocol::games::GameKind;
use yapp_server::app::Config;
use yapp_server::games::operator;
use yapp_server::storage::ObjectStore;

const T: Duration = Duration::from_secs(10);

/// Opens, writes down its package, keeps something in its store, and leaves when asked.
const WINDOW: &str = r#"#!/bin/sh
read -r start
field() { printf %s "$start" | sed "s/.*\"$1\":\"*\([^\",}]*\).*/\1/"; }
store=$(field store); stores=$(field stores)
case "$start" in
*'"play"'*)
  head -c "$(field size)" > "$stores/$store/seen" || exit 1
  echo opened
  read ask; echo ended closed;;
*'"forget"'*)
  [ -e "$stores/stuck" ] && { echo ended failed; exit; }
  echo "$store" >> "$stores/forgotten.txt"; echo forgotten;;
esac
"#;

struct Here {
    env: Env,
    store: ObjectStore,
    window: GameWindow,
}

impl Here {
    async fn new(pool: PgPool, script: &str) -> Here {
        let objects = tempfile::tempdir().unwrap().keep();
        let config = Config {
            objects_dir: objects.clone(),
            ..server_config()
        };
        let env = Env::with_config(pool, config).await;
        let program = env.dir.path().join("window");
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        Here {
            window: GameWindow {
                program,
                data_dir: env.dir.path().join("alice"),
            },
            store: ObjectStore::local(objects),
            env,
        }
    }

    async fn add(&self, name: &str, page: &str) {
        let dir = tempfile::tempdir().unwrap();
        let note =
            format!("name = {name:?}\nmaker = \"Ada\"\nversion = \"1\"\nlicence = \"MIT\"\n");
        std::fs::write(dir.path().join(operator::NOTE), note).unwrap();
        std::fs::write(dir.path().join("index.html"), page).unwrap();
        let added = operator::add(&self.env.pool, &self.store, dir.path()).await;
        added.unwrap();
    }

    fn stores(&self) -> PathBuf {
        self.window.data_dir.join("game-stores")
    }

    /// What the open windows saw of their packages.
    fn seen(&self) -> Vec<String> {
        let text = |path: PathBuf| std::fs::read(path).ok();
        let stores = names(&self.stores()).into_iter();
        stores
            .filter_map(|store| text(self.stores().join(store).join("seen")))
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .collect()
    }
}

fn names(folder: &Path) -> Vec<String> {
    let Ok(found) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let name = |e: std::io::Result<std::fs::DirEntry>| e.unwrap().file_name();
    let mut names: Vec<_> = found.map(|e| name(e).into_string().unwrap()).collect();
    names.sort();
    names
}

async fn the_game(client: &ClientHandle) -> GameId {
    assert!(eventually(T, || async { client.games().len() == 1 }).await);
    client.games()[0].id
}

async fn becomes(client: &ClientHandle, game: GameId, now: GameNow) {
    let there = eventually(T, || async { client.game_now(game) == now }).await;
    assert!(there, "{:?}, not {now:?}", client.game_now(game));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_game_is_played_and_closed(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    here.add("Snake", "<p>snake").await;
    let alice = here.env.client("alice").await;
    let game = the_game(&alice).await;
    assert_eq!(alice.game_now(game), GameNow::Closed);
    alice.play_game(game, here.window.clone()).await.unwrap();
    assert!(alice.game_now(game).is_on());
    becomes(&alice, game, GameNow::Open).await;
    let seen = here.seen();
    assert!(seen.len() == 1 && seen[0].ends_with("<p>snake"), "{seen:?}");
    alice.stop_game(game);
    becomes(&alice, game, GameNow::Closed).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_package_that_isnt_the_approved_one_is_never_played(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    here.add("Snake", "<p>snake").await;
    let package: uuid::Uuid = sqlx::query_scalar("SELECT package FROM games")
        .fetch_one(&here.env.pool)
        .await
        .unwrap();
    std::fs::write(here.store.path(&package.to_string()), "other").unwrap();
    sqlx::query("UPDATE games SET size = 5")
        .execute(&here.env.pool)
        .await
        .unwrap();
    let alice = here.env.client("alice").await;
    let game = the_game(&alice).await;
    alice.play_game(game, here.window.clone()).await.unwrap();
    becomes(&alice, game, GameNow::Stopped(GameStop::NotFetched)).await;
    assert_eq!(here.seen(), [""; 0]);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_window_that_dies_is_said_and_can_be_opened_again(pool: PgPool) {
    let here = Here::new(pool, "#!/bin/sh\necho opened\nexit 1").await;
    here.add("Snake", "<p>snake").await;
    let alice = here.env.client("alice").await;
    let game = the_game(&alice).await;
    alice.play_game(game, here.window.clone()).await.unwrap();
    becomes(&alice, game, GameNow::Stopped(GameStop::Crashed)).await;
    std::fs::write(&here.window.program, WINDOW).unwrap();
    alice.play_game(game, here.window.clone()).await.unwrap();
    becomes(&alice, game, GameNow::Open).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_game_that_was_taken_away_is_forgotten(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    here.add("Snake", "<p>snake").await;
    let alice = here.env.client("alice").await;
    let game = the_game(&alice).await;
    alice.play_game(game, here.window.clone()).await.unwrap();
    becomes(&alice, game, GameNow::Open).await;
    let store = names(&here.stores());

    alice.forget_gone_games(&here.window).await.unwrap();
    assert_eq!(names(&here.stores()), store, "it's still offered");
    assert_eq!(alice.game_now(game), GameNow::Open);

    let removed = operator::remove(&here.env.pool, &here.store, "Snake").await;
    assert_eq!(removed.unwrap(), Some(game));
    alice.fetch_games().await.unwrap();
    assert!(alice.games().is_empty());
    alice.forget_gone_games(&here.window).await.unwrap();
    assert_eq!(alice.game_now(game), GameNow::Closed);
    assert_eq!(names(&here.stores()), ["forgotten.txt"]);
    let forgotten = std::fs::read_to_string(here.stores().join("forgotten.txt")).unwrap();
    assert_eq!(forgotten.trim(), store[0]);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_game_this_app_doesnt_know_how_to_play_keeps_its_saves(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    here.add("Snake", "<p>snake").await;
    let alice = here.env.client("alice").await;
    let game = the_game(&alice).await;
    alice.play_game(game, here.window.clone()).await.unwrap();
    becomes(&alice, game, GameNow::Open).await;
    alice.stop_game(game);
    becomes(&alice, game, GameNow::Closed).await;
    let mut other = alice.games()[0].clone();
    other.kind = GameKind::Unknown;
    alice.pretend_games(vec![other]);
    assert!(alice.games().is_empty());
    alice.forget_gone_games(&here.window).await.unwrap();
    assert_eq!(here.seen().len(), 1);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_games_saves_go_when_somebody_says_so(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    here.add("Snake", "<p>snake").await;
    let alice = here.env.client("alice").await;
    let game = the_game(&alice).await;
    alice.play_game(game, here.window.clone()).await.unwrap();
    becomes(&alice, game, GameNow::Open).await;
    alice.forget_saves(game, &here.window).await.unwrap();
    assert_eq!(alice.game_now(game), GameNow::Closed);
    assert_eq!(names(&here.stores()), ["forgotten.txt"]);
    alice.play_game(game, here.window.clone()).await.unwrap();
    becomes(&alice, game, GameNow::Open).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn saves_that_cant_be_deleted_are_said_and_can_be_tried_again(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    here.add("Snake", "<p>snake").await;
    let alice = here.env.client("alice").await;
    let game = the_game(&alice).await;
    alice.play_game(game, here.window.clone()).await.unwrap();
    becomes(&alice, game, GameNow::Open).await;
    let stuck = here.stores().join("stuck");
    std::fs::write(&stuck, "").unwrap();
    let told = alice.forget_saves(game, &here.window).await;
    assert!(
        matches!(told, Err(ClientError::SavesNotDeleted)),
        "{told:?}"
    );
    std::fs::remove_file(stuck).unwrap();
    here.window.forget_lost().await.unwrap();
    assert_eq!(names(&here.stores()).len(), 1, "still the account's");
    alice.forget_saves(game, &here.window).await.unwrap();
    assert_eq!(names(&here.stores()), ["forgotten.txt"]);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn signing_out_closes_the_game_and_forgets_what_it_kept(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    here.add("Snake", "<p>snake").await;
    let alice = here.env.client("alice").await;
    let game = the_game(&alice).await;
    alice.play_game(game, here.window.clone()).await.unwrap();
    becomes(&alice, game, GameNow::Open).await;
    here.window.forget_lost().await.unwrap();
    assert_eq!(names(&here.stores()).len(), 1, "alice is still here");
    alice.logout().await.unwrap();
    here.window.forget_lost().await.unwrap();
    assert_eq!(names(&here.stores()), ["forgotten.txt"]);
}
