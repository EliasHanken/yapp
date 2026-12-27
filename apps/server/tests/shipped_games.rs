//! Games that come with the server (ADR-0021, point 2): the page of an official bot is put in
//! at each start, and only people in a community that added the bot are offered it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/mod.rs"]
mod support;

use std::path::Path;
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::{Ctx, PW, Ws};
use tokio_tungstenite::tungstenite::Message;
use yapp_domain::{ChannelId, GameDigest, GameId, GameTableId, WorkspaceId};
use yapp_official_bots::{CHESS, Page};
use yapp_protocol::apps::InstallAppResponse;
use yapp_protocol::game_seats::GameSeatResponse;
use yapp_protocol::game_tables::{TableHello, TableHere};
use yapp_protocol::games::{GameDto, GameListResponse};
use yapp_protocol::official::OfficialAppsResponse;
use yapp_protocol::version::FEATURES_HEADER;
use yapp_server::app::{AppState, Config, spawn};
use yapp_server::apps::official::OfficialBots;
use yapp_server::auth::hash_password;
use yapp_server::games::{operator, shipped};
use yapp_server::storage::ObjectStore;
use yapp_server::testing::{add_member, insert_user};

const PROGRAMS: &str = "games.v1,games.together.v1,games.program.v1";

/// Chess with another page, as another build of the server carries it.
fn chess(version: &str, page: &str) -> Page {
    with_note(&note(version), &[("index.html", page)])
}

fn note(version: &str) -> String {
    CHESS
        .page
        .unwrap()
        .note
        .replace("version = \"1\"", &format!("version = {version:?}"))
}

fn with_note(note: &str, files: &[(&str, &str)]) -> Page {
    let held = |text: &str| -> &'static str { Box::leak(text.to_owned().into_boxed_str()) };
    let files: Vec<_> = (files.iter())
        .map(|(name, text)| (held(name), held(text).as_bytes()))
        .collect();
    Page {
        app: CHESS.id,
        note: held(note),
        files: Box::leak(files.into_boxed_slice()),
    }
}

/// A server, and what its operator has: the database and the files.
struct Here {
    c: Ctx,
    store: ObjectStore,
    dir: tempfile::TempDir,
}

fn carrying(dir: &Path, on: bool, page: Page) -> Config {
    Config {
        objects_dir: dir.join("objects"),
        official_bots: OfficialBots {
            on,
            key_file: Some(dir.join("key")),
            carried: OfficialBots::carrying([CHESS.manifest]).unwrap(),
            pages: vec![page],
        },
        ..Config::default()
    }
}

impl Here {
    async fn new(pool: PgPool, page: Page) -> Here {
        Here::with(pool, true, page).await
    }

    async fn with(pool: PgPool, on: bool, page: Page) -> Here {
        let dir = tempfile::tempdir().unwrap();
        Here {
            c: Ctx::with_config(pool, carrying(dir.path(), on, page)).await,
            store: ObjectStore::local(dir.path().join("objects")),
            dir,
        }
    }

    /// The server again, as a build that carries `page`.
    async fn restarted(self, page: Page) -> Here {
        let Here { c, store, dir } = self;
        c.srv.shutdown().await.unwrap();
        let config = carrying(dir.path(), true, page);
        let state = AppState::with_config(c.pool.clone(), config);
        let srv = spawn(state, "127.0.0.1:0".parse().unwrap()).await.unwrap();
        let c = Ctx { srv, ..c };
        Here { c, store, dir }
    }

    async fn asks(&self, token: &str, features: &str) -> Vec<GameDto> {
        let r = self.c.http.get(self.c.url("/v1/games")).bearer_auth(token);
        let r = r.header(FEATURES_HEADER, features).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<GameListResponse>().await.unwrap().games
    }

    async fn games(&self, token: &str) -> Vec<GameDto> {
        self.asks(token, PROGRAMS).await
    }

