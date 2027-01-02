//! Playing together in a channel (`games.together.v1`, T123): who may sit down at a game there,
//! who hears of it, and everything that makes them get up.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod apps;
#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;
#[path = "support/voice.rs"]
mod voice;

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::{PgPool, PgTransaction};
use support::{Ctx, Ws, comes_true, error_code, next_matching};
use tokio_tungstenite::tungstenite::Message;
use tracing::Instrument;
use uuid::Uuid;
use yapp_domain::{ChannelId, GameId, GameLabel, MAX_GAME_SEATS, SessionId, UserId, WorkspaceId};
use yapp_protocol::game_seats::{GameSeatDto, GameSeatResponse, SeatGameDto};
use yapp_protocol::games::GameKind;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{
    AuditAction, AuditLogResponse, ErrorBody, ListWorkspacesResponse, OpenDirectResponse,
    RateLimitKind,
};
use yapp_server::app::Config;
use yapp_server::hub::{GameSeatRefused, Hub, KillSwitch, Registration};
use yapp_server::testing::{add_channel_member, add_member, insert_channel, insert_user};

/// An app that shows who plays.
const APP: &[&str] = &["resume.v1", "directory.v1", "games.together.v1"];
/// Long enough for a frame that was sent to have come.
const QUIET: Duration = Duration::from_millis(400);

impl Ctx {
    /// A game on the server's list.
    async fn game(&self, name: &str) -> GameId {
        let id = GameId::from_uuid(Uuid::now_v7());
        sqlx::query(
            "INSERT INTO games (id, name, maker, version, licence, kind, by_keyboard, package, \
                 size, digest) VALUES ($1, $2, 'Ada', '1', 'MIT', 'web', true, $3, 1, $4)",
        )
        .bind(id.as_uuid())
        .bind(name)
        .bind(Uuid::now_v7())
        .bind("0f".repeat(32))
        .execute(&self.pool)
        .await
        .unwrap();
        id
    }

    async fn try_play(&self, token: &str, channel: ChannelId, game: GameId) -> Response {
        let body = json!({ "channel_id": channel, "game_id": game });
        self.ask(token, Method::PUT, "/v1/games/seat", &body).await
    }

    async fn play(&self, token: &str, channel: ChannelId, game: GameId) -> GameSeatDto {
        let r = self.try_play(token, channel, game).await;
        let status = r.status();
        let said = r.text().await.unwrap();
        assert_eq!(status, StatusCode::OK, "{said}");
        serde_json::from_str::<GameSeatResponse>(&said)
            .unwrap()
            .seat
    }

    /// The game of whoever has `token` says how it goes, at the table bob's seat is at.
    async fn says(&self, token: &str, game: GameId, score: Option<&str>) -> Response {
        let seat = self.srv.state().hub.game_seat_of(self.s.bob);
        let table = seat.and_then(|seat| seat.table);
        let body = json!({ "game_id": game, "table": table, "score": score });
        self.ask(token, Method::PUT, "/v1/games/seat/score", &body)
            .await
    }

    /// What stands on `who`'s seat.
    fn stands(&self, who: UserId) -> Option<String> {
        let hub = &self.srv.state().hub;
        let score = hub.game_seat_of(who)?.score?;
        Some(score.as_str().to_owned())
    }

    async fn get_up(&self, token: &str) {
        let r = self.ask(token, Method::DELETE, "/v1/games/seat", &Value::Null);
        assert_eq!(r.await.status(), StatusCode::NO_CONTENT);
    }

    async fn games_on(&self, token: &str, ws: WorkspaceId, on: bool) -> Response {
        let path = format!("/v1/workspaces/{ws}/games");
        let body = json!({ "enabled": on });
        self.ask(token, Method::PUT, &path, &body).await
    }

    /// A connection of an app that shows who plays, and who it's told does.
    async fn connect(&self, token: &str) -> (Ws, Vec<(UserId, ChannelId)>) {
        let mut ws = self.gateway_with(token, APP).await;
        match told(&mut ws).await {
            Told::Everyone(seats) => (ws, seats),
            other => panic!("the snapshot is first, not {other:?}"),
        }
    }

    async fn direct(&self, token: &str, with: UserId) -> ChannelId {
        let body = json!({ "user_ids": [with] });
        let r = self.post_json(token, "/v1/dms", &body).await;
        let opened: OpenDirectResponse = r.json().await.unwrap();
        opened.direct.id
    }

    async fn block(&self, token: &str, who: UserId) {
        let path = format!("/v1/account/blocks/{who}");
        let r = self.ask(token, Method::PUT, &path, &Value::Null).await;
        assert!(r.status().is_success(), "{}", r.status());
    }

    async fn drop_member(&self, token: &str, user: UserId) {
        let path = format!("/v1/workspaces/{}/members/{user}", self.s.ws_a);
        let r = self.ask(token, Method::DELETE, &path, &Value::Null).await;
        assert!(r.status().is_success(), "{}", r.status());
    }

    /// Everything that reads `table` waits until this is let go.
    async fn hold_table(&self, table: &str) -> PgTransaction<'static> {
        let mut held = self.pool.begin().await.unwrap();
        let lock = format!("LOCK TABLE {table} IN ACCESS EXCLUSIVE MODE");
        let lock = sqlx::raw_sql(sqlx::AssertSqlSafe(lock));
        lock.execute(&mut *held).await.unwrap();
        held
    }

    /// Whoever sits down was looked at, and waits for the game's name.
    async fn hold_the_games(&self) -> PgTransaction<'static> {
        self.hold_table("games").await
    }

    /// `sql`, past the server: nothing tells it of what that changes.
    async fn behind_its_back(&self, sql: &'static str) {
        sqlx::raw_sql(sql).execute(&self.pool).await.unwrap();
    }

    /// Who plays in `channel`, as the server holds it.
    fn players(&self, channel: ChannelId) -> Vec<UserId> {
        self.srv.state().hub.players_in(channel)
    }
}

/// What an app was told of who plays.
#[derive(Debug, PartialEq, Eq)]
enum Told {
    Everyone(Vec<(UserId, ChannelId)>),
    Sat(UserId, ChannelId, String),
    Left(UserId, ChannelId),
}

fn about_games(frame: ServerFrame) -> Option<Told> {
    match frame {
        ServerFrame::GameSnapshot { seats } => {
            let seats = seats.iter().map(|s| (s.user_id, s.channel_id));
            Some(Told::Everyone(seats.collect()))
        }
        ServerFrame::GameJoined(s) => {
            Some(Told::Sat(s.user_id, s.channel_id, s.game.name.to_string()))
        }
        ServerFrame::GameLeft {
            user_id,
            channel_id,
            ..
        } => Some(Told::Left(user_id, channel_id)),
        _ => None,
    }
}

/// The next that's told of who plays.
async fn told(ws: &mut Ws) -> Told {
    next_matching(ws, "word of who plays", about_games).await
}

