//! Games from the client (`games.v1`, ADR-0021): fetched once and checked, played by a
//! program of their own, and forgotten with the game or the account. The program here is a
//! script that does what the real window says it does.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::Method;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, PW, back_online, eventually, gone_offline, http, server_config};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use yapp_client_core::game_inside::{Act, At, Held, Mouse, PictureId, Place, ToPage};
use yapp_client_core::{
    ClientError, ClientEvent, ClientHandle, GameNow, GamePlace, GameStop, GameWindow, MayOpen,
    NotShown, ProgramThere,
};
use yapp_domain::{AppId, ChannelId, GameId, UserId};
use yapp_protocol::games::GameKind;
use yapp_server::app::Config;
use yapp_server::games::operator;
use yapp_server::games::shipped::Page as Shipped;
use yapp_server::storage::ObjectStore;
use yapp_server::testing::insert_channel;

const T: Duration = support::PATIENCE;

/// Opens, writes down its package, keeps something in its store, and leaves when asked.
const WINDOW: &str = r#"#!/bin/sh
read -r start
field() { printf %s "$start" | sed "s/.*\"$1\":\"*\([^\",}]*\).*/\1/"; }
store=$(field store); stores=$(field stores)
case "$start" in
*'"play"'*)
  head -c "$(field size)" > "$stores/$store/seen" || exit 1
  echo opened
  while read -r ask && [ "$ask" = show ]; do :; done; echo ended closed;;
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
        Here::with(pool, script, server_config()).await
    }

    async fn with(pool: PgPool, script: &str, config: Config) -> Here {
        let objects = tempfile::tempdir().unwrap().keep();
        let config = Config {
            objects_dir: objects.clone(),
            ..config
        };
        let env = Env::with_config(pool, config).await;
        let program = env.dir.path().join("window");
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        Here {
            window: GameWindow {
                program,
                data_dir: env.dir.path().join("alice"),
                may_open: MayOpen::default(),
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
        let added = operator::add(
            &self.env.pool,
            &self.store,
            dir.path(),
            operator::NoUse::Refuse,
        )
        .await;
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

/// As [`WINDOW`], but it can be inside the app: it says a new number each time it's asked in.
const INSIDE: &str = r#"#!/bin/sh
read -r start
size=$(printf %s "$start" | sed 's/.*"size":\([0-9]*\).*/\1/')
head -c "$size" >/dev/null
number=6
case "$start" in *'"inside":{"width":520.0'*) number=7; echo picture 7;; esac
echo opened
while read -r ask; do case "$ask" in
  leave) echo ended closed; exit;;
  out) echo own-window;;
  'in {'*) number=$((number + 1)); echo picture $number;;
  'page {"keys":true}') echo picture 99;;