    /// Add Chess to `ws`, as its admin does with one click.
    async fn adds_chess(&self, token: &str, ws: WorkspaceId) -> InstallAppResponse {
        let r = self.c.get(token, "/v1/apps/official").await;
        let apps = r.json::<OfficialAppsResponse>().await.unwrap().apps;
        let version = apps[0].manifest["version"].as_str().unwrap().to_owned();
        let r = (self.c)
            .install(token, ws, apps[0].id, &version, &["games"])
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    async fn sits(&self, token: &str, channel: ChannelId, game: GameId) -> StatusCode {
        // Whoever sits is connected.
        let _gateway = self
            .c
            .gateway_with(token, &["games.together.v1", "games.program.v1"])
            .await;
        let r = self.c.http.put(self.c.url("/v1/games/seat"));
        let r = r.bearer_auth(token).header(FEATURES_HEADER, PROGRAMS);
        let at = json!({ "channel_id": channel, "game_id": game });
        r.json(&at).send().await.unwrap().status()
    }

    /// Every game there is: its id, maker, version and digest, by name.
    async fn stored(&self) -> Vec<(uuid::Uuid, String, String, String)> {
        let sql = "SELECT id, maker, version, digest FROM games ORDER BY name";
        sqlx::query_as(sql).fetch_all(&self.c.pool).await.unwrap()
    }

    async fn version(&self) -> String {
        let [(_, _, version, _)] = &self.stored().await[..] else {
            panic!("{:?}", self.stored().await)
        };
        version.clone()
    }

    async fn add(&self, note: &str, page: &str) -> anyhow::Result<operator::Added> {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(operator::NOTE), note).unwrap();
        std::fs::write(dir.path().join("index.html"), page).unwrap();
        operator::add(&self.c.pool, &self.store, dir.path()).await
    }

    async fn removes(&self, name: &str) -> Option<GameId> {
        let removed = operator::remove(&self.c.pool, &self.store, name).await;
        removed.unwrap()
    }