/// `ws` hears nothing of who plays, `why`.
async fn not_told(ws: &mut Ws, why: &str) {
    let deadline = tokio::time::Instant::now() + QUIET;
    while let Ok(Some(Ok(frame))) = tokio::time::timeout_at(deadline, ws.next()).await {
        if let Message::Text(t) = frame
            && let Ok(Some(frame)) = ServerFrame::decode(&t)
        {
            assert_eq!(about_games(frame), None, "{why}");
        }
    }
}

fn sat(user: UserId, channel: ChannelId, game: &str) -> Told {
    Told::Sat(user, channel, game.to_owned())
}

/// Everything logged while its subscriber is the default one. The server runs on the test's
/// own thread, so that's all of it.
#[derive(Clone, Default)]
struct Kept(Arc<Mutex<Vec<u8>>>);

impl Kept {
    fn subscriber(&self) -> impl tracing::Subscriber + Send + Sync + use<> {
        let writer = self.clone();
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_writer(move || writer.clone())
            .finish()
    }

    fn said(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl Write for Kept {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Alice, who owns the workspace, and bob, each with an app that shows who plays; a game.
struct Table {
    c: Ctx,
    general: ChannelId,
    game: GameId,
    alice: String,
    bob: String,
    alices: Ws,
    bobs: Ws,
}

impl Table {
    async fn new(pool: PgPool) -> Table {
        Table::with(pool, Config::default()).await
    }

    async fn with(pool: PgPool, config: Config) -> Table {
        let c = Ctx::with_config(pool, config).await;
        let (alice, bob) = (c.login("alice").await, c.login("bob").await);
        let game = c.game("2048").await;
        let (alices, _) = c.connect(&alice).await;
        let (bobs, _) = c.connect(&bob).await;
        Table {
            general: c.s.a_general,
            game,
            alice,
            bob,
            alices,
            bobs,
            c,
        }
    }

    /// Bob plays in `channel`, and alice saw him sit down.
    async fn bob_plays_in(&mut self, channel: ChannelId) {
        self.c.play(&self.bob, channel, self.game).await;
        let seen = told(&mut self.alices).await;
        assert_eq!(seen, sat(self.c.s.bob, channel, "2048"));
    }

    /// Alice is told that bob isn't in `channel` any more, and he isn't.
    async fn bob_got_up(&mut self, channel: ChannelId, why: &str) {
        let bob = self.c.s.bob;
        assert_eq!(
            told(&mut self.alices).await,
            Told::Left(bob, channel),
            "{why}"
        );
        assert!(!self.c.players(channel).contains(&bob), "{why}");
    }

    /// Alice gained a channel, and nobody plays anywhere she reads.
    async fn alice_gained_one(&mut self) {
        assert_eq!(told(&mut self.alices).await, Told::Everyone(vec![]));
    }

    async fn bob_is_refused(&self, channel: ChannelId, status: StatusCode, code: &str) {
        let r = self.c.try_play(&self.bob, channel, self.game).await;
        assert_eq!(r.status(), status, "{code}");
        assert_eq!(error_code(r).await, code);
        assert!(!self.c.players(channel).contains(&self.c.s.bob), "{code}");
    }
}

// ---- who hears of it -----------------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn everyone_who_reads_the_channel_sees_who_plays(pool: PgPool) {
    let mut t = Table::new(pool).await;
    let (alice, bob, general) = (t.c.s.alice, t.c.s.bob, t.general);
    let carol = t.c.login("carol").await;
    let (mut carols, _) = t.c.connect(&carol).await;
    let phone = t.c.login("bob").await;
    let mut old_app = t.c.gateway_with(&phone, &["resume.v1", "games.v1"]).await;

    let seat = t.c.play(&t.alice, general, t.game).await;
    assert_eq!((seat.user_id, seat.channel_id), (alice, general));
    assert_eq!((seat.game.id, seat.game.kind), (t.game, GameKind::Web));
    assert_eq!(seat.game.name.as_str(), "2048", "from the server's list");
    assert_eq!(told(&mut t.bobs).await, sat(alice, general, "2048"));
    assert_eq!(told(&mut t.alices).await, sat(alice, general, "2048"));
    t.bob_plays_in(general).await;

    let tablet = t.c.login("alice").await;
    let (_tablets, seats) = t.c.connect(&tablet).await;
    assert_eq!(
        seats,
        [(alice, general), (bob, general)],
        "as they sat down"
    );

    t.c.get_up(&t.alice).await;
    assert_eq!(told(&mut t.alices).await, Told::Left(alice, general));
    assert_eq!(told(&mut t.bobs).await, sat(bob, general, "2048"));
    assert_eq!(told(&mut t.bobs).await, Told::Left(alice, general));
    t.c.get_up(&t.alice).await;
    not_told(&mut t.bobs, "she was up already").await;
    not_told(&mut carols, "carol isn't in this workspace").await;
    not_told(&mut old_app, "an app that doesn't show it").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_private_channels_players_reach_nobody_outside(pool: PgPool) {
    let mut t = Table::new(pool).await;
    let (private, alice, bob) = (t.c.s.a_private, t.c.s.alice, t.c.s.bob);
    t.c.play(&t.alice, private, t.game).await;
    assert_eq!(told(&mut t.alices).await, sat(alice, private, "2048"));

    not_told(&mut t.bobs, "bob can't see that channel").await;
    let phone = t.c.login("bob").await;
    let (_phones, seats) = t.c.connect(&phone).await;
    assert_eq!(seats, [], "nor in what he's told on connecting");
    let there = t.c.try_play(&t.bob, private, t.game).await;
    let nowhere = t.c.try_play(&t.bob, ChannelId::new(), t.game).await;
    assert_eq!(there.status(), StatusCode::NOT_FOUND);
    assert_eq!(nowhere.status(), StatusCode::NOT_FOUND);
    let (there, nowhere) = (there.text().await.unwrap(), nowhere.text().await.unwrap());
    assert_eq!(there, nowhere, "it isn't said that there is one");

    // Once he's let in, he's told at once who plays there.
    let path = format!("/v1/channels/{private}/members/{bob}");
    let r = t.c.ask(&t.alice, Method::PUT, &path, &Value::Null).await;
    assert!(r.status().is_success(), "{}", r.status());
    let now = Told::Everyone(vec![(alice, private)]);
    assert_eq!(told(&mut t.bobs).await, now);

    // And out again, he hears nothing more of it.
    let r = t.c.ask(&t.alice, Method::DELETE, &path, &Value::Null).await;
    assert!(r.status().is_success(), "{}", r.status());
    let (mut again, seats) = t.c.connect(&t.bob).await;
    assert_eq!(seats, []);
    t.c.get_up(&t.alice).await;
    assert_eq!(told(&mut t.alices).await, Told::Left(alice, private));
    not_told(&mut again, "he's out").await;
}

/// What an app held of a channel it lost may be old by the time it gains it back.
#[sqlx::test(migrations = "./migrations")]
async fn a_channel_gained_back_is_told_of_also_when_nobody_plays_there(pool: PgPool) {
    let mut t = Table::new(pool).await;
    let (private, alice, bob) = (t.c.s.a_private, t.c.s.alice, t.c.s.bob);
    let path = format!("/v1/channels/{private}/members/{bob}");
    let let_in = async |method: Method| {
        let r = t.c.ask(&t.alice, method, &path, &Value::Null).await;
        assert!(r.status().is_success(), "{}", r.status());
    };
    t.c.play(&t.alice, private, t.game).await;
    let_in(Method::PUT).await;
    let there = Told::Everyone(vec![(alice, private)]);
    assert_eq!(told(&mut t.bobs).await, there);

    let_in(Method::DELETE).await;
    let (mut bobs, _) = t.c.connect(&t.bob).await;
    t.c.get_up(&t.alice).await;
    not_told(&mut bobs, "he's out").await;
    let_in(Method::PUT).await;
    assert_eq!(told(&mut bobs).await, Told::Everyone(vec![]));
}

#[sqlx::test(migrations = "./migrations")]
async fn who_plays_what_is_never_logged(pool: PgPool) {
    let kept = Kept::default();
    let _guard = tracing::subscriber::set_default(kept.subscriber());

    let mut t = Table::new(pool).await;
    let lantern = t.c.game("Lantern").await;
    let (bob, general) = (t.c.s.bob, t.general);
    t.c.play(&t.bob, general, lantern).await;
    t.c.get_up(&t.bob).await;
    t.c.play(&t.bob, general, lantern).await;
    assert_eq!(told(&mut t.alices).await, sat(bob, general, "Lantern"));
    for (score, status) in [
        ("4 of 6 tries", StatusCode::NO_CONTENT),
        ("4 of 6 tries\n", StatusCode::BAD_REQUEST),
    ] {
        let r = t.c.says(&t.bob, lantern, Some(score)).await;
        assert_eq!(r.status(), status);
    }
    // Even when looking again fails, and they get up for that.
    t.c.behind_its_back("ALTER TABLE channels RENAME COLUMN medium TO elsewhere")
        .await;
    t.c.srv.state().recheck_seats(&[bob]).await;
    assert_eq!(t.c.players(general), [], "failing closed");

    let log = kept.said();
    assert!(
        log.contains("looking again at seats"),
        "it hears the server"
    );
    let about_seats = log.lines().filter(|l| l.contains("yapp_server"));
    for line in about_seats {
        for private in ["Lantern", "of 6", &lantern.to_string(), &bob.to_string()] {
            assert!(!line.contains(private), "{line}");
        }
    }
}

// ---- how it goes (`games.score.v1`) ---------------------------------------------------------

/// The next that's told of how it goes for somebody.
async fn told_score(ws: &mut Ws) -> (UserId, Option<String>) {
    next_matching(ws, "word of how it goes", |frame| match frame {
        ServerFrame::GameJoined(s) => Some((s.user_id, s.score.map(|s| s.as_str().to_owned()))),
        _ => None,
    })
    .await
}

#[sqlx::test(migrations = "./migrations")]
async fn what_a_game_says_stands_on_the_seat_for_whoever_reads_the_channel(pool: PgPool) {
    let mut t = Table::new(pool).await;
    let (bob, general) = (t.c.s.bob, t.general);
    t.bob_plays_in(general).await;
    let app = [APP, &["games.score.v1"]].concat();
    let tablet = t.c.login("alice").await;
    let mut tablets = t.c.gateway_with(&tablet, &app).await;
    let carol = t.c.login("carol").await;
    let mut carols = t.c.gateway_with(&carol, &app).await;
    for ws in [&mut tablets, &mut carols] {
        assert!(matches!(told(ws).await, Told::Everyone(_)));
    }

    let r = t.c.says(&t.bob, t.game, Some(" 4 of 6 tries ")).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let four = (bob, Some("4 of 6 tries".to_owned()));
    assert_eq!(told_score(&mut tablets).await, four);
    // Whoever comes later sees it too.
    let phone = t.c.login("alice").await;
    let mut phones = t.c.gateway_with(&phone, &app).await;
    let there = next_matching(&mut phones, "who plays", |frame| match frame {
        ServerFrame::GameSnapshot { seats } => Some(seats),
        _ => None,
    });
    let there = there.await;
    assert_eq!(there.len(), 1);
    assert_eq!(there[0].score.as_ref().unwrap().as_str(), "4 of 6 tries");

    // Said again it's no news, and taken back it's gone.
    t.c.says(&t.bob, t.game, Some("4 of 6 tries")).await;
    not_told(&mut tablets, "the same again").await;
    t.c.says(&t.bob, t.game, None).await;
    assert_eq!(told_score(&mut tablets).await, (bob, None));
    not_told(&mut carols, "carol isn't in this workspace").await;
    not_told(&mut t.alices, "an app that doesn't show it").await;

    // It goes with the seat.
    t.c.says(&t.bob, t.game, Some("5 of 6 tries")).await;
    t.c.get_up(&t.bob).await;
    let again = t.c.play(&t.bob, general, t.game).await;
    assert_eq!(again.score, None);
}

#[sqlx::test(migrations = "./migrations")]
async fn only_the_device_that_plays_says_how_it_goes_and_only_in_a_few_words(pool: PgPool) {
    let t = Table::new(pool).await;
    let bob = t.c.s.bob;
    let nobody = t.c.says(&t.bob, t.game, Some("1")).await;
    assert_eq!(nobody.status(), StatusCode::NOT_FOUND, "he has no seat");
    t.c.play(&t.bob, t.general, t.game).await;
    let says = async |token: &str, game: GameId, score: &str| {
        t.c.says(token, game, Some(score)).await.status()
    };
    assert_eq!(says(&t.bob, t.game, "4 of 6").await, StatusCode::NO_CONTENT);

    let phone = t.c.login("bob").await;
    assert_eq!(says(&phone, t.game, "9").await, StatusCode::NOT_FOUND);
    assert_eq!(says(&t.alice, t.game, "9").await, StatusCode::NOT_FOUND);
    let lantern = t.c.game("Lantern").await;
    assert_eq!(says(&t.bob, lantern, "9").await, StatusCode::NOT_FOUND);
    for odd in ["", "4\n6", "4\u{202e}6", &"4".repeat(41)] {
        assert_eq!(says(&t.bob, t.game, odd).await, StatusCode::BAD_REQUEST);
    }
    assert_eq!(t.c.stands(bob).as_deref(), Some("4 of 6"));

    // His phone plays from here on: what the other device's game said isn't this one's.
    let (_phones, _) = t.c.connect(&phone).await;
    t.c.play(&phone, t.general, t.game).await;
    assert_eq!(t.c.stands(bob), None);
    assert_eq!(says(&t.bob, t.game, "9").await, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn what_the_word_filter_stops_leaves_nothing_on_the_seat(pool: PgPool) {
    let t = Table::new(pool).await;
    let path = format!("/v1/workspaces/{}/word-filter", t.c.s.ws_a);
    let word = json!({ "pattern": "rude", "action": "hold" });
    let r = t.c.ask(&t.alice, Method::POST, &path, &word).await;
    assert!(r.status().is_success(), "{}", r.status());
    t.c.play(&t.bob, t.general, t.game).await;
    t.c.says(&t.bob, t.game, Some("4 of 6")).await;
    let r = t.c.says(&t.bob, t.game, Some("rude words")).await;
    assert_eq!(error_code(r).await, "filtered");
    assert_eq!(t.c.stands(t.c.s.bob), None);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_game_says_how_it_goes_only_so_often(pool: PgPool) {
    let config = Config {
        game_scores_per_user: (2, Duration::from_secs(60)),
        ..Config::default()
    };
    let t = Table::with(pool, config).await;
    t.c.play(&t.bob, t.general, t.game).await;
    for score in ["1", "2"] {
        let r = t.c.says(&t.bob, t.game, Some(score)).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }
    let r = t.c.says(&t.bob, t.game, Some("3")).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(t.c.stands(t.c.s.bob).as_deref(), Some("2"));
}

// ---- one seat each -------------------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn sitting_down_elsewhere_moves_you(pool: PgPool) {
    let mut t = Table::new(pool).await;
    let (bob, general) = (t.c.s.bob, t.general);
    let lantern = t.c.game("Lantern").await;
    let arcade = insert_channel(&t.c.pool, t.c.s.ws_a, "arcade", "public").await;
    t.c.srv
        .state()
        .access_grew(&[t.c.s.alice, bob], &[arcade], Instant::now());
    t.alice_gained_one().await;
    t.bob_plays_in(general).await;

    let first = t.c.play(&t.bob, general, t.game).await;
    let again = t.c.play(&t.bob, general, t.game).await;
    assert_eq!(first, again);
    not_told(&mut t.alices, "the same seat again is no news").await;

    let other = t.c.play(&t.bob, general, lantern).await;
    assert!(other.since > first.since, "he sat down anew");
    let instead = sat(bob, general, "Lantern");
    assert_eq!(told(&mut t.alices).await, instead, "in its place");

    t.c.play(&t.bob, arcade, lantern).await;
    assert_eq!(told(&mut t.alices).await, Told::Left(bob, general));
    assert_eq!(told(&mut t.alices).await, sat(bob, arcade, "Lantern"));
    assert_eq!(t.c.players(general), []);
}

#[sqlx::test(migrations = "./migrations")]
async fn only_the_device_that_holds_the_seat_gives_it_up(pool: PgPool) {
    let mut t = Table::new(pool).await;
    let (bob, general) = (t.c.s.bob, t.general);
    let phone = t.c.login("bob").await;
    let (_phones, _) = t.c.connect(&phone).await;
    t.bob_plays_in(general).await;

    t.c.get_up(&phone).await;
    not_told(&mut t.alices, "his phone doesn't play").await;
    assert_eq!(t.c.players(general), [bob]);

    // On from the phone, and then the computer has nothing to give up.
    t.c.play(&phone, general, t.game).await;
    t.c.get_up(&t.bob).await;
    not_told(&mut t.alices, "he plays on the phone now").await;
    t.c.get_up(&phone).await;
    t.bob_got_up(general, "from the phone").await;
}

/// Play hangs, the app gives up on it and says he got up, and only then does it come through.
#[sqlx::test(migrations = "./migrations")]
async fn a_sit_that_comes_through_after_its_leave_is_refused(pool: PgPool) {
    let mut t = Table::new(pool).await;
    let general = t.general;
    let sitting = t.c.try_play(&t.bob, general, t.game);
    let (late, ()) =
        t.c.overtaken(t.c.hold_the_games().await, sitting, t.c.get_up(&t.bob))
            .await;
    assert_eq!(late.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(late).await, "invalid_request");
    assert_eq!(t.c.players(general), []);

    // Also when nobody waits for its answer any more.
    let held = t.c.hold_the_games().await;
    let sitting = t.c.try_play(&t.bob, general, t.game);
    let gave_up = tokio::time::timeout(Duration::from_secs(1), sitting).await;
    assert!(gave_up.is_err(), "it should have had to wait");
    t.c.get_up(&t.bob).await;
    held.commit().await.unwrap();
    not_told(&mut t.alices, "he got up before he sat").await;
    assert_eq!(t.c.players(general), []);

    t.bob_plays_in(general).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_leave_on_another_device_doesnt_refuse_a_sit(pool: PgPool) {
    let t = Table::new(pool).await;
    let phone = t.c.login("bob").await;
    let (_phones, _) = t.c.connect(&phone).await;
    let sitting = t.c.try_play(&t.bob, t.general, t.game);
    let (r, ()) =
        t.c.overtaken(t.c.hold_the_games().await, sitting, t.c.get_up(&phone))
            .await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(t.c.players(t.general), [t.c.s.bob]);
}

/// Both wait, and which of them goes on first is up to the database.
#[sqlx::test(migrations = "./migrations")]
async fn of_two_sits_that_cross_the_later_one_asked_for_stays(pool: PgPool) {
    let config = Config {
        game_seats_per_user: (100, Duration::from_secs(60)),
        ..Config::default()
    };
    let t = Table::with(pool, config).await;
    let (general, bob) = (t.general, t.c.s.bob);
    let arcade = insert_channel(&t.c.pool, t.c.s.ws_a, "arcade", "public").await;
    for table in ["games", "sessions"] {
        for _ in 0..6 {
            let first = t.c.try_play(&t.bob, general, t.game);
            let second = t.c.try_play(&t.bob, arcade, t.game);
            let held = t.c.hold_table(table).await;
            let (_, r) = t.c.one_behind_the_other(held, first, second).await;
            assert_eq!(r.status(), StatusCode::OK, "{table}");
            assert_eq!(t.c.players(arcade), [bob], "{table}");
            assert_eq!(t.c.players(general), [], "{table}");
        }
    }
}

#[test]
fn a_channel_holds_only_so_many() {
    let hub = Hub::new(MAX_GAME_SEATS * 2);
    let (full, other) = (ChannelId::new(), ChannelId::new());
    let game = |n: u128| SeatGameDto {
        id: GameId::from_uuid(Uuid::from_u128(n)),
        name: GameLabel::parse("2048").unwrap(),
        kind: GameKind::Web,
        places: None,
    };
    let mut open = Vec::new();
    let mut sits = || {
        let (user, session) = (UserId::new(), SessionId::new());
        let (tx, rx) = tokio::sync::mpsc::channel(MAX_GAME_SEATS * 2);
        open.push(rx);
        hub.register(shows_games(&hub, user, session, vec![full, other], tx));
        (user, session)
    };
    let sit = |(user, session), channel, n| {
        hub.sit_at_game(user, session, channel, game(n), hub.game_turn())
    };
    let first = sits();
    assert!(sit(first, full, 1).is_ok());
    for _ in 1..MAX_GAME_SEATS {
        assert!(sit(sits(), full, 1).is_ok());
    }
    let late = sits();
    assert_eq!(sit(late, full, 1), Err(GameSeatRefused::Full));
    assert!(sit(late, other, 1).is_ok());
    assert_eq!(sit(late, full, 1), Err(GameSeatRefused::Full));
    let there = hub.players_in(other);
    assert_eq!(there, [late.0], "the seat they had is theirs still");
    let changed = sit(first, full, 2);
    assert!(changed.is_ok(), "who sits there may take another game");
}

/// Whichever of them comes through first, the later one asked for decides.
#[test]
fn requests_that_pass_each_other_count_in_the_order_they_were_made() {
    let hub = Hub::new(16);
    let (user, laptop, phone) = (UserId::new(), SessionId::new(), SessionId::new());
    let (here, there) = (ChannelId::new(), ChannelId::new());
    let game = SeatGameDto {
        id: GameId::from_uuid(Uuid::from_u128(1)),
        name: GameLabel::parse("2048").unwrap(),
        kind: GameKind::Web,
        places: None,
    };
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let mut conns = Vec::new();
    for device in [laptop, phone] {
        let conn = shows_games(&hub, user, device, vec![here, there], tx.clone());
        conns.push(conn.conn);
        hub.register(conn);
    }
    let sit = |device, channel, turn| hub.sit_at_game(user, device, channel, game.clone(), turn);
    let turns: Vec<u64> = (0..10).map(|_| hub.game_turn()).collect();
    let overtaken = Err(GameSeatRefused::Overtaken);

    assert!(sit(laptop, there, turns[2]).is_ok());
    assert_eq!(
        sit(phone, here, turns[1]),
        overtaken,
        "a later one got a seat"
    );
    hub.leave_game(user, laptop, turns[0]);
    assert_eq!(hub.players_in(there), [user], "he got up before he sat");
    hub.leave_game(user, phone, turns[6]);
    assert_eq!(hub.players_in(there), [user], "the laptop holds it");

    // Nothing to end, and still it counts for the one on its way.
    hub.leave_game(user, laptop, turns[3]);
    hub.leave_game(user, laptop, turns[5]);
    assert_eq!(sit(laptop, here, turns[4]), overtaken, "it got up since");
    assert_eq!(sit(phone, here, turns[4]), overtaken, "and so did this one");
    assert!(sit(laptop, here, turns[7]).is_ok());
    assert_eq!(
        sit(laptop, here, turns[6]),
        overtaken,
        "the same seat, asked before"
    );

    // A device that is gone leaves nothing behind to count, but the seat it holds does.
    hub.leave_game(user, phone, turns[9]);
    for conn in conns {
        hub.unregister(conn);
    }
    hub.register(shows_games(&hub, user, phone, vec![here, there], tx));
    assert_eq!(sit(phone, there, turns[4]), overtaken);
    assert!(sit(phone, there, turns[8]).is_ok());
}

/// It was let in just before it was signed out, and its connection isn't closed yet.
#[test]
fn a_device_that_was_just_signed_out_doesnt_sit_down() {
    let hub = Hub::new(4);
    let (user, session, channel) = (UserId::new(), SessionId::new(), ChannelId::new());
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    hub.register(shows_games(&hub, user, session, vec![channel], tx));
    hub.revoke_session(session);
    let game = SeatGameDto {
        id: GameId::from_uuid(Uuid::from_u128(1)),
        name: GameLabel::parse("2048").unwrap(),
        kind: GameKind::Web,
        places: None,
    };
    let refused = hub.sit_at_game(user, session, channel, game, hub.game_turn());
    assert_eq!(refused, Err(GameSeatRefused::NotConnected));
}

fn shows_games(
    hub: &Hub,
    user: UserId,
    session: SessionId,
    channels: Vec<ChannelId>,
    tx: tokio::sync::mpsc::Sender<yapp_server::hub::EncodedFrame>,
) -> Registration {
    Registration {
        conn: hub.next_conn_id(),
        user,
        session,
        channels,
        channels_as_of: Instant::now(),
        tx,
        kill: KillSwitch::new(),
        chosen: yapp_domain::Presence::Online.into(),
        presence_rev: 0,
        blocks: Default::default(),
        wants_presence: false,
        wants_voice: false,
        wants_typing: false,
        wants_directory: false,
        wants_calls: false,
        wants_threads: false,
        wants_thread_follows: false,
        wants_forums: false,
        wants_moderation: false,
        wants_reminders: false,
        wants_account: false,
        wants_profile_extras: false,
        wants_dm_requests: false,
        wants_voice_pings: false,
        wants_friends: false,
        wants_direct_calls: false,
        wants_inbox: false,
        wants_voice_host: false,
        wants_soundboard: false,
        wants_thrown: false,
        wants_terminals: false,
        wants_company: false,
        wants_asides: false,
        wants_passkeys: false,
        wants_events: false,
        wants_panels: false,
        wants_later: false,
        wants_games_together: true,
        wants_games_score: false,
        wants_live_lines: false,
    }
}

// ---- who may -------------------------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn whoever_may_not_write_there_doesnt_play_there(pool: PgPool) {
    let mut t = Table::new(pool).await;
    let (ws, general, bob) = (t.c.s.ws_a, t.general, t.c.s.bob);
    let not_found = StatusCode::NOT_FOUND;
    let bad = StatusCode::BAD_REQUEST;

    t.bob_is_refused(t.c.s.b_general, not_found, "not_found")
        .await;
    let r =
        t.c.try_play(&t.bob, general, GameId::from_uuid(Uuid::now_v7()))
            .await;
    assert_eq!(r.status(), not_found, "a game the server doesn't have");

    let forum = json!({ "name": "ideas", "kind": "public", "medium": "forum" });
    let path = format!("/v1/workspaces/{ws}/channels");
    let r = t.c.ask(&t.alice, Method::POST, &path, &forum).await;
    let made: Value = r.json().await.unwrap();
    let forum = serde_json::from_value(made["channel"]["id"].clone()).unwrap();
    t.alice_gained_one().await;
    t.bob_is_refused(forum, bad, "invalid_request").await;

    // Written past the server: only admins write here.
    let limit = "UPDATE channels SET limited = $2 WHERE id = $1";
    let set = async |uses: &[&str]| {
        let q = sqlx::query(limit).bind(general.as_uuid()).bind(uses);
        q.execute(&t.c.pool).await.unwrap();
    };
    set(&["post"]).await;
    t.bob_is_refused(general, StatusCode::FORBIDDEN, "forbidden")
        .await;
    set(&[]).await;

    let bot =
        t.c.bot_app(&t.alice, "com.example.player", &["messages:write"], "")
            .await;
    let r = t.c.try_play(&bot.token, general, t.game).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "a bot has no seat");

    let body = json!({ "channel_id": general, "game_id": t.game });
    let old_app = t.c.put_json(&t.bob, "/v1/games/seat", &body).await;
    assert_eq!(error_code(old_app).await, "unknown_endpoint");
    let old_app = t.c.delete(&t.bob, "/v1/games/seat").await;
    assert_eq!(error_code(old_app).await, "unknown_endpoint");
    not_told(&mut t.alices, "nobody sat down").await;
    assert_eq!(t.c.players(general), [], "{bob}");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_seat_needs_a_connection_that_shows_who_plays(pool: PgPool) {
    let t = Table::new(pool).await;
    let refused = async |token: &str, why: &str| {
        let r = t.c.try_play(token, t.general, t.game).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{why}");
        assert_eq!(error_code(r).await, "invalid_request", "{why}");
    };
    let phone = t.c.login("bob").await;
    refused(&phone, "not connected, though another device of his is").await;
    let _old = t.c.gateway_with(&phone, &["resume.v1"]).await;
    refused(&phone, "it couldn't show who else plays").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn sitting_down_is_limited_and_getting_up_isnt(pool: PgPool) {
    let config = Config {
        game_seats_per_user: (2, Duration::from_secs(60)),
        ..Config::default()
    };
    let t = Table::with(pool, config).await;
    t.c.play(&t.bob, t.general, t.game).await;
    t.c.get_up(&t.bob).await;
    t.c.play(&t.bob, t.general, t.game).await;
    let r = t.c.try_play(&t.bob, t.general, t.game).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    let said: ErrorBody = r.json().await.unwrap();
    assert_eq!(said.error.limit, Some(RateLimitKind::Games));
    for _ in 0..5 {
        t.c.get_up(&t.bob).await;
    }
    assert_eq!(t.c.players(t.general), []);
    t.c.play(&t.alice, t.general, t.game).await;
}

// ---- the end of a seat ---------------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn a_dropped_connection_keeps_the_seat_for_a_moment(pool: PgPool) {
    let config = Config {
        game_seat_grace: Duration::from_millis(900),
        ..Config::default()
    };
    let mut t = Table::with(pool, config).await;
    let (bob, general) = (t.c.s.bob, t.general);
    t.bob_plays_in(general).await;

    let (again, _) = {
        drop(std::mem::replace(&mut t.bobs, t.c.gateway(&t.alice).await));
        not_told(&mut t.alices, "a blip isn't leaving").await;
        t.c.connect(&t.bob).await
    };
    tokio::time::sleep(Duration::from_millis(1100)).await;
    not_told(
        &mut t.alices,
        "back in time, and the old timer does nothing",
    )
    .await;
    assert_eq!(t.c.players(general), [bob]);

    // Back with an app that doesn't show who plays isn't back.
    drop(again);
    let _old = t.c.gateway(&t.bob).await;
    t.bob_got_up(general, "gone for too long").await;
    let (_back, seats) = t.c.connect(&t.bob).await;
    assert_eq!(seats, [], "and he's told so when he's back");
}

#[sqlx::test(migrations = "./migrations")]
async fn signing_out_ends_the_seat_at_once(pool: PgPool) {
    let mut t = Table::new(pool).await;
    t.bob_plays_in(t.general).await;
    let r =
        t.c.ask(&t.bob, Method::DELETE, "/v1/sessions/current", &Value::Null);
    assert!(r.await.status().is_success());
    t.bob_got_up(t.general, "signed out").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_session_that_runs_out_ends_its_seat_at_once(pool: PgPool) {
    let mut t = Table::new(pool).await;
    let (bob, general) = (t.c.s.bob, t.general);
    for connected in [true, false] {
        let phone = t.c.login("bob").await;
        t.c.behind_its_back(
            "UPDATE sessions SET expires_at = now() + interval '1500 ms' \
             WHERE id = (SELECT max(id::text)::uuid FROM sessions)",
        )
        .await;
        let (phones, _) = t.c.connect(&phone).await;
        t.c.play(&phone, general, t.game).await;
        assert_eq!(told(&mut t.alices).await, sat(bob, general, "2048"));
        let phones = connected.then_some(phones);
        t.bob_got_up(general, "signed in for no longer").await;
        drop(phones);
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_device_that_came_back_can_get_up(pool: PgPool) {
    let mut t = Table::new(pool).await;
    let (bob, general) = (t.c.s.bob, t.general);
    t.bob_plays_in(general).await;
    drop(std::mem::replace(&mut t.bobs, t.c.gateway(&t.alice).await));
    not_told(&mut t.alices, "a blip isn't leaving").await;
    let (_back, seats) = t.c.connect(&t.bob).await;
    assert_eq!(seats, [(bob, general)], "he sits there still");
    t.c.get_up(&t.bob).await;
    t.bob_got_up(general, "he closed the game meanwhile").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_may_no_longer_write_there_gets_up_at_once(pool: PgPool) {
    let mut t = Table::new(pool).await;
    let (ws, general, bob) = (t.c.s.ws_a, t.general, t.c.s.bob);
    let done = StatusCode::NO_CONTENT;

    t.bob_plays_in(general).await;
    assert_eq!(t.c.time_out(&t.alice, ws, bob, 60).await, done);
    t.bob_got_up(general, "timed out").await;
    t.bob_is_refused(general, StatusCode::FORBIDDEN, "timed_out")
        .await;
    assert_eq!(t.c.lift_timeout(&t.alice, ws, bob).await, done);

    // Whoever joined in the hour before a lockdown only reads, as bob did just now.
    t.bob_plays_in(general).await;
    assert_eq!(t.c.lock_down(&t.alice, ws).await.status(), done);
    t.bob_got_up(general, "locked down").await;
    t.bob_is_refused(general, StatusCode::FORBIDDEN, "forbidden")
        .await;
    assert!(t.c.lift_lockdown(&t.alice, ws).await.status().is_success());

    // Only admins write there from now on; bob still reads it.
    t.bob_plays_in(general).await;
    let version = "SELECT access_version FROM channels WHERE id = $1";
    let version = sqlx::query_scalar::<_, i32>(version).bind(general.as_uuid());
    let from = version.fetch_one(&t.c.pool).await.unwrap();
    let only =
        json!({ "from": from, "everyone": true, "limits": [{ "what": "post", "roles": [] }] });
    let path = format!("/v1/channels/{general}/access");
    let r = t.c.ask(&t.alice, Method::PUT, &path, &only).await;
    assert_eq!(r.status(), StatusCode::OK, "{}", r.text().await.unwrap());
    t.bob_got_up(general, "only admins write there").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_call_is_held_first_and_also_when_the_games_cant_be_read(pool: PgPool) {
    let t = Table::new(pool).await;
    let (ws, general, bob) = (t.c.s.ws_a, t.general, t.c.s.bob);
    let room = t.c.room(&t.alice, ws, "lounge", "public").await;
    let phone = t.c.login("bob").await;
    let shows = [APP, &["voice.v1", "voice.host.v1"]].concat();
    let mut phones = t.c.gateway_with(&phone, &shows).await;
    t.c.sit(&phone, room).await;
    t.c.play(&phone, general, t.game).await;
    assert_eq!(told(&mut phones).await, Told::Everyone(vec![]));
    assert_eq!(told(&mut phones).await, sat(bob, general, "2048"));

    t.c.behind_its_back("ALTER TABLE workspaces RENAME COLUMN games TO elsewhere")
        .await;
    let done = t.c.time_out(&t.alice, ws, bob, 60).await;
    assert_eq!(done, StatusCode::NO_CONTENT);
    let mut order = async || {
        next_matching(&mut phones, "he's held back", |f| match f {
            ServerFrame::VoiceRights { sources, .. } => Some(("call", sources.is_empty())),
            ServerFrame::GameLeft { .. } => Some(("game", true)),
            _ => None,
        })
        .await
    };
    assert_eq!(order().await, ("call", true));
    assert_eq!(order().await, ("game", true), "failing closed");
}

/// Whoever may not be known by their number at a game's program any more gets up, also if they
/// said once more meanwhile that they sit there. At any other game they stay.
#[sqlx::test(migrations = "./migrations")]
async fn getting_up_from_a_game_is_from_that_game_whichever_request_it_was(pool: PgPool) {
    let t = Table::new(pool).await;
    let hub = &t.c.srv.state().hub;
    let game = SeatGameDto {
        id: t.game,
        name: GameLabel::parse("2048").unwrap(),
        kind: GameKind::Web,
        places: None,
    };
    let (user, session) = (UserId::new(), SessionId::new());
    let (tx, _rx) = tokio::sync::mpsc::channel(200);
    hub.register(shows_games(hub, user, session, vec![t.general], tx));
    let sits = || {
        let turn = hub.game_turn();
        hub.sit_at_game(user, session, t.general, game.clone(), turn)
            .unwrap();
    };
    sits();
    let seat = hub.at_games(&[user]).pop().unwrap();
    sits();
    hub.end_held_games(&[seat]);
    assert_eq!(
        hub.at_games(&[user]).len(),
        1,
        "that one is asked about anew"
    );
    hub.get_up_from(user, seat.channel, GameId::new());
    hub.get_up_from(user, ChannelId::new(), seat.game);
    hub.get_up_from(UserId::new(), seat.channel, seat.game);
    assert_eq!(hub.at_games(&[user]).len(), 1, "another one's");
    hub.get_up_from(user, seat.channel, seat.game);
    assert!(hub.at_games(&[user]).is_empty());
}

/// Everyone in a community may sit when it's locked down.
#[sqlx::test(migrations = "./migrations")]
async fn looking_again_at_many_asks_the_database_as_often_as_at_one(pool: PgPool) {
    let t = Table::new(pool).await;
    let hub = &t.c.srv.state().hub;
    let game = SeatGameDto {
        id: t.game,
        name: GameLabel::parse("2048").unwrap(),
        kind: GameKind::Web,
        places: None,
    };
    let mut people = Vec::new();
    let mut open = Vec::new();
    for n in 0..50 {
        let user = insert_user(&t.c.pool, &format!("player{n}"), "").await;
        add_member(&t.c.pool, t.c.s.ws_a, user, "member").await;
        let session = SessionId::new();
        let (tx, rx) = tokio::sync::mpsc::channel(200);
        open.push(rx);
        hub.register(shows_games(hub, user, session, vec![t.general], tx));
        hub.sit_at_game(user, session, t.general, game.clone(), hub.game_turn())
            .unwrap();
        people.push(user);
    }
    let asked = async |users: &[UserId]| {
        let kept = Kept::default();
        let _guard = tracing::subscriber::set_default(kept.subscriber());
        // What logs a query is known from here on, and to this thread: found first by another
        // test's, it would stay silent.
        t.c.behind_its_back("SELECT 1").await;
        tracing::callsite::rebuild_interest_cache();
        let looking = t.c.srv.state().recheck_seats(users);
        looking.instrument(tracing::info_span!("looking")).await;
        let log = kept.said();
        let queries = log.lines().filter(|l| l.contains("looking"));
        queries.filter(|l| l.contains("sqlx::query")).count()
    };
    let one = asked(&people[..1]).await;
    assert!(one > 0, "it hears the database");
    assert_eq!(asked(&people).await, one);
    assert_eq!(t.c.players(t.general).len(), 50);
}

/// Something changed and nobody looked again: a look that failed, or a change the server
/// wasn't told of.
#[sqlx::test(migrations = "./migrations")]
async fn a_look_that_was_missed_is_made_up_for(pool: PgPool) {
    let config = Config {
        voice_recheck: Duration::from_millis(200),
        ..Config::default()
    };
    let mut t = Table::with(pool, config).await;
    let general = t.general;
    t.bob_plays_in(general).await;
    t.c.behind_its_back("INSERT INTO workspace_lockdowns (workspace_id) SELECT id FROM workspaces")
        .await;
    t.bob_got_up(general, "locked down").await;
    t.c.behind_its_back("DELETE FROM workspace_lockdowns").await;

    // A look that fails here changes nothing: the next one is soon.
    t.bob_plays_in(general).await;
    t.c.behind_its_back("ALTER TABLE workspaces RENAME COLUMN games TO elsewhere")
        .await;
    not_told(&mut t.alices, "it couldn't be read").await;
    t.c.behind_its_back("ALTER TABLE workspaces RENAME COLUMN elsewhere TO games")
        .await;
    not_told(&mut t.alices, "and nothing had changed").await;

    // Taken off the server's list from the command line.
    t.c.behind_its_back("DELETE FROM games").await;
    t.bob_got_up(general, "the game is gone").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_loses_the_channel_gets_up_at_once(pool: PgPool) {
    let mut t = Table::new(pool).await;
    let (general, private, bob) = (t.general, t.c.s.a_private, t.c.s.bob);

    add_channel_member(&t.c.pool, private, bob).await;
    t.c.srv
        .state()
        .access_grew(&[bob], &[private], Instant::now());
    t.bob_plays_in(private).await;
    let path = format!("/v1/channels/{private}/members/{bob}");
    let r = t.c.ask(&t.alice, Method::DELETE, &path, &Value::Null).await;
    assert!(r.status().is_success(), "{}", r.status());
    t.bob_got_up(private, "taken out of the channel").await;

    (t.bobs, _) = t.c.connect(&t.bob).await;
    t.bob_plays_in(general).await;
    let path = format!("/v1/channels/{general}/bans/{bob}");
    let kept_out = json!({ "minutes": 60, "reason": "" });
    let r = t.c.ask(&t.alice, Method::PUT, &path, &kept_out).await;
    assert!(r.status().is_success(), "{}", r.status());
    t.bob_got_up(general, "kept out").await;
    let r = t.c.ask(&t.alice, Method::DELETE, &path, &Value::Null).await;
    assert!(r.status().is_success(), "{}", r.status());

    (t.bobs, _) = t.c.connect(&t.bob).await;
    t.bob_plays_in(general).await;
    t.c.drop_member(&t.alice, bob).await;
    t.bob_got_up(general, "removed from the community").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_room_that_ends_takes_its_games_with_it(pool: PgPool) {
    let mut t = Table::new(pool).await;
    let path = format!("/v1/workspaces/{}/rooms", t.c.s.ws_a);
    let everyones = json!({ "private": false });
    let r = t.c.ask(&t.alice, Method::POST, &path, &everyones).await;
    let made: Value = r.json().await.unwrap();
    let room: ChannelId = serde_json::from_value(made["channel"]["id"].clone()).unwrap();
    t.alice_gained_one().await;
    t.bob_plays_in(room).await;
    let path = format!("/v1/rooms/{room}");
    let r = t.c.ask(&t.alice, Method::DELETE, &path, &Value::Null).await;
    assert!(r.status().is_success(), "{}", r.status());
    t.bob_got_up(room, "the room is gone").await;
}

/// The check before the seat is passed, and what it said stops being so before he sits: the
/// recheck that follows the change finds no seat to end.
#[sqlx::test(migrations = "./migrations")]
async fn someone_stopped_while_sitting_down_doesnt_sit(pool: PgPool) {
    let t = Table::new(pool).await;
    let (ws, general, bob) = (t.c.s.ws_a, t.general, t.c.s.bob);
    let timing_out = async {
        let r = t.c.time_out(&t.alice, ws, bob, 60).await;
        assert_eq!(r, StatusCode::NO_CONTENT);
    };
    let sitting = t.c.try_play(&t.bob, general, t.game);
    let (r, ()) =
        t.c.overtaken(t.c.hold_the_games().await, sitting, timing_out)
            .await;
    assert_eq!(error_code(r).await, "timed_out");
    assert_eq!(t.c.players(general), []);
    t.c.lift_timeout(&t.alice, ws, bob).await;

    let turning_off = async {
        let r = t.c.games_on(&t.alice, ws, false).await;
        assert_eq!(r.status(), StatusCode::OK);
    };
    let sitting = t.c.try_play(&t.bob, general, t.game);
    let (r, ()) =
        t.c.overtaken(t.c.hold_the_games().await, sitting, turning_off)
            .await;
    assert_eq!(error_code(r).await, "forbidden");
    assert_eq!(t.c.players(general), []);
    t.c.games_on(&t.alice, ws, true).await;

    let removing = t.c.drop_member(&t.alice, bob);
    let sitting = t.c.try_play(&t.bob, general, t.game);
    let (r, ()) =
        t.c.overtaken(t.c.hold_the_games().await, sitting, removing)
            .await;
    assert!(r.status().is_client_error(), "{}", r.status());
    assert_eq!(t.c.players(general), []);
}

/// Whoever asked is gone between sitting down and the second look: it's done all the same.
#[sqlx::test(migrations = "./migrations")]
async fn a_request_given_up_on_doesnt_leave_a_seat_nobody_looked_at(pool: PgPool) {
    let t = Table::new(pool).await;
    let (general, bob) = (t.general, t.c.s.bob);
    let list = t.c.hold_the_games().await;
    let asking = t.c.try_play(&t.bob, general, t.game);
    let asking = tokio::time::timeout(Duration::from_secs(2), asking);
    let mut meanwhile = None;
    let (answer, ()) = tokio::join!(asking, async {
        t.c.someone_waits().await;
        // The first look is over; the second one waits for this.
        meanwhile = Some(t.c.hold_table("workspaces").await);
        list.commit().await.unwrap();
    });
    assert!(answer.is_err(), "it should have had to wait");
    assert_eq!(t.c.players(general), [bob], "he sat down");
    tokio::time::sleep(QUIET).await;
    let mut meanwhile = meanwhile.unwrap();
    sqlx::raw_sql("UPDATE workspaces SET games = false")
        .execute(&mut *meanwhile)
        .await
        .unwrap();
    meanwhile.commit().await.unwrap();
    let nobody = comes_true(async || t.c.players(general).is_empty()).await;
    assert!(nobody);
}

// ---- blocks --------------------------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn a_block_ends_playing_in_a_conversation_and_not_in_a_channel(pool: PgPool) {
    let mut t = Table::new(pool).await;
    let (alice, bob, general) = (t.c.s.alice, t.c.s.bob, t.general);
    t.c.play(&t.alice, general, t.game).await;
    assert_eq!(told(&mut t.alices).await, sat(alice, general, "2048"));
    t.bob_plays_in(general).await;
    t.c.block(&t.alice, bob).await;
    not_told(&mut t.alices, "in a channel, as in a call there").await;
    let path = format!("/v1/account/blocks/{bob}");
    let r = t.c.ask(&t.alice, Method::DELETE, &path, &Value::Null).await;
    assert!(r.status().is_success(), "{}", r.status());

    let pair = t.c.direct(&t.alice, bob).await;
    (t.alices, _) = t.c.connect(&t.alice).await;
    (t.bobs, _) = t.c.connect(&t.bob).await;
    t.c.play(&t.alice, pair, t.game).await;
    t.c.play(&t.bob, pair, t.game).await;
    let both = comes_true(async || t.c.players(pair).len() == 2).await;
    assert!(both);
    t.c.block(&t.bob, alice).await;
    assert_eq!(t.c.players(pair), []);
    t.bob_is_refused(pair, StatusCode::FORBIDDEN, "forbidden")
        .await;
    let r = t.c.try_play(&t.alice, pair, t.game).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
}

// ---- the community's switch ----------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn a_community_can_turn_it_off(pool: PgPool) {
    let mut t = Table::new(pool).await;
    let (ws, general, bob) = (t.c.s.ws_a, t.general, t.c.s.bob);
    let is_off = async || {
        let r = t.c.get(&t.bob, "/v1/workspaces").await;
        let list: ListWorkspacesResponse = r.json().await.unwrap();
        list.workspaces[0].games_off
    };
    assert!(!is_off().await, "on to begin with");
    let r = t.c.games_on(&t.bob, ws, false).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let carol = t.c.login("carol").await;
    let r = t.c.games_on(&carol, ws, false).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let path = format!("/v1/workspaces/{ws}/games");
    let old =
        t.c.put_json(&t.alice, &path, &json!({ "enabled": false }))
            .await;
    assert_eq!(error_code(old).await, "unknown_endpoint");
    assert!(!is_off().await);

    // Elsewhere nothing changes.
    let (mut carols, _) = t.c.connect(&carol).await;
    t.c.play(&carol, t.c.s.b_general, t.game).await;
    told(&mut carols).await;
    t.c.play(&t.bob, general, t.game).await;
    let r = t.c.games_on(&t.alice, ws, false).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert!(is_off().await);
    next_matching(&mut t.bobs, "directory.changed", |f| {
        matches!(f, ServerFrame::DirectoryChanged).then_some(())
    })
    .await;
    assert_eq!(told(&mut t.alices).await, sat(bob, general, "2048"));
    t.bob_got_up(general, "turned off").await;
    not_told(&mut carols, "another community's").await;
    let r = t.c.try_play(&t.bob, general, t.game).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let said: ErrorBody = r.json().await.unwrap();
    assert!(said.error.message.contains("turned off"), "{said:?}");

    t.c.games_on(&t.alice, ws, false).await;
    t.c.games_on(&t.alice, ws, true).await;
    t.bob_plays_in(general).await;
    let r =
        t.c.get(&t.alice, &format!("/v1/workspaces/{ws}/audit"))
            .await;
    let log: AuditLogResponse = r.json().await.unwrap();
    let actions: Vec<_> = log.entries.iter().map(|e| e.action).collect();
    let twice = [AuditAction::GamesEnabled, AuditAction::GamesDisabled];
    assert_eq!(actions, twice, "only what changed something");
}
