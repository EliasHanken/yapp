//! Games (`games.v1`, ADR-0021): only the server's own command offers one, everyone signed in
//! can fetch it, and what they get is what was approved.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/mod.rs"]
mod support;

use std::path::Path;

use reqwest::{Response, StatusCode};
use sqlx::PgPool;
use support::{Ctx, error_code};
use yapp_domain::MAX_GAMES;
use yapp_protocol::games::{GameDto, GameListResponse};
use yapp_server::app::Config;
use yapp_server::games::operator::{self, NoUse};
use yapp_server::storage::ObjectStore;
use yapp_web_game::package::{Package, digest};
use yapp_web_game::page::RULES;

/// A server, and what its operator has: the database and the files.
struct Here {
    c: Ctx,
    store: ObjectStore,
    objects: tempfile::TempDir,
}

impl Here {
    async fn new(pool: PgPool) -> Here {
        let objects = tempfile::tempdir().unwrap();
        let config = Config {
            objects_dir: objects.path().to_owned(),
            ..Config::default()
        };
        Here {
            c: Ctx::with_config(pool, config).await,
            store: ObjectStore::local(objects.path()),
            objects,
        }
    }

    async fn add(&self, folder: &Path) -> anyhow::Result<operator::Added> {
        operator::add(&self.c.pool, &self.store, folder, NoUse::Refuse).await
    }

    async fn get(&self, token: &str, path: &str) -> Response {
        let request = self.c.http.get(self.c.url(path)).bearer_auth(token);
        let request = request.header("yapp-features", "games.v1");
        request.send().await.unwrap()
    }

    async fn games(&self, token: &str) -> Vec<GameDto> {
        let r = self.get(token, "/v1/games").await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<GameListResponse>().await.unwrap().games
    }

    async fn fetch(&self, token: &str, game: &GameDto) -> Response {
        let path = format!("/v1/games/{}/packages/{}", game.id, game.digest);
        self.get(token, &path).await
    }

    /// How many files the server keeps.
    fn kept(&self) -> usize {
        let Ok(shards) = std::fs::read_dir(self.objects.path().join("objects")) else {
            return 0;
        };
        let files = |shard: std::fs::DirEntry| std::fs::read_dir(shard.path()).unwrap().count();
        shards.map(|shard| files(shard.unwrap())).sum()
    }
}

fn game(name: &str, version: &str, page: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let note =
        format!("name = {name:?}\nmaker = \"Ada\"\nversion = {version:?}\nlicence = \"MIT\"\n");
    std::fs::write(dir.path().join(operator::NOTE), note).unwrap();
    std::fs::write(dir.path().join("index.html"), page).unwrap();
    dir
}