    /// The packages the server keeps.
    fn kept(&self) -> Vec<std::path::PathBuf> {
        let Ok(shards) = std::fs::read_dir(self.dir.path().join("objects/objects")) else {
            return Vec::new();
        };
        let files = |shard: std::io::Result<std::fs::DirEntry>| {
            std::fs::read_dir(shard.unwrap().path()).unwrap()
        };
        shards.flat_map(files).map(|f| f.unwrap().path()).collect()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn an_admin_adds_chess_and_only_that_community_is_offered_it(pool: PgPool) {
    let here = Here::new(pool, CHESS.page.unwrap()).await;
    let (alice, bob) = (here.c.login("alice").await, here.c.login("bob").await);
    let carol = here.c.login("carol").await;
    assert_eq!(here.stored().await.len(), 1, "nobody ran a command");
    assert_eq!(here.games(&alice).await, [], "nobody added it");

    let ws = here.c.s.ws_a;
    let added = here.adds_chess(&alice, ws).await;
    for member in [&alice, &bob] {
        let games = here.games(member).await;
        let [chess] = &games[..] else {
            panic!("{games:?}")
        };
        assert_eq!(chess.name.as_str(), "Chess");
        assert_eq!(chess.only_in, Some(vec![ws]));
        assert!(chess.is_in(Some(ws)) && !chess.is_in(None));
        assert!(!chess.is_in(Some(here.c.s.ws_b)));
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../games/chess");
        let folder = yapp_web_game::package::pack(&folder, &yapp_web_game::page::RULES).unwrap();
        let digest = yapp_web_game::package::digest(&folder.bytes);
        assert_eq!(chess.digest.as_str(), digest, "the page of this repository");
    }
    assert!(here.games(&alice).await[0].comes_with_server);
    assert_eq!(here.games(&carol).await, [], "not in a community with it");
    let too_old = here.asks(&alice, "games.v1").await;
    assert_eq!(too_old, [], "as any game with a program");

    // The rest of the server's games are everywhere, as they were.
    let note = "name = \"Snake\"\nmaker = \"Ada\"\nversion = \"1\"\nlicence = \"MIT\"\n";
    here.add(note, "<p>snake").await.unwrap();
    let everywhere = here.games(&carol).await;
    assert_eq!(everywhere.len(), 1);
    assert_eq!(everywhere[0].only_in, None);

    let path = format!("/v1/installations/{}", added.installation.id);
    let gone = here.c.http.delete(here.c.url(&path)).bearer_auth(&alice);
    assert!(gone.send().await.unwrap().status().is_success());
    let left = here.games(&alice).await;
    assert_eq!(left.len(), 1, "Snake: {left:?}");
}

#[sqlx::test(migrations = "./migrations")]
async fn nobody_sits_at_it_where_it_wasnt_added(pool: PgPool) {
    let here = Here::new(pool, CHESS.page.unwrap()).await;
    let alice = here.c.login("alice").await;
    let game = GameId::from_uuid(here.stored().await[0].0);
    let general = here.c.s.a_general;
    assert_eq!(
        here.sits(&alice, general, game).await,
        StatusCode::NOT_FOUND
    );
    here.adds_chess(&alice, here.c.s.ws_a).await;
    assert_eq!(here.sits(&alice, general, game).await, StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_sits_at_it_gets_up_once_its_bot_is_gone(pool: PgPool) {
    let here = Here::new(pool, CHESS.page.unwrap()).await;
    let alice = here.c.login("alice").await;
    let game = GameId::from_uuid(here.stored().await[0].0);
    let general = here.c.s.a_general;
    let added = here.adds_chess(&alice, here.c.s.ws_a).await;
    let features = ["games.together.v1", "games.program.v1"];
    let _gateway = here.c.gateway_with(&alice, &features).await;
    let r = here.c.http.put(here.c.url("/v1/games/seat"));
    let r = r.bearer_auth(&alice).header(FEATURES_HEADER, PROGRAMS);
    let at = json!({ "channel_id": general, "game_id": game });
    assert_eq!(r.json(&at).send().await.unwrap().status(), StatusCode::OK);
    let state = here.c.srv.state();
    let looks = async || {
        yapp_server::games::seats::read_all_again(state)
            .await
            .unwrap();
        state.hub.players_in(general).len()
    };
    assert_eq!(looks().await, 1);
    let path = format!("/v1/installations/{}", added.installation.id);
    let gone = here.c.http.delete(here.c.url(&path)).bearer_auth(&alice);
    assert!(gone.send().await.unwrap().status().is_success());
    assert_eq!(looks().await, 0);
}

/// Somebody's page at a table of the game.
struct AtTable {
    ws: Ws,
    token: String,
    table: GameTableId,
}

impl AtTable {
    async fn comes(
        here: &Here,
        token: &str,
        table: GameTableId,
        page: Option<GameDigest>,
    ) -> AtTable {
        let url = format!("ws://{}/v1/games/table", here.c.srv.addr);
        let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        let hello = TableHello {
            protocol: 1,
            token: token.to_owned(),
            table,
            page,
        };
        let hello = Message::Text(hello.to_line().into());
        ws.send(hello).await.unwrap();
        AtTable {
            ws,
            token: token.to_owned(),
            table,
        }
    }

    /// What those who are here are called, as it's said next. `None`: it's closed.
    async fn next(&mut self) -> Option<Vec<String>> {
        let next = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let text = match self.ws.next().await {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Close(_)) | Err(_)) | None => return None,
                    Some(Ok(_)) => continue,
                };
                if let Some(here) = text.lines().rev().find_map(TableHere::read) {
                    return Some(here.people.into_iter().map(|p| p.name).collect());
                }
            }
        });
        next.await.expect("nobody says who is here")
    }

    /// It hears of guests alone from now on, if it's still at a table.
    async fn hears_no_names(&mut self) {
        let named = |names: &Vec<String>| names.iter().any(|name| !name.starts_with("Guest "));
        while self.next().await.is_some_and(|names| named(&names)) {}
    }
}