esac; done
"#;

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_game_is_played_inside_the_app_and_out_of_it(pool: PgPool) {
    let here = Here::new(pool, INSIDE).await;
    here.add("Snake", "<p>snake").await;
    let alice = here.env.client("alice").await;
    let game = the_game(&alice).await;
    let place = Place::new(520.0, 300.0, 2.0).unwrap();
    let shows = |number| {
        let picture = PictureId::new(number);
        let alice = &alice;
        async move {
            let there = eventually(T, || async { alice.game_picture(game) == picture }).await;
            assert!(there, "not number {number}");
        }
    };
    let play_inside = || alice.play_game_inside(game, here.window.clone(), place);

    play_inside().unwrap();
    becomes(&alice, game, GameNow::Open).await;
    shows(7).await;
    alice.take_game_out(game);
    shows(0).await;
    assert_eq!(alice.game_now(game), GameNow::Open, "it goes on");
    play_inside().unwrap();
    shows(8).await;
    alice.tell_game(game, ToPage::Keys(true));
    shows(99).await;
    alice.stop_game(game);
    becomes(&alice, game, GameNow::Closed).await;
    assert_eq!(alice.game_picture(game), None);

    alice.play_game(game, here.window.clone()).await.unwrap();
    becomes(&alice, game, GameNow::Open).await;
    assert_eq!(alice.game_picture(game), None, "nobody asked for a place");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_friend_sees_a_game_that_is_inside_the_app(pool: PgPool) {
    let here = Here::new(pool, INSIDE).await;
    here.add("Snake", "<p>snake").await;
    let (alice, bob) = (here.env.client("alice").await, here.env.client("bob").await);
    back_online(&[&alice, &bob]).await;
    let game = the_game(&alice).await;
    let channel = here.env.s.a_general;
    let inside = Place::new(520.0, 300.0, 2.0);
    let begins = |seen_in| alice.begin_game(game, seen_in, inside, here.window.clone());

    begins(Some(channel)).await.unwrap();
    becomes(&alice, game, GameNow::Open).await;
    assert!(
        alice.game_picture(game).is_some(),
        "its picture comes first"
    );
    sees(&bob, channel, &[(game, vec![alice.user_id()])]).await;
    // Begun again by yourself: it stays where it is, and nobody sees it any more.
    begins(None).await.unwrap();
    sees(&bob, channel, &[]).await;
    assert!(alice.game_picture(game).is_some());
}

/// Writes down what it's asked, beside itself.
const LISTENS: &str = r#"#!/bin/sh
read -r start
size=$(printf %s "$start" | sed 's/.*"size":\([0-9]*\).*/\1/')
dd bs=1 count="$size" >/dev/null 2>&1
echo opened
while read -r ask; do echo "$ask" >>"$0.asked"; [ "$ask" = leave ] && { echo ended closed; exit; }; done
"#;

fn moved(x: f64) -> ToPage {
    ToPage::Mouse(Mouse {
        act: Act::Move,
        at: At { x, y: 1.0 },
        held: Held::default(),
    })
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_is_said_while_the_game_is_fetched_reaches_it(pool: PgPool) {
    let here = Here::new(pool, LISTENS).await;
    here.add("Snake", "<p>snake").await;
    let package: uuid::Uuid = sqlx::query_scalar("SELECT package FROM games")
        .fetch_one(&here.env.pool)
        .await
        .unwrap();
    // The server reads it from a pipe that says nothing yet: a slow package.
    let path = here.store.path(&package.to_string());
    let bytes = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let made = std::process::Command::new("mkfifo").arg(&path).status();
    assert!(made.unwrap().success());

    let alice = here.env.client("alice").await;
    let game = the_game(&alice).await;
    let place = Place::new(520.0, 300.0, 2.0).unwrap();
    alice
        .play_game_inside(game, here.window.clone(), place)
        .unwrap();
    (0..100).for_each(|x| alice.tell_game(game, moved(f64::from(x))));
    alice.tell_game(game, ToPage::Shown(false));
    alice.take_game_out(game);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(alice.game_now(game), GameNow::Fetching);
    tokio::task::spawn_blocking(move || std::fs::write(path, bytes));
    becomes(&alice, game, GameNow::Open).await;
    alice.tell_game(game, moved(7.0));
    alice.stop_game(game);
    becomes(&alice, game, GameNow::Closed).await;

    let asked = std::fs::read_to_string(here.window.program.with_extension("asked")).unwrap();
    let asked: Vec<_> = asked.lines().collect();
    let (moves, last) = (&asked[2..asked.len() - 1], asked.last());
    assert_eq!(asked[..2], [r#"page {"shown":false}"#, "out"]);
    assert!(moves.len() == 1 && moves[0].contains("7.0"), "{moves:?}");
    assert_eq!(last, Some(&"leave"));
}

/// Says its picture and that it's there again and again, whatever it's asked.
const REPEATS: &str = r#"#!/bin/sh
read -r start
size=$(printf %s "$start" | sed 's/.*"size":\([0-9]*\).*/\1/')
head -c "$size" >/dev/null
echo opened
while read -r ask; do
  [ "$ask" = leave ] && { echo ended closed; exit; }
  for i in 1 2 3 4 5; do echo picture 7; echo opened; done
done
"#;

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_game_nobody_wants_inside_shows_nothing_there(pool: PgPool) {
    let here = Here::new(pool, REPEATS).await;
    here.add("Snake", "<p>snake").await;
    let alice = here.env.client("alice").await;
    let game = the_game(&alice).await;
    let place = Place::new(520.0, 300.0, 2.0).unwrap();
    let play_inside = || alice.play_game_inside(game, here.window.clone(), place);
    let shows = async |right| {
        assert!(eventually(T, || async { alice.game_picture(game) == right }).await);
    };
    play_inside().unwrap();
    becomes(&alice, game, GameNow::Open).await;
    let mut events = alice.events();
    alice.tell_game(game, ToPage::Keys(true));
    shows(PictureId::new(7)).await;
    alice.take_game_out(game);
    assert_eq!(alice.game_picture(game), None, "at once");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(alice.game_picture(game), None, "it says one though");
    let mut said = 0;
    while let Ok(event) = events.try_recv() {
        said += u32::from(matches!(event, ClientEvent::GameNowChanged { .. }));
    }
    assert_eq!(said, 2, "one for the picture and one without");
    play_inside().unwrap();
    shows(PictureId::new(7)).await;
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

/// Where the package of the only game is on the server, and its packed copy.
async fn files(here: &Here) -> [PathBuf; 2] {
    let package = sqlx::query_scalar("SELECT package FROM games");
    let package: uuid::Uuid = package.fetch_one(&here.env.pool).await.unwrap();
    [package.to_string(), format!("{package}.gz")].map(|key| here.store.path(&key))
}

/// How many packages the apps under `folder` keep.
fn kept_packages(folder: &Path) -> usize {
    let folders = names(folder).into_iter().map(|name| folder.join(name));
    let count = |one: PathBuf| match one.file_name().is_some_and(|name| name == "packages") {
        true => names(&one).len(),
        false => kept_packages(&one),
    };
    folders.filter(|one| one.is_dir()).map(count).sum()
}

/// What becomes of the only game, a large one, once `change` was made to its two files.
async fn plays(here: &Here, change: impl FnOnce([PathBuf; 2]), wanted: GameNow) {
    here.add("Snake", &"<p>snake".repeat(1000)).await;
    change(files(here).await);
    let alice = here.env.client("alice").await;
    let game = the_game(&alice).await;
    alice.play_game(game, here.window.clone()).await.unwrap();
    becomes(&alice, game, wanted).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_package_that_comes_packed_is_played(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    // So it can only have come from the copy.
    let spoil = |[package, _]: [PathBuf; 2]| std::fs::write(package, "other").unwrap();
    plays(&here, spoil, GameNow::Open).await;
    let seen = here.seen();
    assert!(seen.len() == 1 && seen[0].ends_with(&"<p>snake".repeat(1000)));
    assert_eq!(kept_packages(here.env.dir.path()), 1);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_package_that_comes_as_it_is_is_played(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    let no_copy = |[_, copy]: [PathBuf; 2]| std::fs::remove_file(copy).unwrap();
    plays(&here, no_copy, GameNow::Open).await;
    assert_eq!(here.seen().len(), 1);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_little_that_unpacks_to_a_lot_is_never_played_or_kept(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    let bomb = |[_, copy]: [PathBuf; 2]| {
        let fast = flate2::Compression::fast();
        let mut to = flate2::write::GzEncoder::new(std::fs::File::create(copy).unwrap(), fast);
        for _ in 0..65 {
            to.write_all(&[0; 1024 * 1024]).unwrap();
        }
        to.finish().unwrap();
    };
    plays(&here, bomb, GameNow::Stopped(GameStop::NotFetched)).await;
    assert_eq!(here.seen(), [""; 0]);
    assert_eq!(kept_packages(here.env.dir.path()), 0);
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

    let removed = operator::remove(&here.env.pool, &here.store, &[], "Snake").await;
    assert_eq!(removed.unwrap().map(|gone| gone.id), Some(game));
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

// ---- played together (`games.together.v1`) ---------------------------------------------

/// Who sits at which game in `channel`, by `client`.
fn seen(client: &ClientHandle, channel: ChannelId) -> Vec<(GameId, Vec<UserId>)> {
    let games = client.games_played_in(channel).into_iter();
    games.map(|g| (g.game.id, g.players)).collect()
}

async fn sees(client: &ClientHandle, channel: ChannelId, wanted: &[(GameId, Vec<UserId>)]) {
    let there = eventually(T, || async { seen(client, channel) == wanted }).await;
    assert!(there, "{:?}, not {wanted:?}", seen(client, channel));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_friend_sees_that_you_play_and_plays_too(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    here.add("Snake", "<p>snake").await;
    let (alice, bob) = (here.env.client("alice").await, here.env.client("bob").await);
    back_online(&[&alice, &bob]).await;
    let game = the_game(&alice).await;
    let channel = here.env.s.a_general;
    let place = GamePlace { game, channel };
    let [a, b] = [alice.user_id(), bob.user_id()];

    // By yourself: nobody hears.
    alice.play_game(game, here.window.clone()).await.unwrap();
    becomes(&alice, game, GameNow::Open).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    sees(&bob, channel, &[]).await;

    // It's open already: now it's shown.
    alice
        .play_game_in(place, here.window.clone())
        .await
        .unwrap();
    sees(&bob, channel, &[(game, vec![a])]).await;
    sees(&alice, channel, &[(game, vec![a])]).await;
    the_game(&bob).await;
    let bobs = GameWindow {
        data_dir: here.env.dir.path().join("bob"),
        ..here.window.clone()
    };
    bob.play_game_in(place, bobs).await.unwrap();
    sees(&alice, channel, &[(game, vec![a, b])]).await;

    // Kept to yourself, it goes on.
    alice.keep_game_to_yourself();
    sees(&bob, channel, &[(game, vec![b])]).await;
    assert_eq!(alice.game_now(game), GameNow::Open);
    // Closed, it's gone there too.
    bob.stop_game(game);
    sees(&alice, channel, &[]).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn after_the_server_was_away_you_sit_again_by_yourself(pool: PgPool) {
    let mut here = Here::new(pool, WINDOW).await;
    here.add("Snake", "<p>snake").await;
    let (alice, bob) = (here.env.client("alice").await, here.env.client("bob").await);
    back_online(&[&alice, &bob]).await;
    let game = the_game(&alice).await;
    let channel = here.env.s.a_general;
    let place = GamePlace { game, channel };
    alice
        .play_game_in(place, here.window.clone())
        .await
        .unwrap();
    let both = [(game, vec![alice.user_id()])];
    sees(&bob, channel, &both).await;

    here.env.stop_server().await;
    gone_offline(&[&alice, &bob]).await;
    assert_eq!(seen(&bob, channel), [], "nobody is known of meanwhile");
    here.env.start_server().await;
    back_online(&[&alice, &bob]).await;
    sees(&bob, channel, &both).await;
    assert_eq!(alice.shown_game(), Some(place));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn turned_off_everyone_gets_up_and_nobody_sits_again(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    here.add("Snake", "<p>snake").await;
    let (alice, bob) = (here.env.client("alice").await, here.env.client("bob").await);
    back_online(&[&alice, &bob]).await;
    let game = the_game(&bob).await;
    let channel = here.env.s.a_general;
    let place = GamePlace { game, channel };
    let mut told = bob.events();
    bob.play_game_in(place, here.window.clone()).await.unwrap();
    let bobs = [(game, vec![bob.user_id()])];
    sees(&alice, channel, &bobs).await;

    let community = here.env.s.ws_a;
    alice.set_games(community, false).await.unwrap();
    assert!(!alice.games_on_in(community));
    sees(&alice, channel, &[]).await;
    let kept = eventually(T, || async { bob.shown_game().is_none() }).await;
    assert!(kept, "it's only bob's now");
    assert_eq!(bob.game_now(game), GameNow::Open);
    assert!(eventually(T, || async { !bob.games_on_in(community) }).await);

    // Asked for all the same, the server says no, and why.
    bob.play_game_in(place, here.window.clone()).await.unwrap();
    let why = tokio::time::timeout(T, async {
        loop {
            if let ClientEvent::GameNotShown { why, .. } = told.recv().await.unwrap() {
                return why;
            }
        }
    });
    let NotShown::Other(why) = why.await.unwrap() else {
        panic!("the server's own words")
    };
    assert!(why.contains("turned off"), "{why}");

    alice.set_games(community, true).await.unwrap();
    assert!(eventually(T, || async { bob.games_on_in(community) }).await);
    bob.play_game_in(place, here.window.clone()).await.unwrap();
    sees(&alice, channel, &bobs).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn who_isnt_in_the_channel_sees_nothing_until_they_are(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    here.add("Snake", "<p>snake").await;
    let (alice, bob) = (here.env.client("alice").await, here.env.client("bob").await);
    back_online(&[&alice, &bob]).await;
    let game = the_game(&alice).await;
    let den = here.env.s.a_private;
    let place = GamePlace { game, channel: den };
    alice
        .play_game_in(place, here.window.clone())
        .await
        .unwrap();
    let hers = [(game, vec![alice.user_id()])];
    sees(&alice, den, &hers).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(seen(&bob, den), []);
    assert_eq!(bob.game_of(alice.user_id()), None);

    alice.add_channel_member(den, bob.user_id()).await.unwrap();
    sees(&bob, den, &hers).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn where_you_like_games_is_remembered_on_this_device(pool: PgPool) {
    let env = Env::new(pool).await;
    let config = env.config(env.origin(), "alice");
    let alice = env.client("alice").await;
    assert!(!alice.games_go_out(), "until you choose");
    alice.shutdown().await;
    for out in [true, false] {
        let alice = ClientHandle::restore(config.clone())
            .await
            .unwrap()
            .unwrap();
        alice.keep_games_out(out);
        alice.shutdown().await;

        let alice = ClientHandle::restore(config.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(alice.games_go_out(), out, "another run");
        alice.shutdown().await;
    }
}

// ---- a table (`games.table.v1`) --------------------------------------------------------

/// Its page listens. It says what is written to `$0.says`, and what it hears is in `$0.heard`.
const TALKS: &str = r#"#!/bin/sh
read -r start
size=$(printf %s "$start" | sed 's/.*"size":\([0-9]*\).*/\1/')
dd bs=1 count="$size" >/dev/null 2>&1
echo opened
exec 3<>"$0.says"
while read -r line <&3; do printf '%s\n' "$line"; done &
while read -r ask; do case "$ask" in
  leave) kill $!; echo ended closed; exit;;
  hear*) printf '%s\n' "${ask#hear }" >>"$0.heard";;
esac; done
kill $!
"#;

/// A player's game window that does what [`TALKS`] says.
struct Page {
    window: GameWindow,
    read: usize,
}

impl Page {
    fn new(here: &Here, name: &str) -> Page {
        let program = here.env.dir.path().join(format!("window-{name}"));
        std::fs::write(&program, TALKS).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let says = program.with_extension("says");
        let made = std::process::Command::new("mkfifo").arg(says).status();
        assert!(made.unwrap().success());
        Page {
            window: GameWindow {
                program,
                data_dir: here.env.dir.path().join(name),
                may_open: MayOpen::default(),
            },
            read: 0,
        }
    }

    fn says(&self, line: &str) {
        let says = self.window.program.with_extension("says");
        let mut says = std::fs::OpenOptions::new().write(true).open(says).unwrap();
        writeln!(says, "talk {line}").unwrap();
    }

    fn heard(&self) -> Vec<String> {
        let heard = std::fs::read_to_string(self.window.program.with_extension("heard"));
        let heard = heard.unwrap_or_default();
        heard.lines().skip(self.read).map(str::to_owned).collect()
    }

    /// Waits until it hears that it has a seat.
    async fn sits(&mut self) {
        let sits =
            |line: &String| line.starts_with(r#"{"here":{"me":"#) && line != NOBODY && line != AWAY;
        let at = || self.heard().iter().position(sits);
        assert!(
            eventually(T, || async { at().is_some() }).await,
            "{:?}",
            self.heard()
        );
        self.read += at().unwrap() + 1;
    }

    /// Waits until it hears `line`: everything it heard up to that.
    async fn hears(&mut self, line: &str) -> Vec<String> {
        let at = |heard: Vec<String>| heard.iter().position(|l| l == line);
        let there = eventually(T, || async { at(self.heard()).is_some() }).await;
        let mut heard = self.heard();
        assert!(there, "{line}: only {heard:?}");
        heard.truncate(at(heard.clone()).unwrap() + 1);
        self.read += heard.len();
        heard
    }
}

const NOBODY: &str = r#"{"here":{"me":null,"lead":null,"people":[],"program":false}}"#;
/// At no table, but only as nobody is at her computer.
const AWAY: &str = r#"{"here":{"me":null,"lead":null,"people":[],"program":true}}"#;

fn here(me: u8, lead: u8, people: &[(u8, &str)]) -> String {
    let people = people.iter();
    let people = people.map(|(seat, name)| format!(r#"{{"seat":{seat},"name":"{name}"}}"#));
    let people = people.collect::<Vec<_>>().join(",");
    format!(r#"{{"here":{{"me":{me},"lead":{lead},"people":[{people}],"program":false}}}}"#)
}

/// Alice and Bob, who are seen playing in #general, with pages that haven't said a word yet.
async fn two_play(here: &Here) -> ([ClientHandle; 2], [Page; 2], GamePlace) {
    here.add("Pong", "<p>pong").await;
    let two = [here.env.client("alice").await, here.env.client("bob").await];
    back_online(&[&two[0], &two[1]]).await;
    let pages = [Page::new(here, "alice"), Page::new(here, "bob")];
    let channel = here.env.s.a_general;
    let game = the_game(&two[0]).await;
    the_game(&two[1]).await;
    let place = GamePlace { game, channel };
    let mut players = Vec::new();
    for (client, page) in two.iter().zip(&pages) {
        client
            .play_game_in(place, page.window.clone())
            .await
            .unwrap();
        players.push(client.user_id());
        sees(&two[0], channel, &[(game, players.clone())]).await;
        becomes(client, game, GameNow::Open).await;
    }
    (two, pages, place)
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn two_pages_talk_to_each_other(pool: PgPool) {
    let env = Here::new(pool, WINDOW).await;
    let ([alice, bob], [mut hers, mut his], place) = two_play(&env).await;
    let tables = || env.env.state.tables.count();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(tables(), (0, 0), "a page that doesn't talk takes no table");

    hers.says(r#""listens""#);
    let heard = hers.hears(&here(1, 1, &[(1, "Alice")])).await;
    assert_eq!(heard.len(), 1, "{heard:?}");
    his.says(r#""listens""#);
    let both = [(1, "Alice"), (2, "Bob")];
    his.hears(&here(2, 1, &both)).await;
    hers.hears(&here(1, 1, &both)).await;

    his.says(r#"{"say":{"to":"lead","m":{"x":0.30000000000000004}}}"#);
    let right = r#"{"say":{"from":{"seat":2},"m":{"x":0.30000000000000004}}}"#;
    hers.hears(right).await;
    hers.says(r#"{"now":{"m":[4,2]}}"#);
    his.hears(r#"{"now":{"from":{"seat":1},"m":[4,2]}}"#).await;
    // One that missed something is told again who is there.
    his.says(r#""afresh""#);
    his.hears(&here(2, 1, &both)).await;

    // That you block somebody a page never hears: it could tell the others.
    bob.block(alice.user_id()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(his.heard(), [""; 0]);
    his.says(r#""afresh""#);
    his.hears(&here(2, 1, &both)).await;

    // Kept to herself, she's at no table, and what she says goes nowhere.
    alice.keep_game_to_yourself();
    hers.hears(NOBODY).await;
    hers.says(r#"{"say":{"to":"all","m":"alone"}}"#);
    his.hears(&here(2, 2, &[(2, "Bob")])).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(his.heard(), [""; 0]);

    // Back: somebody new to the others, and told that she missed something.
    let again = hers.window.clone();
    alice.play_game_in(place, again).await.unwrap();
    let back = here(3, 2, &[(2, "Bob"), (3, "Alice")]);
    let heard = hers.hears(&back).await;
    assert_eq!(heard, [r#""missed""#, &back]);
    // Closed, his game is at no table any more.
    bob.stop_game(place.game);
    hers.hears(&here(3, 3, &[(3, "Alice")])).await;
}

/// What stands on `of`'s line at `place`, by `client`.
fn stands(client: &ClientHandle, place: GamePlace, of: UserId) -> Option<String> {
    let games = client.games_played_in(place.channel).into_iter();
    let mut here = games.filter(|g| g.game.id == place.game);
    let score = here.next()?.scores.remove(&of)?;
    Some(score.as_str().to_owned())
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn how_it_goes_stands_on_a_friends_line(pool: PgPool) {
    let mut env = Here::new(pool, WINDOW).await;
    let ([alice, bob], [hers, _], place) = two_play(&env).await;
    let a = alice.user_id();
    let reads = async |wanted: Option<&str>| {
        let now = || stands(&bob, place, a);
        let there = eventually(T, || async { now().as_deref() == wanted }).await;
        assert!(there, "{:?}, not {wanted:?}", now());
    };
    hers.says(r#"{"score":{"text":"4 of 6 tries"}}"#);
    reads(Some("4 of 6 tries")).await;
    assert_eq!(env.env.state.tables.count(), (0, 0), "it takes no table");

    // Of many only the last has to come.
    for n in 0..20 {
        hers.says(&format!(r#"{{"score":{{"text":"{n} points"}}}}"#));
    }
    reads(Some("19 points")).await;
    // What no line may say gets nowhere, and the one before stays.
    let long = format!(r#"{{"score":{{"text":"{}"}}}}"#, "9".repeat(41));
    for odd in [
        &long,
        r#"{"score":{"text":"9\u202e9"}}"#,
        r#"{"score":"9"}"#,
    ] {
        hers.says(odd);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    reads(Some("19 points")).await;

    // The server keeps none of it: after it was away, it's told again.
    env.env.stop_server().await;
    gone_offline(&[&alice, &bob]).await;
    env.env.start_server().await;
    back_online(&[&alice, &bob]).await;
    reads(Some("19 points")).await;

    hers.says(r#"{"score":{"text":""}}"#);
    reads(None).await;
}

/// The page isn't told where it's seen, and says nothing anew there by itself.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn how_it_went_in_a_private_channel_is_never_read_in_the_next(pool: PgPool) {
    let env = Here::new(pool, WINDOW).await;
    let ([alice, bob], [hers, _], general) = two_play(&env).await;
    let (a, game) = (alice.user_id(), general.game);
    let den = GamePlace {
        channel: env.env.s.a_private,
        ..general
    };
    let moves_to = async |to: Option<GamePlace>| {
        match to {
            Some(place) => (alice.play_game_in(place, hers.window.clone()).await).unwrap(),
            None => (alice.play_game(game, hers.window.clone()).await).unwrap(),
        }
        for place in [den, general] {
            let sits = || {
                let games = alice.games_played_in(place.channel).into_iter();
                let here = games.filter(|g| g.game.id == game);
                here.flat_map(|g| g.players).any(|player| player == a)
            };
            let there = eventually(T, || async { sits() == (to == Some(place)) }).await;
            assert!(there, "{to:?}");
        }
    };
    let stays_unread = async || {
        for _ in 0..30 {
            assert_eq!(stands(&bob, general, a), None);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    moves_to(Some(den)).await;
    // Until it stands: the channel may see her there before her own app hears that she sits, and
    // what the page says in between is taken to be from where she was.
    let said = || async {
        let there = stands(&alice, den, a).as_deref() == Some("private 3:1 over Mira");
        if !there {
            hers.says(r#"{"score":{"text":"private 3:1 over Mira"}}"#);
        }
        there
    };
    assert!(eventually(T, said).await);
    moves_to(Some(general)).await;
    stays_unread().await;

    // And what it says while nobody sees you play.
    moves_to(None).await;
    hers.says(r#"{"score":{"text":"alone"}}"#);
    tokio::time::sleep(Duration::from_millis(300)).await;
    moves_to(Some(general)).await;
    stays_unread().await;

    hers.says(r#"{"score":{"text":"1:0"}}"#);
    let now = || async { stands(&bob, general, a).as_deref() == Some("1:0") };
    assert!(eventually(T, now).await, "what it says there is read there");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn after_the_server_was_away_the_pages_talk_again(pool: PgPool) {
    let mut env = Here::new(pool, WINDOW).await;
    let ([alice, bob], [mut hers, mut his], _) = two_play(&env).await;
    hers.says(r#""listens""#);
    hers.hears(&here(1, 1, &[(1, "Alice")])).await;
    his.says(r#""listens""#);
    his.hears(&here(2, 1, &[(1, "Alice"), (2, "Bob")])).await;

    env.env.stop_server().await;
    gone_offline(&[&alice, &bob]).await;
    hers.hears(NOBODY).await;
    his.hears(NOBODY).await;
    env.env.start_server().await;
    back_online(&[&alice, &bob]).await;
    let say = |m: &str| format!(r#"{{"say":{{"to":"all","m":{m}}}}}"#);
    // Whoever is back first has seat 1 and leads.
    let two = |heard: &[String]| {
        heard
            .iter()
            .any(|l| l.contains(r#""name":"Alice"},{"#) || l.contains(r#""name":"Bob"},{"#))
    };
    let there = eventually(Duration::from_secs(30), || async {
        two(&hers.heard()) && two(&his.heard())
    });
    assert!(there.await, "{:?} {:?}", hers.heard(), his.heard());
    assert_eq!(hers.heard()[0], r#""missed""#);
    his.says(&say("\"back\""));
    let back = eventually(T, || async {
        hers.heard()
            .last()
            .is_some_and(|l| l.contains(r#""m":"back""#))
    });
    assert!(back.await, "{:?}", hers.heard());
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn too_many_games_at_the_server_is_told_and_not_asked_again_at_once(pool: PgPool) {
    let config = Config {
        most_game_tables: 0,
        ..server_config()
    };
    let env = Here::with(pool, WINDOW, config).await;
    let ([alice, bob], [mut hers, his], place) = two_play(&env).await;
    let game = place.game;
    hers.says(r#""listens""#);
    hers.hears(&here(1, 1, &[(1, "Alice")])).await;
    assert!(!alice.game_waits_for_room(game));
    let mut told = bob.events();
    his.says(r#""listens""#);
    let waits = eventually(T, || async { bob.game_waits_for_room(game) }).await;
    assert!(waits, "one table with two is one too many here");
    // A lost line would be opened anew three times by then, and the word would come and go.
    tokio::time::sleep(Duration::from_secs(4)).await;
    let mut changes = 0;
    while let Ok(event) = told.try_recv() {
        changes += u32::from(event == ClientEvent::GameNowChanged { game });
    }
    assert_eq!((changes, bob.game_waits_for_room(game)), (1, true));
    assert_eq!(his.heard(), [""; 0]);
    bob.stop_game(game);
    becomes(&bob, game, GameNow::Closed).await;
    assert!(!bob.game_waits_for_room(game));
}

// ---- a game with a program (`games.program.v1`) -----------------------------------------

/// The app whose program serves a game, in Alice's community.
struct Served {
    http: reqwest::Client,
    app: AppId,
    token: String,
}

impl Served {
    /// Alice's app, which is no game's program yet.
    async fn new(here: &Here) -> Served {
        Served::app(here, "com.example.snake").await
    }

    async fn app(here: &Here, id: &str) -> Served {
        let sql = "UPDATE users SET instance_admin = true WHERE username = 'alice'";
        sqlx::query(sql).execute(&here.env.pool).await.unwrap();
        let mut it = Served {
            http: http(),
            app: AppId::new(),
            token: String::new(),
        };
        let alice = it.signs_in(here, "alice").await;
        let manifest = format!(
            "manifest = 1\nid = \"{id}\"\nname = \"Snake\"\n\
             version = \"1.0.0\"\nhost_api = \"^1\"\nscopes = [\"games\"]\n"
        );
        let body = json!({ "manifest": manifest });
        let app = it.asks(here, Method::POST, &alice, "/v1/apps", body).await;
        it.app = serde_json::from_value(app["app"]["id"].clone()).unwrap();
        let path = format!("/v1/workspaces/{}/apps", here.env.s.ws_a);
        let body = json!({ "app_id": it.app, "version": "1.0.0", "scopes": ["games"], "proof": { "password": PW } });
        let installed = it.asks(here, Method::POST, &alice, &path, body).await;
        it.token = installed["token"].as_str().unwrap().to_owned();
        it
    }

    async fn signs_in(&self, here: &Here, name: &str) -> String {
        let body = json!({ "username": name, "password": PW });
        let login = self.asks(here, Method::POST, "", "/v1/sessions", body);
        login.await["token"].as_str().unwrap().to_owned()
    }

    async fn asks(&self, here: &Here, how: Method, who: &str, path: &str, body: Value) -> Value {
        let url = format!("http://{}{path}", here.env.addr);
        let asks = self.http.request(how, url).bearer_auth(who).json(&body);
        let r = asks.header("Yapp-Features", "games.program.v1").send();
        let r = r.await.unwrap();
        assert!(r.status().is_success(), "{path}: {}", r.status());
        r.json().await.unwrap_or(Value::Null)
    }

    /// Whoever runs the server says that it's the program of every game.
    async fn is_named(&self, here: &Here) {
        let named = sqlx::query("UPDATE games SET app_id = $1").bind(self.app.as_uuid());
        named.execute(&here.env.pool).await.unwrap();
    }

    /// Alice says yes to being known to it, or takes that back.
    async fn may_know_alice(&self, here: &Here, may: bool) {
        let alice = self.signs_in(here, "alice").await;
        let path = format!(
            "/v1/workspaces/{}/apps/{}/player",
            here.env.s.ws_a, self.app
        );
        let how = if may { Method::PUT } else { Method::DELETE };
        self.asks(here, how, &alice, &path, Value::Null).await;
    }
}

impl Here {
    /// The stores there are now.
    fn stores_now(&self) -> Vec<String> {
        let all = names(&self.stores()).into_iter();
        all.filter(|name| name != "forgotten.txt").collect()
    }

    /// `client` plays in `place`, in a store of its own: which.
    async fn plays(&self, client: &ClientHandle, place: GamePlace) -> String {
        let me = client.user_id();
        client
            .play_game_in(place, self.window.clone())
            .await
            .unwrap();
        sees(client, place.channel, &[(place.game, vec![me])]).await;
        becomes(client, place.game, GameNow::Open).await;
        self.only_store().await
    }

    /// The one store there is, once there's no other.
    async fn only_store(&self) -> String {
        let one = eventually(T, || async { self.stores_now().len() == 1 }).await;
        assert!(one, "{:?}", self.stores_now());
        self.stores_now().remove(0)
    }

    async fn no_store_is_left(&self, why: &str) {
        let none = eventually(T, || async { self.stores_now().is_empty() }).await;
        assert!(none, "{why}: {:?}", self.stores_now());
    }
}

/// Its program could know a guest again by what the page stored: so nothing is kept, not for the
/// next evening nor from one channel to the next.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_guest_of_a_games_program_leaves_nothing_behind(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    here.add("Snake", "<p>snake").await;
    let served = Served::new(&here).await;
    served.is_named(&here).await;
    let elsewhere = insert_channel(&here.env.pool, here.env.s.ws_a, "elsewhere", "public").await;
    let alice = here.env.client("alice").await;
    back_online(&[&alice]).await;
    let game = the_game(&alice).await;
    let general = here.env.s.a_general;
    let place = |channel| GamePlace { game, channel };

    let first = here.plays(&alice, place(general)).await;
    here.window.forget_lost().await.unwrap();
    assert_eq!(here.only_store().await, first, "she plays with it");
    assert_eq!(
        here.plays(&alice, place(general)).await,
        first,
        "shown again"
    );
    alice.stop_game(game);
    becomes(&alice, game, GameNow::Closed).await;
    here.no_store_is_left("she left").await;

    let second = here.plays(&alice, place(general)).await;
    // Elsewhere she's somebody else, though the window was open.
    let third = here.plays(&alice, place(elsewhere)).await;
    // Nor does the page go with her once she has got up.
    alice.keep_game_to_yourself();
    sees(&alice, elsewhere, &[]).await;
    assert_eq!(alice.game_now(game), GameNow::Open);
    let fourth = here.plays(&alice, place(elsewhere)).await;
    // By herself she plays with a program of nobody's.
    alice.stop_game(game);
    becomes(&alice, game, GameNow::Closed).await;
    alice.play_game(game, here.window.clone()).await.unwrap();
    becomes(&alice, game, GameNow::Open).await;
    let mut all = vec![first, second, third, fourth, here.only_store().await];
    all.sort();
    all.dedup();
    assert_eq!(all.len(), 5);
    alice.logout().await.unwrap();
    here.window.forget_lost().await.unwrap();
    here.no_store_is_left("signed out").await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn whoever_a_games_program_knows_has_a_store_until_they_take_it_back(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    here.add("Snake", "<p>snake").await;
    let served = Served::new(&here).await;
    served.is_named(&here).await;
    let alice = here.env.client("alice").await;
    back_online(&[&alice]).await;
    let game = the_game(&alice).await;
    let place = GamePlace {
        game,
        channel: here.env.s.a_general,
    };
    let stops = async || {
        alice.stop_game(game);
        becomes(&alice, game, GameNow::Closed).await;
    };
    served.may_know_alice(&here, true).await;
    let known = here.plays(&alice, place).await;
    stops().await;
    alice.fetch_games().await.unwrap();
    alice.forget_gone_games(&here.window).await.unwrap();
    assert_eq!(here.only_store().await, known, "it's kept");
    assert_eq!(here.plays(&alice, place).await, known, "the next evening");
    stops().await;

    served.may_know_alice(&here, false).await;
    alice.fetch_games().await.unwrap();
    alice.forget_gone_games(&here.window).await.unwrap();
    here.no_store_is_left("she took it back").await;
    // Said again it's another one, also when the old one is still there.
    served.may_know_alice(&here, true).await;
    let second = here.plays(&alice, place).await;
    assert_ne!(second, known);
    stops().await;
    served.may_know_alice(&here, false).await;
    served.may_know_alice(&here, true).await;
    alice
        .play_game_in(place, here.window.clone())
        .await
        .unwrap();
    becomes(&alice, game, GameNow::Open).await;
    assert_eq!(here.stores_now().len(), 2);
    // She deletes what it kept.
    alice.forget_saves(game, &here.window).await.unwrap();
    assert_eq!(here.stores_now(), [second]);
    alice.forget_gone_games(&here.window).await.unwrap();
    here.no_store_is_left("deleted, and taken back").await;
}

/// Left alone for a while, the app gets up by itself and sits down again. If a yes was said or
/// taken back meanwhile, on another device, the page that comes back with it could tell the
/// program who this was: another one does. If not, it's the same page as before.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_page_doesnt_come_back_as_somebody_else(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    here.add("Snake", "<p>snake").await;
    let served = Served::new(&here).await;
    served.is_named(&here).await;
    served.may_know_alice(&here, true).await;
    let alice = here.env.client("alice").await;
    back_online(&[&alice]).await;
    let mut page = Page::new(&here, "alice");
    let (game, channel) = (the_game(&alice).await, here.env.s.a_general);
    let place = GamePlace { game, channel };
    let stores = page.window.data_dir.join("game-stores");
    let mut before = names(&stores);
    let mut opened = || {
        let now = names(&stores);
        let new = now.iter().filter(|name| !before.contains(name)).count();
        before = now;
        new
    };
    let plays = alice.play_game_in(place, page.window.clone());
    plays.await.unwrap();
    becomes(&alice, game, GameNow::Open).await;
    let mine = [(game, vec![alice.user_id()])];
    sees(&alice, channel, &mine).await;
    page.says(r#""listens""#);
    page.sits().await;
    assert_eq!(opened(), 1);

    let mut events = alice.events();
    for (changes, comes_back) in [(&[][..], true), (&[false], false), (&[true, false], true)] {
        alice.set_idle(true).await.unwrap();
        sees(&alice, channel, &[]).await;
        page.hears(AWAY).await;
        for may in changes {
            served.may_know_alice(&here, *may).await;
        }
        alice.set_idle(false).await.unwrap();
        if !comes_back {
            // Nobody has to press anything: the new one is there, and she's seen there again.
            let new = eventually(T, || async { names(&stores).len() == 2 });
            assert!(new.await);
            becomes(&alice, game, GameNow::Open).await;
            assert_eq!(page.heard(), [""; 0], "the old page heard who is there");
            page.says(r#""listens""#);
        }
        page.sits().await;
        sees(&alice, channel, &mine).await;
        assert_eq!(opened(), usize::from(!comes_back), "{changes:?}");
    }
    // It never closed for anybody who looked.
    while let Ok(event) = events.try_recv() {
        assert!(
            !matches!(event, ClientEvent::GameNotShown { .. }),
            "{event:?}"
        );
    }

    // As a guest, and then the program may know her.
    alice.set_idle(true).await.unwrap();
    sees(&alice, channel, &[]).await;
    served.may_know_alice(&here, true).await;
    alice.set_idle(false).await.unwrap();
    assert!(eventually(T, || async { names(&stores).len() == 3 }).await);
    becomes(&alice, game, GameNow::Open).await;
    alice.stop_game(game);
    becomes(&alice, game, GameNow::Closed).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(alice.game_now(game), GameNow::Closed, "and it stays closed");
}

/// A page without a table hears why: nobody is at this computer, or the line is gone.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_page_hears_whether_only_its_player_is_away(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    here.add("Snake", "<p>snake").await;
    let served = Served::new(&here).await;
    served.is_named(&here).await;
    served.may_know_alice(&here, true).await;
    let proxy = FaultProxy::start(here.env.addr).await;
    let alice = here.env.client_via(&proxy, "alice").await;
    back_online(&[&alice]).await;
    let mut page = Page::new(&here, "alice");
    let (game, channel) = (the_game(&alice).await, here.env.s.a_general);
    let plays = alice.play_game_in(GamePlace { game, channel }, page.window.clone());
    plays.await.unwrap();
    becomes(&alice, game, GameNow::Open).await;
    page.says(r#""listens""#);
    page.sits().await;

    alice.set_idle(true).await.unwrap();
    assert_eq!(
        page.hears(AWAY).await,
        [AWAY],
        "never that the line is gone"
    );
    page.says(r#""afresh""#);
    page.hears(AWAY).await;
    // The way back: she touches the computer.
    alice.set_idle(false).await.unwrap();
    let before = page.heard();
    assert!(!before.iter().any(|l| l == NOBODY), "{before:?}");
    page.sits().await;

    // A line that breaks after that is a line that broke.
    assert!(proxy.cut_opened("GET /v1/games/table").await);
    assert!(!page.hears(NOBODY).await.contains(&AWAY.to_owned()));
    page.sits().await;

    // Nor does a key bring her back while the server doesn't answer, neither about the seat nor
    // at the table.
    alice.set_idle(true).await.unwrap();
    page.hears(AWAY).await;
    let take = "PUT /v1/games/seat";
    proxy.hold_answers(Some("/v1/games/"));
    alice.set_idle(false).await.unwrap();
    let asked = eventually(T, || async { proxy.holds_answer(take).await });
    assert!(asked.await);
    assert!(proxy.cut_unanswered(take).await);
    page.hears(NOBODY).await;
    proxy.hold_answers(None);
    proxy.cut_unanswered(take).await;
    page.sits().await;

    // And while she's away, too.
    alice.set_idle(true).await.unwrap();
    page.hears(AWAY).await;
    proxy.set_accepting(false);
    proxy.cut_all().await;
    page.hears(NOBODY).await;
    proxy.set_accepting(true);
    page.hears(AWAY).await;
    alice.set_idle(false).await.unwrap();
    page.sits().await;
}

/// The server holds a seat while its table's line is down, and to the game's program whoever has
/// it stays who they were: a yes said meanwhile, on any device, doesn't cost them the page they
/// play with.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_yes_in_the_middle_of_a_game_keeps_its_page(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    here.add("Snake", "<p>snake").await;
    let served = Served::new(&here).await;
    served.is_named(&here).await;
    let proxy = FaultProxy::start(here.env.addr).await;
    let alice = here.env.client_via(&proxy, "alice").await;
    back_online(&[&alice]).await;
    let mut page = Page::new(&here, "alice");
    let (game, channel) = (the_game(&alice).await, here.env.s.a_general);
    let plays = alice.play_game_in(GamePlace { game, channel }, page.window.clone());
    plays.await.unwrap();
    becomes(&alice, game, GameNow::Open).await;
    page.says(r#""listens""#);
    let as_a_guest = self::here(1, 1, &[(1, "Guest 1")]);
    page.hears(&as_a_guest).await;

    served.may_know_alice(&here, true).await;
    assert!(proxy.cut_opened("GET /v1/games/table").await);
    page.hears(NOBODY).await;
    // Another page would have to say first that it listens.
    page.hears(&as_a_guest).await;
    assert_eq!(alice.game_now(game), GameNow::Open);

    // She gets up and sits down again: only then would it be her old page as somebody else.
    alice.set_idle(true).await.unwrap();
    page.hears(AWAY).await;
    alice.set_idle(false).await.unwrap();
    let stores = page.window.data_dir.join("game-stores");
    let new = eventually(T, || async { names(&stores).len() == 2 });
    assert!(new.await, "{:?}", names(&stores));
    becomes(&alice, game, GameNow::Open).await;
    page.says(r#""listens""#);
    page.sits().await;
}

/// Another program was named for the game while she plays, and her app heard of it before the
/// server closed the table: the page that one app knows doesn't come back to the other's.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_page_doesnt_come_back_to_another_program(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    here.add("Snake", "<p>snake").await;
    let served = Served::new(&here).await;
    served.is_named(&here).await;
    served.may_know_alice(&here, true).await;
    let [alice, bob] = [here.env.client("alice").await, here.env.client("bob").await];
    back_online(&[&alice, &bob]).await;
    let (game, channel) = (the_game(&alice).await, here.env.s.a_general);
    the_game(&bob).await;
    let place = GamePlace { game, channel };
    let [mut hers, mut his] = [Page::new(&here, "alice"), Page::new(&here, "bob")];
    let mut players = Vec::new();
    for (client, page) in [(&alice, &mut hers), (&bob, &mut his)] {
        let plays = client.play_game_in(place, page.window.clone());
        plays.await.unwrap();
        players.push(client.user_id());
        sees(&alice, channel, &[(game, players.clone())]).await;
        becomes(client, game, GameNow::Open).await;
        page.says(r#""listens""#);
        page.sits().await;
    }
    let both = self::here(1, 1, &[(1, "Guest 1"), (2, "Guest 2")]);
    hers.hears(&both).await;
    let stores = hers.window.data_dir.join("game-stores");
    let before = names(&stores);

    let other = Served::app(&here, "com.example.other").await;
    other.is_named(&here).await;
    alice.fetch_games().await.unwrap();
    bob.stop_game(game);
    hers.hears(&self::here(1, 1, &[(1, "Guest 1")])).await;
    let plays = bob.play_game_in(place, his.window.clone());
    plays.await.unwrap();
    becomes(&bob, game, GameNow::Open).await;
    his.says(r#""listens""#);
    let new = || names(&stores).iter().any(|name| !before.contains(name));
    let afresh = eventually(T, || async { new() }).await;
    assert!(afresh, "the old page is there still: {:?}", hers.heard());
    becomes(&alice, game, GameNow::Open).await;
    hers.says(r#""listens""#);
    hers.sits().await;
}

/// The server did it, and only what's asked after that fails: it isn't said to have failed.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_yes_and_taking_it_back_count_once_the_server_has_them(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    here.add("Snake", "<p>snake").await;
    let served = Served::new(&here).await;
    served.is_named(&here).await;
    let proxy = FaultProxy::start(here.env.addr).await;
    let alice = here.env.client_via(&proxy, "alice").await;
    back_online(&[&alice]).await;
    the_game(&alice).await;
    let there = ProgramThere {
        workspace: here.env.s.ws_a,
        app: served.app,
    };
    let asks = "GET /v1/games/players";
    let without_the_list = async |job: JoinHandle<Result<(), ClientError>>| {
        while !job.is_finished() {
            proxy.cut_unanswered(asks).await;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        job.await.unwrap()
    };
    alice.play_as_guest(there);
    proxy.hold_answers(Some(asks));
    let client = alice.clone();
    let yes = tokio::spawn(async move { client.let_know_me(there).await });
    without_the_list(yes).await.unwrap();
    assert!(!alice.is_guest_of(there));
    proxy.hold_answers(None);
    assert_eq!(alice.who_knows_me().await.unwrap().len(), 1);
    assert!(alice.is_known_to(there));

    proxy.hold_answers(Some(asks));
    let client = alice.clone();
    let back = tokio::spawn(async move { client.forget_me(there).await });
    without_the_list(back).await.unwrap();
    assert!(!alice.is_known_to(there), "she's asked again");
    proxy.hold_answers(None);
    assert_eq!(alice.who_knows_me().await.unwrap(), []);
}

/// Asked once in a community: a yes counts on every device, a guest is one until YAPP quits, and
/// after a yes is taken back it's asked again.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn who_you_are_to_a_games_program_is_asked_once(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    here.add("Snake", "<p>snake").await;
    let served = Served::new(&here).await;
    let alice = here.env.client("alice").await;
    back_online(&[&alice]).await;
    let game = the_game(&alice).await;
    let channel = here.env.s.a_general;
    let place = GamePlace { game, channel };
    assert!(alice.server_has_game_programs());
    assert_eq!(alice.program_at(place), None, "it has no program");
    assert_eq!(alice.asks_first(place).await, None);

    served.is_named(&here).await;
    alice.fetch_games().await.unwrap();
    let there = ProgramThere {
        workspace: here.env.s.ws_a,
        app: served.app,
    };
    assert_eq!(alice.program_at(place), Some(there));
    assert_eq!(alice.asks_first(place).await, Some(there));
    let elsewhere = GamePlace {
        game,
        channel: ChannelId::new(),
    };
    assert_eq!(alice.asks_first(elsewhere).await, None, "in no community");

    alice.play_as_guest(there);
    assert!(alice.is_guest_of(there));
    assert_eq!(alice.asks_first(place).await, None);
    assert_eq!(alice.who_knows_me().await.unwrap(), []);

    // Said, she isn't a guest any more, and the game keeps things.
    alice.let_know_me(there).await.unwrap();
    assert!(alice.is_known_to(there) && !alice.is_guest_of(there));
    assert_eq!(alice.asks_first(place).await, None);
    let known = alice.who_knows_me().await.unwrap();
    assert_eq!((known.len(), known[0].app_id), (1, served.app));
    here.plays(&alice, place).await;
    let mine = [(game, vec![alice.user_id()])];
    sees(&alice, channel, &mine).await;

    // Taken back, the page that knows who she was is closed, and what it kept goes.
    alice.forget_me(there).await.unwrap();
    becomes(&alice, game, GameNow::Closed).await;
    sees(&alice, channel, &[]).await;
    assert!(!alice.is_known_to(there));
    alice.forget_gone_games(&here.window).await.unwrap();
    here.no_store_is_left("taken back").await;
    assert_eq!(alice.asks_first(place).await, Some(there), "asked again");

    // Said on another device.
    served.may_know_alice(&here, true).await;
    assert!(!alice.is_known_to(there), "not heard of yet");
    assert_eq!(alice.asks_first(place).await, None);
    assert!(alice.is_known_to(there));
}

/// The app says which package its window was opened with, if that came with the server, and the
/// server says the names. What comes under the game's id later may be a stranger's.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn only_the_page_that_comes_with_the_server_hears_names(pool: PgPool) {
    let mut config = server_config();
    config.official_bots.pages = vec![Shipped {
        app: "yapp.snake",
        note: "",
        files: &[("index.html", b"<p>snake")],
    }];
    let env = Here::with(pool, WINDOW, config).await;
    env.add("Snake", "<p>snake").await;
    let served = Served::new(&env).await;
    served.is_named(&env).await;
    // As the server puts in its own.
    let sql = "UPDATE apps SET official = true, developer_id = NULL, manifest_id = 'yapp.snake'";
    sqlx::query(sql).execute(&env.env.pool).await.unwrap();
    let [alice, bob] = [env.env.client("alice").await, env.env.client("bob").await];
    back_online(&[&alice, &bob]).await;
    let (game, channel) = (the_game(&alice).await, env.env.s.a_general);
    the_game(&bob).await;
    assert!(alice.games()[0].comes_with_server);
    let says = |client: &ClientHandle, comes_with_server| {
        let mut games = client.games().to_vec();
        games[0].comes_with_server = comes_with_server;
        client.pretend_games(games);
    };
    // Bob's app wasn't told so as his window opened.
    says(&bob, false);
    let [mut hers, mut his] = [Page::new(&env, "alice"), Page::new(&env, "bob")];
    let mut players = Vec::new();
    // Hers stands inside the app, his has a window of its own: it's the page that counts.
    let inside = Place::new(520.0, 300.0, 2.0);
    for (client, page, inside) in [(&alice, &hers, inside), (&bob, &his, None)] {
        let plays = client.begin_game(game, Some(channel), inside, page.window.clone());
        plays.await.unwrap();
        players.push(client.user_id());
        sees(&alice, channel, &[(game, players.clone())]).await;
        becomes(client, game, GameNow::Open).await;
    }
    hers.says(r#""listens""#);
    hers.hears(&here(1, 1, &[(1, "Alice")])).await;
    his.says(r#""listens""#);
    let guests = [(1, "Guest 1"), (2, "Guest 2")];
    hers.hears(&here(1, 1, &[(1, "Alice"), (2, "Bob")])).await;
    his.hears(&here(2, 1, &guests)).await;
    // Told so later, it's still the window that was opened before.
    says(&bob, true);
    his.says(r#""afresh""#);
    his.hears(&here(2, 1, &guests)).await;

    // Its program is taken from everybody.
    let token = served.signs_in(&env, "alice").await;
    let path = format!("/v1/apps/{}/killed", served.app);
    let killed = json!({ "killed": true });
    served.asks(&env, Method::PUT, &token, &path, killed).await;
    let gone = here(1, 1, &guests);
    let is_told = eventually(T, || async {
        let last = hers.heard().pop();
        last.is_some_and(|last| last == gone || last == NOBODY)
    });
    assert!(is_told.await, "{:?}", hers.heard());

    // Nobody told her app, which goes on saying that it's the server's: she gets none by that.
    assert!(alice.games()[0].comes_with_server);
    alice.stop_game(game);
    becomes(&alice, game, GameNow::Closed).await;
    hers.read += hers.heard().len();
    let plays = alice.begin_game(game, Some(channel), inside, hers.window.clone());
    plays.await.unwrap();
    becomes(&alice, game, GameNow::Open).await;
    hers.says(r#""listens""#);
    hers.says(r#""afresh""#);
    let heard = hers.hears(NOBODY).await;
    assert!(
        !heard.iter().any(|line| line.contains("Alice")),
        "{heard:?}"
    );
}

/// A window that is asked to leave does so only once the test says.
const LEAVES_LATE: &str = r#"#!/bin/sh
read -r start
case "$start" in *'"forget"'*) echo forgotten; exit;; esac
size=$(printf %s "$start" | sed 's/.*"size":\([0-9]*\).*/\1/')
dd bs=1 count="$size" >/dev/null 2>&1
echo opened
while read -r ask && [ "$ask" != leave ]; do :; done
: > "$0.leaving"
while [ ! -e "$0.may" ]; do sleep 0.05; done
echo ended closed
"#;

/// Alice plays a game with a program in #general and has pressed "Play too" elsewhere: the first
/// window is asked to leave, and hasn't yet.
async fn begins_anew(
    here: &Here,
) -> (ClientHandle, GamePlace, JoinHandle<Result<(), ClientError>>) {
    here.add("Snake", "<p>snake").await;
    Served::new(here).await.is_named(here).await;
    let elsewhere = insert_channel(&here.env.pool, here.env.s.ws_a, "elsewhere", "public").await;
    let alice = here.env.client("alice").await;
    back_online(&[&alice]).await;
    let game = the_game(&alice).await;
    let place = |channel| GamePlace { game, channel };
    let first = alice.play_game_in(place(here.env.s.a_general), here.window.clone());
    first.await.unwrap();
    becomes(&alice, game, GameNow::Open).await;
    let anew = tokio::spawn(alice.play_game_in(place(elsewhere), here.window.clone()));
    let leaving = here.window.program.with_extension("leaving");
    assert!(eventually(T, || async { leaving.exists() }).await);
    (alice, place(elsewhere), anew)
}

/// Whoever has a copy of the window from before plays nothing with it, until games are back.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn no_game_opens_once_games_are_off(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    here.add("Snake", "<p>snake").await;
    let alice = here.env.client("alice").await;
    back_online(&[&alice]).await;
    let (game, channel) = (the_game(&alice).await, here.env.s.a_general);
    let copy = here.window.clone();
    here.window.may_open.turn_off();
    for seen_in in [None, Some(channel)] {
        let refused = alice.begin_game(game, seen_in, None, copy.clone()).await;
        assert!(matches!(refused, Err(ClientError::GamesOff)), "{refused:?}");
        assert_eq!(alice.game_now(game), GameNow::Closed);
        assert_eq!(alice.shown_game(), None);
    }
    assert!(here.seen().is_empty());

    here.window.may_open.turn_on(Vec::new());
    alice.play_game(game, copy).await.unwrap();
    becomes(&alice, game, GameNow::Open).await;
}

/// It goes on, and others may see it now. Where it would close first to begin anew, it stays.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_open_game_goes_on_when_games_are_turned_off(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    here.add("Snake", "<p>snake").await;
    let alice = here.env.client("alice").await;
    back_online(&[&alice]).await;
    let game = the_game(&alice).await;
    let place = |channel| GamePlace { game, channel };
    let general = place(here.env.s.a_general);
    alice.play_game(game, here.window.clone()).await.unwrap();
    becomes(&alice, game, GameNow::Open).await;
    here.window.may_open.turn_off();
    let shown = alice.play_game_in(general, here.window.clone());
    shown.await.unwrap();
    assert_eq!(alice.shown_game(), Some(general));
    alice.stop_game(game);
    becomes(&alice, game, GameNow::Closed).await;

    Served::new(&here).await.is_named(&here).await;
    alice.fetch_games().await.unwrap();
    here.window.may_open.turn_on(Vec::new());
    let plays = alice.play_game_in(general, here.window.clone());
    plays.await.unwrap();
    becomes(&alice, game, GameNow::Open).await;
    here.window.may_open.turn_off();
    let elsewhere = insert_channel(&here.env.pool, here.env.s.ws_a, "elsewhere", "public").await;
    let anew = alice.play_game_in(place(elsewhere), here.window.clone());
    let refused = anew.await;
    assert!(matches!(refused, Err(ClientError::GamesOff)), "{refused:?}");
    assert_eq!(alice.game_now(game), GameNow::Open);
    assert_eq!(alice.shown_game(), Some(general));
}

/// They were turned off after the press, while the window from before still closed.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn turned_off_while_it_begins_anew_no_other_window_opens(pool: PgPool) {
    let here = Here::new(pool, LEAVES_LATE).await;
    let (alice, place, anew) = begins_anew(&here).await;
    here.window.may_open.turn_off();
    std::fs::write(here.window.program.with_extension("may"), "").unwrap();
    anew.await.unwrap().unwrap();
    becomes(&alice, place.game, GameNow::Stopped(GameStop::TurnedOff)).await;
}

/// The page closes, as it's somebody else's now, and none comes after it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_page_that_would_start_afresh_stays_closed_once_games_are_off(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    here.add("Snake", "<p>snake").await;
    let served = Served::new(&here).await;
    served.is_named(&here).await;
    let alice = here.env.client("alice").await;
    back_online(&[&alice]).await;
    let mut page = Page::new(&here, "alice");
    let (game, channel) = (the_game(&alice).await, here.env.s.a_general);
    let plays = alice.play_game_in(GamePlace { game, channel }, page.window.clone());
    plays.await.unwrap();
    becomes(&alice, game, GameNow::Open).await;
    sees(&alice, channel, &[(game, vec![alice.user_id()])]).await;
    page.says(r#""listens""#);
    page.sits().await;

    alice.set_idle(true).await.unwrap();
    sees(&alice, channel, &[]).await;
    served.may_know_alice(&here, true).await;
    page.window.may_open.turn_off();
    alice.set_idle(false).await.unwrap();
    becomes(&alice, game, GameNow::Stopped(GameStop::TurnedOff)).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_second_press_waits_for_the_same_ending(pool: PgPool) {
    let here = Here::new(pool, LEAVES_LATE).await;
    let (alice, place, first) = begins_anew(&here).await;
    let second = tokio::spawn(alice.play_game_in(place, here.window.clone()));
    tokio::time::sleep(Duration::from_millis(300)).await;
    std::fs::write(here.window.program.with_extension("may"), "").unwrap();
    first.await.unwrap().unwrap();
    second.await.unwrap().unwrap();
    becomes(&alice, place.game, GameNow::Open).await;
    sees(
        &alice,
        place.channel,
        &[(place.game, vec![alice.user_id()])],
    )
    .await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn left_while_it_begins_anew_it_stays_closed(pool: PgPool) {
    let here = Here::new(pool, LEAVES_LATE).await;
    let (alice, place, anew) = begins_anew(&here).await;
    alice.stop_game(place.game);
    std::fs::write(here.window.program.with_extension("may"), "").unwrap();
    anew.await.unwrap().unwrap();
    assert_eq!(alice.game_now(place.game), GameNow::Closed);
    assert_eq!(alice.shown_game(), None);
}

/// What it kept until then may have been the same wherever it was played.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_game_that_gets_a_program_starts_with_a_new_store(pool: PgPool) {
    let env = Here::new(pool, WINDOW).await;
    let served = Served::new(&env).await;
    let ([alice, _bob], [mut hers, his], place) = two_play(&env).await;
    let game = place.game;
    // She's at the table first: whoever comes first leads.
    hers.says(r#""listens""#);
    hers.hears(&here(1, 1, &[(1, "Alice")])).await;
    his.says(r#""listens""#);
    hers.hears(&here(1, 1, &[(1, "Alice"), (2, "Bob")])).await;
    let stores = hers.window.data_dir.join("game-stores");
    let before = names(&stores);
    assert_eq!(before.len(), 1);
    // It gets one while they play, and that comes to their table.
    served.is_named(&env).await;
    let url = format!("ws://{}/v1/bot/games", env.env.addr);
    let mut asks = url.into_client_request().unwrap();
    let token = format!("Bearer {}", served.token).parse().unwrap();
    asks.headers_mut().insert("authorization", token);
    let (_program, _) = tokio_tungstenite::connect_async(asks).await.unwrap();
    // The server hears of it as the next one comes to the table.
    hers.says(r#"{"say":{"to":"program","m":1}}"#);
    alice.keep_game_to_yourself();
    hers.hears(NOBODY).await;
    alice
        .play_game_in(place, hers.window.clone())
        .await
        .unwrap();
    becomes(&alice, game, GameNow::Closed).await;
    let told = |line: &String| line.contains(r#""program":true"#);
    assert!(!hers.heard().iter().any(told), "{:?}", hers.heard());
    let knows = eventually(T, || async { alice.games()[0].program == Some(served.app) });
    assert!(knows.await, "it's on the list");
    // Her page's stand-in deletes nothing.
    let window = GameWindow {
        data_dir: hers.window.data_dir.clone(),
        ..env.window.clone()
    };
    alice.forget_gone_games(&window).await.unwrap();
    assert!(!names(&stores).contains(&before[0]));
}

/// An admin adds the bot of a game that comes with the server: whoever is there is offered the
/// game without signing in again, and no more once it's gone.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_game_comes_and_goes_with_its_bot(pool: PgPool) {
    let here = Here::new(pool, WINDOW).await;
    here.add("Chess", "<p>chess").await;
    let served = Served::new(&here).await;
    served.is_named(&here).await;
    let officially =
        "UPDATE apps SET official = true, developer_id = NULL, manifest_id = 'yapp.snake'";
    sqlx::query(officially)
        .execute(&here.env.pool)
        .await
        .unwrap();
    let bob = here.env.client("bob").await;
    let game = the_game(&bob).await;
    let ws = here.env.s.ws_a;
    assert_eq!(bob.games_in(Some(ws)).len(), 1);
    assert_eq!(bob.games_in(None).len(), 0, "not in a conversation");

    let alice = served.signs_in(&here, "alice").await;
    let path = format!("/v1/workspaces/{ws}/apps");
    let added = served
        .asks(&here, Method::GET, &alice, &path, Value::Null)
        .await;
    let id = added["installations"][0]["id"].as_str().unwrap();
    let path = format!("/v1/installations/{id}");
    served
        .asks(&here, Method::DELETE, &alice, &path, Value::Null)
        .await;
    let gone = eventually(T, || async { bob.games().is_empty() }).await;
    assert!(gone, "it's still offered");

    let path = format!("/v1/workspaces/{ws}/apps");
    let body = json!({ "app_id": served.app, "version": "1.0.0", "scopes": ["games"], "proof": { "password": PW } });
    served.asks(&here, Method::POST, &alice, &path, body).await;
    assert_eq!(the_game(&bob).await, game);
}