#[sqlx::test(migrations = "./migrations")]
async fn everyone_gets_the_approved_game(pool: PgPool) {
    let here = Here::new(pool).await;
    let bob = here.c.login("bob").await;
    assert_eq!(here.games(&bob).await, []);

    let folder = game("Snake", "1", "<p>one");
    std::fs::write(folder.path().join("setup.sh"), "x").unwrap();
    let e = here.add(folder.path()).await.unwrap_err();
    assert!(e.to_string().contains("can't use setup.sh"), "{e}");
    assert_eq!(here.games(&bob).await, []);
    let added = operator::add(&here.c.pool, &here.store, folder.path(), NoUse::LeaveOut);
    let added = added.await.unwrap();
    assert_eq!((added.files, added.instead_of), (1, None));
    assert_eq!(added.left_out, ["setup.sh"], "the note isn't news");

    let games = here.games(&bob).await;
    let [snake] = &games[..] else {
        panic!("{games:?}")
    };
    assert_eq!(
        (snake.name.as_str(), snake.maker.as_str()),
        ("Snake", "Ada")
    );
    assert!(!snake.by_keyboard, "only where someone tried");
    assert_eq!(snake.digest.as_str(), added.digest);

    let r = here.fetch(&bob, snake).await;
    assert_eq!(r.status(), StatusCode::OK);
    let type_ = r.headers()["content-type"].to_str().unwrap().to_owned();
    assert_eq!(type_, "application/octet-stream", "never a page");
    let bytes = r.bytes().await.unwrap().to_vec();
    assert_eq!(
        (bytes.len() as u64, digest(&bytes)),
        (snake.size, added.digest)
    );
    let package = Package::read(bytes, &RULES).unwrap();
    assert_eq!(package.file("index.html").unwrap(), b"<p>one");
    assert_eq!(package.file(operator::NOTE), None);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_new_version_takes_the_old_ones_place(pool: PgPool) {
    let here = Here::new(pool).await;
    let bob = here.c.login("bob").await;
    here.add(game("Snake", "1", "<p>one").path()).await.unwrap();
    let old = here.games(&bob).await.remove(0);

    let added = here.add(game("SNAKE", "2", "<p>two").path()).await.unwrap();
    assert_eq!(added.instead_of.as_deref(), Some("1"));
    let games = here.games(&bob).await;
    assert_eq!(games.len(), 1);
    assert_eq!(games[0].id, old.id, "what it kept is filed under its id");
    assert_eq!(games[0].version.as_str(), "2");
    assert_eq!(here.fetch(&bob, &games[0]).await.status(), StatusCode::OK);
    let gone = here.fetch(&bob, &old).await;
    assert_eq!(
        gone.status(),
        StatusCode::NOT_FOUND,
        "never the new under the old digest"
    );
    assert_eq!(here.kept(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn another_makers_game_doesnt_get_the_name_and_its_saves(pool: PgPool) {
    let here = Here::new(pool).await;
    let bob = here.c.login("bob").await;
    here.add(game("Snake", "1", "<p>one").path()).await.unwrap();
    let before = here.games(&bob).await;
    let other = game("Snake", "2", "<p>other");
    let note = other.path().join(operator::NOTE);
    let text = std::fs::read_to_string(&note).unwrap();
    std::fs::write(&note, text.replace("Ada", "Eve")).unwrap();
    let e = here.add(other.path()).await.unwrap_err();
    assert!(e.to_string().contains("by Ada"), "{e}");
    assert_eq!(here.games(&bob).await, before);
    assert_eq!(here.kept(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_removed_game_is_gone(pool: PgPool) {
    let here = Here::new(pool).await;
    let bob = here.c.login("bob").await;
    here.add(game("Snake", "1", "<p>one").path()).await.unwrap();
    let snake = here.games(&bob).await.remove(0);
    let remove = async |name| {
        operator::remove(&here.c.pool, &here.store, &[], name)
            .await
            .unwrap()
    };
    assert_eq!(remove("Snail").await, None);
    assert_eq!(remove("snake").await.map(|gone| gone.id), Some(snake.id));
    assert_eq!(here.games(&bob).await, []);
    assert_eq!(
        here.fetch(&bob, &snake).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(here.kept(), 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn only_for_people_signed_in_with_an_app_that_knows_games(pool: PgPool) {
    let here = Here::new(pool).await;
    let bob = here.c.login("bob").await;
    here.add(game("Snake", "1", "<p>one").path()).await.unwrap();
    let snake = here.games(&bob).await.remove(0);
    let package = format!("/v1/games/{}/packages/{}", snake.id, snake.digest);
    for path in ["/v1/games", package.as_str()] {
        assert_eq!(
            here.get("nobody", path).await.status(),
            StatusCode::UNAUTHORIZED
        );
        let old_app = here.c.get(&bob, path).await;
        assert_eq!(old_app.status(), StatusCode::NOT_FOUND);
        assert_eq!(error_code(old_app).await, "unknown_endpoint");
    }
    let odd = format!("/v1/games/{}/packages/..%2f..%2fsecret", snake.id);
    assert_eq!(here.get(&bob, &odd).await.status(), StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn what_makes_no_game_changes_nothing(pool: PgPool) {
    let here = Here::new(pool).await;
    let no_page = game("Snake", "1", "");
    std::fs::remove_file(no_page.path().join("index.html")).unwrap();
    let no_note = game("Snake", "1", "x");
    std::fs::remove_file(no_note.path().join(operator::NOTE)).unwrap();
    let odd_name = game("Sna\u{202e}ke", "1", "x");
    let more = game("Snake", "1", "x");
    let note = more.path().join(operator::NOTE);
    let text = std::fs::read_to_string(&note).unwrap() + "internet = true\n";
    std::fs::write(&note, text).unwrap();
    for folder in [&no_page, &no_note, &odd_name, &more] {
        assert!(here.add(folder.path()).await.is_err());
    }
    assert_eq!(here.kept(), 0);
}

/// Bytes as a gzip file.
fn gz(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut to = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    to.write_all(bytes).unwrap();
    to.finish().unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn a_game_packed_by_its_engine_arrives_unpacked(pool: PgPool) {
    let here = Here::new(pool).await;
    let bob = here.c.login("bob").await;
    let folder = game("Blocks", "1", "<p>one");
    std::fs::write(folder.path().join("a.wasm.gz"), gz(&[7; 5000])).unwrap();
    // This one the page unpacks itself, so nothing may say that it's all unpacked.
    std::fs::write(folder.path().join("a.js.unityweb"), gz(b"1")).unwrap();
    let added = here.add(folder.path()).await.unwrap();
    let said = operator::describe_added(&added);
    assert!(
        said.starts_with("Blocks 1: 3 files, 6 KB stored, "),
        "{said}"
    );
    let blocks = here.games(&bob).await.remove(0);
    assert!(blocks.size > 5000, "its size is what's unpacked");
    let bytes = here.fetch(&bob, &blocks).await.bytes().await.unwrap();
    assert_eq!(digest(&bytes), added.digest);
    let package = Package::read(bytes.to_vec(), &RULES).unwrap();
    assert_eq!(package.file("a.wasm.gz"), Some(&[7; 5000][..]));
}

impl Here {
    /// The package of `game` for an app that says this of the ways it takes.
    async fn fetch_as(&self, token: &str, game: &GameDto, takes: &str) -> Response {
        let path = format!("/v1/games/{}/packages/{}", game.id, game.digest);
        let request = self.c.http.get(self.c.url(&path)).bearer_auth(token);
        let request = request.header("yapp-features", "games.v1");
        let request = request.header("accept-encoding", takes);
        request.send().await.unwrap()
    }

    /// Where the packed copy of the only game is.
    async fn copy(&self) -> std::path::PathBuf {
        let package = sqlx::query_scalar("SELECT package FROM games");
        let package: uuid::Uuid = package.fetch_one(&self.c.pool).await.unwrap();
        self.store.path(&format!("{package}.gz"))
    }
}

/// A game large enough to be worth packing.
fn large(version: &str) -> tempfile::TempDir {
    game("Blocks", version, &"<p>one ".repeat(1000))
}

#[sqlx::test(migrations = "./migrations")]
async fn a_package_travels_packed_to_an_app_that_takes_it(pool: PgPool) {
    let here = Here::new(pool).await;
    let bob = here.c.login("bob").await;
    here.add(large("1").path()).await.unwrap();
    let blocks = here.games(&bob).await.remove(0);

    let plain = here.fetch(&bob, &blocks).await;
    assert_eq!(plain.headers().get("content-encoding"), None);
    assert_eq!(plain.headers()["vary"], "accept-encoding");
    let plain = plain.bytes().await.unwrap();
    assert_eq!(
        (plain.len() as u64, digest(&plain)),
        (blocks.size, blocks.digest.to_string())
    );

    let packed = here.fetch_as(&bob, &blocks, "br, gzip").await;
    assert_eq!(packed.status(), StatusCode::OK);
    assert_eq!(packed.headers()["content-encoding"], "gzip");
    assert_eq!(packed.headers()["vary"], "accept-encoding");
    let length = packed.headers()["content-length"].to_str().unwrap();
    let length: usize = length.parse().unwrap();
    let packed = packed.bytes().await.unwrap();
    assert_eq!(packed.len(), length, "of what is sent");
    assert!(length < plain.len() / 2);
    let mut unpacked = Vec::new();
    let mut from = flate2::read::GzDecoder::new(&packed[..]);
    std::io::Read::read_to_end(&mut from, &mut unpacked).unwrap();
    assert_eq!(unpacked, plain, "the very same package");

    for no in ["gzip;q=0", "*", "br", "identity"] {
        let answer = here.fetch_as(&bob, &blocks, no).await;
        assert_eq!(answer.headers().get("content-encoding"), None, "{no}");
        assert_eq!(answer.bytes().await.unwrap(), plain, "{no}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn without_a_copy_that_can_be_read_the_package_goes_out_as_it_is(pool: PgPool) {
    let here = Here::new(pool).await;
    let bob = here.c.login("bob").await;
    here.add(large("1").path()).await.unwrap();
    let blocks = here.games(&bob).await.remove(0);
    let copy = here.copy().await;
    let goes_out_plain = async |why: &str| {
        let answer = here.fetch_as(&bob, &blocks, "gzip").await;
        assert_eq!(answer.status(), StatusCode::OK, "{why}");
        assert_eq!(answer.headers().get("content-encoding"), None, "{why}");
        let bytes = answer.bytes().await.unwrap();
        assert_eq!(digest(&bytes), blocks.digest.as_str(), "{why}");
    };
    // One half written, as after a crash, is under another name.
    let incoming = here.objects.path().join("incoming");
    let half = copy.file_name().unwrap().to_str().unwrap().to_owned() + ".part";
    std::fs::rename(&copy, incoming.join(half)).unwrap();
    goes_out_plain("half written").await;
    std::fs::create_dir(&copy).unwrap();
    goes_out_plain("something else").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_copy_comes_and_goes_with_its_package(pool: PgPool) {
    let here = Here::new(pool).await;
    here.add(large("1").path()).await.unwrap();
    let first = here.copy().await;
    assert!(first.is_file());
    assert_eq!(here.kept(), 2);

    here.add(large("2").path()).await.unwrap();
    assert!(!first.exists() && here.copy().await.is_file());
    assert_eq!(here.kept(), 2);

    let other = large("3");
    let note = other.path().join(operator::NOTE);
    let text = std::fs::read_to_string(&note).unwrap();
    std::fs::write(&note, text.replace("Ada", "Eve")).unwrap();
    here.add(other.path()).await.unwrap_err();
    assert_eq!(here.kept(), 2, "nothing of the one refused");
    let incoming = here.objects.path().join("incoming");
    assert_eq!(std::fs::read_dir(incoming).unwrap().count(), 0);

    let removed = operator::remove(&here.c.pool, &here.store, &[], "Blocks").await;
    assert!(removed.unwrap().is_some());
    assert_eq!(here.kept(), 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_refused_export_leaves_nothing_and_the_version_before_stays(pool: PgPool) {
    let here = Here::new(pool).await;
    let bob = here.c.login("bob").await;
    here.add(game("Blocks", "1", "<p>one").path())
        .await
        .unwrap();
    let before = here.games(&bob).await;
    let bomb = gz(&vec![0; usize::try_from(RULES.max_bytes).unwrap() + 1]);
    let cut_off = &gz(b"game")[..12];
    for (name, bytes) in [
        ("a.data.gz", &bomb[..]),
        ("a.js.gz", cut_off),
        ("a.js.br", b"x"),
    ] {
        let folder = game("Blocks", "2", "<p>two");
        std::fs::write(folder.path().join(name), bytes).unwrap();
        assert!(here.add(folder.path()).await.is_err(), "{name}");
        assert_eq!(here.games(&bob).await, before, "{name}");
        assert_eq!(here.kept(), 1, "{name}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_server_offers_so_many(pool: PgPool) {
    let here = Here::new(pool).await;
    for i in 0..MAX_GAMES {
        here.add(game(&format!("Game {i}"), "1", "x").path())
            .await
            .unwrap();
    }
    let e = here
        .add(game("One more", "1", "x").path())
        .await
        .unwrap_err();
    assert!(e.to_string().contains("remove one first"), "{e}");
    assert_eq!(here.kept(), MAX_GAMES, "nothing of the one refused");
    let newer = here.add(game("Game 7", "2", "y").path()).await.unwrap();
    assert_eq!(newer.instead_of.as_deref(), Some("1"));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_games_note_says_how_many_can_play(pool: PgPool) {
    let here = Here::new(pool).await;
    let bob = here.c.login("bob").await;
    let folder = game("Duel", "1", "<p>one");
    let note = folder.path().join(operator::NOTE);
    let plain = std::fs::read_to_string(&note).unwrap();
    for (places, offered) in [("", None), ("places = 2\n", Some(2)), ("", None)] {
        std::fs::write(&note, format!("{plain}{places}")).unwrap();
        here.add(folder.path()).await.unwrap();
        assert_eq!(here.games(&bob).await[0].places, offered);
    }
    for odd in ["0", "17", "-1", "300"] {
        std::fs::write(&note, format!("{plain}places = {odd}\n")).unwrap();
        assert!(here.add(folder.path()).await.is_err(), "{odd}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_games_note_names_the_app_whose_program_serves_it(pool: PgPool) {
    let here = Here::new(pool).await;
    let folder = game("Blocks", "1", "<p>one");
    let note = folder.path().join(operator::NOTE);
    let plain = std::fs::read_to_string(&note).unwrap();
    std::fs::write(&note, format!("{plain}app = \"com.example.blocks\"\n")).unwrap();
    let e = here.add(folder.path()).await.unwrap_err().to_string();
    assert!(
        e.contains("com.example.blocks"),
        "nobody registered it: {e}"
    );

    let alice = here.c.login("alice").await;
    let app = here.c.bot_app(&alice, "com.example.blocks", &["games"], "");
    let app = app.await.installation.app_id;
    let added = here.add(folder.path()).await.unwrap();
    let said = operator::describe_added(&added);
    assert!(
        said.contains("com.example.blocks, registered by alice"),
        "{said}"
    );
    let of = async || -> Option<uuid::Uuid> {
        let of = sqlx::query_scalar("SELECT app_id FROM games");
        of.fetch_one(&here.c.pool).await.unwrap()
    };
    assert_eq!(of().await, Some(app.as_uuid()));
    // A new version that names none has none.
    std::fs::write(&note, plain).unwrap();
    here.add(folder.path()).await.unwrap();
    assert_eq!(of().await, None);
}