/// Page, program and server are one party only if the page that's open is the one in this
/// program, and the bot is ours and not taken from everybody. What an app was told of the game
/// earlier doesn't count.
#[sqlx::test(migrations = "./migrations")]
async fn only_our_own_open_page_hears_names(pool: PgPool) {
    let here = Here::new(pool, CHESS.page.unwrap()).await;
    let alice = here.c.login("alice").await;
    here.c.make_developer(&alice).await;
    here.adds_chess(&alice, here.c.s.ws_a).await;
    let game = here.games(&alice).await.remove(0);
    let ours = Some(game.digest.clone());
    let mut gateways = Vec::new();
    let mut comes = async |name: &str, page: Option<GameDigest>| {
        let c = &here.c;
        if name == "dan" {
            let user = insert_user(&c.pool, name, &hash_password(PW).unwrap()).await;
            add_member(&c.pool, c.s.ws_a, user, "member").await;
        }
        let token = c.login(name).await;
        let features = ["games.together.v1", "games.table.v1", "games.program.v1"];
        gateways.push(c.gateway_with(&token, &features).await);
        let sits = c.http.put(c.url("/v1/games/seat")).bearer_auth(&token);
        let sits = sits.header(FEATURES_HEADER, format!("{PROGRAMS},games.table.v1"));
        let at = json!({ "channel_id": c.s.a_general, "game_id": game.id });
        let seat = sits.json(&at).send().await.unwrap();
        assert_eq!(seat.status(), StatusCode::OK, "{name}");
        let seat = seat.json::<GameSeatResponse>().await.unwrap().seat;
        AtTable::comes(&here, &token, seat.table.unwrap(), page).await
    };
    let mut hers = comes("alice", ours.clone()).await;
    assert_eq!(hers.next().await.unwrap(), ["Alice"]);
    // A window that was opened with another package, though this one is offered now, and an app
    // that doesn't say.
    let other = GameDigest::parse(&"1".repeat(64)).unwrap();
    let mut his = comes("bob", Some(other)).await;
    assert_eq!(his.next().await.unwrap(), ["Guest 1", "Guest 2"]);
    assert_eq!(hers.next().await.unwrap(), ["Alice", "Bob"]);
    let mut dans = comes("dan", None).await;
    assert_eq!(
        dans.next().await.unwrap(),
        ["Guest 1", "Guest 2", "Guest 3"]
    );
    assert_eq!(hers.next().await.unwrap(), ["Alice", "Bob", "Dan"]);

    let app = game.program.unwrap();
    let kill = async |killed: bool| {
        let url = here.c.url(&format!("/v1/apps/{app}/killed"));
        let r = here.c.http.put(url).bearer_auth(&alice);
        let r = r.json(&json!({ "killed": killed })).send().await.unwrap();
        assert!(r.status().is_success(), "{}", r.status());
    };
    kill(true).await;
    hers.hears_no_names().await;
    let mut again = AtTable::comes(&here, &dans.token, dans.table, ours.clone()).await;
    again.hears_no_names().await;
    // Put back, and then taken away where the server doesn't hear of it: it looks again whenever
    // somebody comes.
    kill(false).await;
    let mut hers = comes("alice", ours.clone()).await;
    while !hers.next().await.unwrap().contains(&"Alice".to_owned()) {}
    let sql = "UPDATE apps SET killed_at = now() WHERE official";
    sqlx::query(sql).execute(&here.c.pool).await.unwrap();
    let mut again = AtTable::comes(&here, &hers.token, hers.table, ours).await;
    again.hears_no_names().await;
}

#[sqlx::test(migrations = "./migrations")]
async fn switched_off_it_stays_off_until_its_put_back(pool: PgPool) {
    let pages = [chess("1", "<p>one"), chess("2", "<p>two")];
    let here = Here::new(pool, pages[0]).await;
    assert!(here.removes("chess").await.is_some());
    assert_eq!(here.kept().len(), 0);
    let here = here.restarted(pages[1]).await;
    assert_eq!(here.stored().await, [], "remembered, for a newer page too");
    let off = shipped::switched_off(&here.c.pool).await.unwrap();
    assert_eq!(off, ["yapp.chess"]);

    let on = async |name| shipped::switch_on(&here.c.pool, &here.store, &pages[1..], name).await;
    let e = on("Go").await.unwrap_err().to_string();
    assert!(e.contains("chess"), "says what there is: {e}");
    assert_eq!(here.stored().await, []);
    on("chess").await.unwrap();
    assert_eq!(here.version().await, "2");
    on("Chess").await.unwrap();
    let here = here.restarted(pages[1]).await;
    assert_eq!(here.version().await, "2");
    assert_eq!(shipped::switched_off(&here.c.pool).await.unwrap().len(), 0);
}

/// Whoever runs the server switched ours off and approved a copy of their own: it's theirs.
#[sqlx::test(migrations = "./migrations")]
async fn a_copy_added_while_its_off_stays_as_it_is(pool: PgPool) {
    let here = Here::new(pool, chess("1", "<p>one")).await;
    here.removes("Chess").await.unwrap();
    here.add(&note("mine"), "<p>mine").await.unwrap();
    let here = here.restarted(chess("2", "<p>two")).await;
    assert_eq!(here.version().await, "mine");
}

#[sqlx::test(migrations = "./migrations")]
async fn another_makers_chess_stays(pool: PgPool) {
    let here = Here::with(pool, false, chess("1", "<p>one")).await;
    let ours = note("theirs");
    let without_the_bot = ours.replace("app = \"yapp.chess\"", "");
    let theirs = without_the_bot.replace("maker = \"YAPP\"", "maker = \"Eve\"");
    // Anybody can write YAPP in a note: only the bot makes it ours.
    let mut here = here;
    for note in [&theirs, &without_the_bot] {
        here.add(note, "<p>theirs").await.unwrap();
        let before = here.stored().await;
        here = here.restarted(chess("1", "<p>one")).await;
        assert_eq!(here.stored().await, before);
        assert_eq!(here.kept().len(), 1, "nothing of ours is left lying");
        here.removes("Chess").await.unwrap();
    }
    // Neither was ours, so nothing is switched off.
    let here = here.restarted(chess("1", "<p>one")).await;
    assert_eq!(here.version().await, "1");
}

/// Another game that whoever runs the server gave our bot, under its own name or as another
/// maker's Chess.
#[sqlx::test(migrations = "./migrations")]
async fn a_game_that_has_the_bot_already_keeps_it(pool: PgPool) {
    let mut here = Here::new(pool, chess("1", "<p>one")).await;
    let schach = note("1").replace("\"Chess\"", "\"Schach\"");
    let eves = note("1").replace("maker = \"YAPP\"", "maker = \"Eve\"");
    let mut name = "Chess";
    for (theirs, called) in [(schach, "Schach"), (eves, "Chess")] {
        here.removes(name).await.unwrap();
        name = called;
        here.add(&theirs, "<p>theirs").await.unwrap();
        let forget = "DELETE FROM shipped_games_off";
        sqlx::query(forget).execute(&here.c.pool).await.unwrap();
        let before = here.stored().await;
        here = here.restarted(chess("1", "<p>one")).await;
        assert_eq!(here.stored().await, before, "{called}");
    }
}

/// Apps trust such a page with the names at the table: only the very page built into this
/// server gets that, and no name, maker or bot that a note claims.
#[sqlx::test(migrations = "./migrations")]
async fn only_the_page_built_into_the_server_is_said_to_come_with_it(pool: PgPool) {
    let ours = chess("1", "<p>one");
    let here = Here::new(pool, ours).await;
    let alice = here.c.login("alice").await;
    here.adds_chess(&alice, here.c.s.ws_a).await;
    let said = async || {
        let games = here.games(&alice).await;
        assert_eq!(games.len(), 1, "{games:?}");
        games[0].comes_with_server
    };
    assert!(said().await);

    // Approved by hand, our note and all: another page.
    here.add(&note("1"), "<p>another").await.unwrap();
    assert!(!said().await, "a copy with another digest");
    here.removes("Chess").await.unwrap();
    let eves = note("1").replace("maker = \"YAPP\"", "maker = \"Eve\"");
    let added = here.add(&eves, "<p>eve").await.unwrap();
    assert!(!said().await, "another maker's page that names our bot");
    let printed = operator::describe_added(&added);
    assert!(printed.contains("says nothing for the page"), "{printed}");
    here.removes("Chess").await.unwrap();

    // Our very files for somebody else's program: that one would hear the names.
    let theirs = here.c.bot_app(&alice, "com.example.chess", &["games"], "");
    theirs.await;
    let note = note("1").replace("yapp.chess", "com.example.chess");
    here.add(&note, "<p>one").await.unwrap();
    assert!(!said().await, "not our bot");
    here.removes("Chess").await.unwrap();

    shipped::switch_on(&here.c.pool, &here.store, &[ours], "chess")
        .await
        .unwrap();
    assert!(said().await);
    // Stored by another build: only what runs now counts.
    let two = chess("2", "<p>two");
    here.add(two.note, "<p>two").await.unwrap();
    assert!(!said().await);
}

/// What people saved is filed under the game's id.
#[sqlx::test(migrations = "./migrations")]
async fn a_copy_approved_by_hand_is_taken_over_with_what_people_saved(pool: PgPool) {
    let here = Here::new(pool, chess("0", "<p>zero")).await;
    here.removes("Chess").await.unwrap();
    here.add(&note("by hand"), "<p>by hand").await.unwrap();
    let forget = "DELETE FROM shipped_games_off";
    sqlx::query(forget).execute(&here.c.pool).await.unwrap();
    let by_hand = here.stored().await.remove(0);
    let here = here.restarted(chess("1", "<p>one")).await;
    let ours = here.stored().await.remove(0);
    assert_eq!((ours.0, ours.2.as_str()), (by_hand.0, "1"));
    assert_ne!(ours.3, by_hand.3);
    assert_eq!(here.kept().len(), 1, "the old package went");
}

#[sqlx::test(migrations = "./migrations")]
async fn each_build_brings_its_own_page_the_older_one_too(pool: PgPool) {
    let (old, new) = (chess("1", "<p>one"), chess("2", "<p>two"));
    let mut here = Here::new(pool, old).await;
    let first = here.stored().await.remove(0);
    for (page, version) in [(new, "2"), (old, "1")] {
        here = here.restarted(page).await;
        assert_eq!(here.version().await, version);
        assert_eq!(here.stored().await[0].0, first.0, "the same game");
        assert_eq!(here.kept().len(), 1);
    }
    assert_eq!(here.stored().await[0], first);
    // What the note says isn't in the package.
    let renamed = with_note(
        &note("1").replace("Apache-2.0 OR MIT", "MIT"),
        &[("index.html", "<p>one")],
    );
    let here = here.restarted(renamed).await;
    let licence: String = sqlx::query_scalar("SELECT licence FROM games")
        .fetch_one(&here.c.pool)
        .await
        .unwrap();
    assert_eq!(licence, "MIT");
}

#[sqlx::test(migrations = "./migrations")]
async fn the_same_page_is_left_alone_unless_its_file_is_gone(pool: PgPool) {
    let page = chess("1", "<p>one");
    let here = Here::new(pool, page).await;
    let kept = here.kept();
    assert_eq!(kept.len(), 1);
    let here = here.restarted(page).await;
    assert_eq!(here.kept(), kept);
    // A database put back without its files.
    std::fs::remove_file(&kept[0]).unwrap();
    let here = here.restarted(page).await;
    assert_eq!(here.kept().len(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_broken_page_never_stops_the_start(pool: PgPool) {
    let mut here = Here::new(pool, chess("1", "<p>one")).await;
    let before = here.stored().await;
    assert_eq!(before.len(), 1);
    let index = [("index.html", "<p>new")];
    let broken = [
        with_note(&note("2"), &[("page.js", "1")]),
        with_note("name = ", &index),
        with_note(
            &note("2").replace("yapp.chess", "com.example.chess"),
            &index,
        ),
        with_note(&note("2").replace("app = \"yapp.chess\"", ""), &index),
    ];
    for page in broken {
        here = here.restarted(page).await;
        assert_eq!(here.stored().await, before, "the one before stays");
        assert_eq!(here.kept().len(), 1);
        here.c.login("alice").await;
    }
    // Nor does a folder it can't write in.
    let objects = here.dir.path().join("objects");
    std::fs::rename(&objects, here.dir.path().join("away")).unwrap();
    std::fs::write(&objects, "not a folder").unwrap();
    let here = here.restarted(chess("2", "<p>two")).await;
    assert_eq!(here.stored().await, before);
    here.c.login("alice").await;
}

/// Its bot isn't there to play: off, taken from everybody, or somebody else's app.
#[sqlx::test(migrations = "./migrations")]
async fn it_isnt_put_in_without_its_bot(pool: PgPool) {
    let page = chess("1", "<p>one");
    let here = Here::with(pool, false, page).await;
    assert_eq!(here.stored().await, [], "the bots are off");
    let here = here.restarted(page).await;
    assert_eq!(here.stored().await.len(), 1);
    sqlx::query("DELETE FROM games")
        .execute(&here.c.pool)
        .await
        .unwrap();
    let alice = here.c.login("alice").await;
    here.c
        .bot_app(&alice, "com.example.chess", &["games"], "")
        .await;
    for (sql, why) in [
        ("UPDATE apps SET killed_at = now() WHERE official", "killed"),
        // Before these ids were kept back anybody could have one.
        (
            "UPDATE apps SET manifest_id = 'yapp.old' WHERE official; \
             UPDATE apps SET manifest_id = 'yapp.chess' WHERE NOT official",
            "theirs",
        ),
    ] {
        sqlx::raw_sql(sql).execute(&here.c.pool).await.unwrap();
        let e = shipped::ship(&here.c.pool, &here.store, &page).await;
        assert!(e.is_err(), "{why}");
        assert_eq!(here.stored().await, [], "{why}");
    }
}
