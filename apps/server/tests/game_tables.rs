//! Games' tables (`games.table.v1`, T131): what one player's page says reaches the others at
//! their table and nobody else, each limit just below and just above it, and everything that
//! ends somebody's place there. Real connections, several players at once.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
mod named;
mod programs;
#[path = "support/mod.rs"]
mod support;

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, PW, Ws, comes_true, error_code};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio_tungstenite::MaybeTlsStream;
use tokio_tungstenite::tungstenite::Message;
use tracing::Instrument;
use uuid::Uuid;
use yapp_domain::{ChannelId, GameId, GameLabel, GameTableId, UserId};
use yapp_protocol::game_seats::{GameSeatDto, GameSeatResponse};
use yapp_protocol::game_tables::{MOST_AT_A_TABLE, TableHello, TableHere, close as table_close};
use yapp_protocol::gateway::close;
use yapp_protocol::http::OpenDirectResponse;
use yapp_server::app::Config;
use yapp_server::auth::hash_password;
use yapp_server::games::tables::{Comes, Over, TableOf};
use yapp_server::testing::{add_channel_member, add_member, insert_channel, insert_user};
use yapp_web_game::link::talk::{LONGEST_NOW, LONGEST_SAY, MESSAGES_A_SECOND};

/// An app that sits at tables.
const APP: &[&str] = &[
    "resume.v1",
    "directory.v1",
    "games.together.v1",
    "games.table.v1",
    "games.program.v1",
];
/// Long enough for something that was sent to have come.
const QUIET: Duration = Duration::from_millis(300);
const T: Duration = Duration::from_secs(20);

/// A server with a game.
struct Evening {
    c: Ctx,
    game: GameId,
    general: ChannelId,
}

/// Somebody signed in on one device, whose app is connected.
struct Player {
    user: UserId,
    token: String,
    _gateway: Ws,
}

/// A connection to a table.
struct Table {
    ws: Ws,
    /// The lines that came and nobody asked for yet.
    lines: Vec<String>,
}

impl Evening {
    async fn new(pool: PgPool) -> Evening {
        Evening::with(pool, Config::default()).await
    }

    async fn with(pool: PgPool, config: Config) -> Evening {
        let c = Ctx::with_config(pool, config).await;
        let game = a_game(&c, "Pong").await;
        let general = c.s.a_general;
        Evening { c, game, general }
    }

    async fn player(&self, name: &str) -> Player {
        let token = self.c.login(name).await;
        let user = sqlx::query_scalar::<_, Uuid>("SELECT id FROM users WHERE username = $1")
            .bind(name)
            .fetch_one(&self.c.pool)
            .await
            .unwrap();
        Player {
            user: UserId::from_uuid(user),
            _gateway: self.c.gateway_with(&token, APP).await,
            token,
        }
    }

    /// Somebody new in the community.
    async fn newcomer(&self, name: &str) -> Player {
        let hash = hash_password(PW).unwrap();
        let user = insert_user(&self.c.pool, name, &hash).await;
        add_member(&self.c.pool, self.c.s.ws_a, user, "member").await;
        self.player(name).await
    }

    async fn try_sit(&self, who: &Player, channel: ChannelId, table: Option<Value>) -> Response {
        let mut body = json!({ "channel_id": channel, "game_id": self.game });
        if let Some(table) = table {
            body["table"] = table;
        }
        let url = self.c.url("/v1/games/seat");
        let asks = self.c.http.request(Method::PUT, url);
        let asks = asks.bearer_auth(&who.token);
        let asks = asks.header("Yapp-Features", APP.join(","));
        asks.json(&body).send().await.unwrap()
    }

    /// `who` sits down in `channel`: their seat, as everyone sees it.
    async fn sits(&self, who: &Player, channel: ChannelId) -> GameSeatDto {
        seat_in(self.try_sit(who, channel, None).await).await
    }

    /// Everything that comes to a connection `token` opens to `table`.
    async fn connect(&self, token: &str, table: GameTableId) -> Table {
        let url = format!("ws://{}/v1/games/table", self.c.srv.addr);
        let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        ws.send(hello(token, table)).await.unwrap();
        let lines = Vec::new();
        Table { ws, lines }
    }

    /// `who` sits down in #general and their page talks: the table, and their number.
    async fn plays(&self, who: &Player) -> (Table, u8) {
        self.plays_in(who, self.general).await
    }

    async fn plays_in(&self, who: &Player, channel: ChannelId) -> (Table, u8) {
        let table = self.sits(who, channel).await.table.unwrap();
        let mut table = self.connect(&who.token, table).await;
        let me = table.here().await.me;
        (table, me)
    }
}

async fn a_game(c: &Ctx, name: &str) -> GameId {
    let id = GameId::from_uuid(Uuid::now_v7());
    sqlx::query(
        "INSERT INTO games (id, name, maker, version, licence, kind, by_keyboard, package, \
             size, digest) VALUES ($1, $2, 'Ada', '1', 'MIT', 'web', true, $3, 1, $4)",
    )
    .bind(id.as_uuid())
    .bind(name)
    .bind(Uuid::now_v7())
    .bind("0f".repeat(32))
    .execute(&c.pool)
    .await
    .unwrap();
    id
}

async fn seat_in(r: Response) -> GameSeatDto {
    let status = r.status();
    let said = r.text().await.unwrap();
    assert_eq!(status, StatusCode::OK, "{said}");
    serde_json::from_str::<GameSeatResponse>(&said)
        .unwrap()
        .seat
}

fn hello(token: &str, table: GameTableId) -> Message {
    let hello = TableHello {
        protocol: 1,
        token: token.to_owned(),
        table,
        page: None,
    };
    Message::Text(hello.to_line().into())
}

fn say(to: &str, m: &str) -> String {
    format!(r#"{{"say":{{"to":{to},"m":{m}}}}}"#)
}

fn now(m: &str) -> String {
    format!(r#"{{"now":{{"m":{m}}}}}"#)
}

fn said(from: u8, m: &str) -> String {
    format!(r#"{{"say":{{"from":{{"seat":{from}}},"m":{m}}}}}"#)
}

/// A message of exactly `size` bytes.
fn long(size: usize) -> String {
    format!("\"{}\"", "x".repeat(size - 2))
}

const ALL: &str = "\"all\"";
const LEAD: &str = "\"lead\"";

impl Table {
    async fn sends(&mut self, line: String) {
        self.ws.send(Message::Text(line.into())).await.unwrap();
    }

    /// The next line within `within`, or the code it was closed with.
    async fn next(&mut self, within: Duration) -> Option<Result<String, Option<u16>>> {
        let deadline = tokio::time::Instant::now() + within;
        while self.lines.is_empty() {
            let next = tokio::time::timeout_at(deadline, self.ws.next()).await;
            match next.ok()? {
                Some(Ok(Message::Text(text))) => {
                    self.lines = text.split('\n').map(str::to_owned).collect();
                }
                Some(Ok(Message::Close(frame))) => return Some(Err(frame.map(|f| f.code.into()))),
                Some(Ok(_)) => {}
                Some(Err(_)) | None => return Some(Err(None)),
            }
        }
        Some(Ok(self.lines.remove(0)))
    }

    /// The next that isn't about who is here.
    async fn hears(&mut self) -> String {
        loop {
            let line = self.next(T).await.expect("nothing came");
            let line = line.expect("closed");
            if TableHere::read(&line).is_none() {
                return line;
            }
        }
    }

    async fn here(&mut self) -> TableHere {
        let line = self.next(T).await.expect("nothing came").expect("closed");
        TableHere::read(&line).unwrap_or_else(|| panic!("who is here, not {line}"))
    }

    /// Waits until those with `seats` are here, and nobody else.
    async fn sees(&mut self, seats: &[u8], why: &str) {
        let mut last = Vec::new();
        while last != seats {
            let Some(line) = self.next(T).await else {
                panic!("{why}: {last:?}, not {seats:?}");
            };
            let line = line.unwrap_or_else(|code| panic!("{why}: closed with {code:?}"));
            if let Some(here) = TableHere::read(&line) {
                last = here.people.iter().map(|p| p.seat).collect();
            }
        }
    }

    async fn hears_nothing(&mut self, why: &str) {
        let next = self.next(QUIET).await;
        assert_eq!(next, None, "{why}");
    }

    /// The code it's closed with. Nothing comes before that.
    async fn is_closed(&mut self, why: &str) -> Option<u16> {
        let end = self.next(T).await;
        let end = end.unwrap_or_else(|| panic!("{why}: still open"));
        end.expect_err(why)
    }

    /// The code it's closed with, whatever comes before that.
    async fn ends(&mut self, why: &str) -> Option<u16> {
        loop {
            let next = self.next(T).await;
            if let Err(code) = next.unwrap_or_else(|| panic!("{why}: still open")) {
                return code;
            }
        }
    }
}

// ---- what reaches whom -----------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn a_page_says_something_to_all_to_the_leader_or_to_one_seat(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob, cy) = (
        e.player("alice").await,
        e.player("bob").await,
        e.newcomer("cy").await,
    );
    let (mut alices, a) = e.plays(&alice).await;
    let (mut bobs, b) = e.plays(&bob).await;
    let (mut cys, c) = e.plays(&cy).await;
    assert_eq!((a, b, c), (1, 2, 3));
    alices.sees(&[1, 2, 3], "both came").await;
    bobs.sees(&[1, 2, 3], "cy came").await;

    // Everybody else, exactly as it was said.
    let move_ = r#"{"card":7,"x":0.30000000000000004,"x":"\u2028é"}"#;
    bobs.sends(say(ALL, move_)).await;
    assert_eq!(alices.hears().await, said(b, move_));
    assert_eq!(cys.hears().await, said(b, move_));
    // Whoever leads, and the leader too.
    cys.sends(say(LEAD, "1")).await;
    assert_eq!(alices.hears().await, said(c, "1"));
    alices.sends(say(LEAD, "2")).await;
    assert_eq!(alices.hears().await, said(a, "2"));
    // One seat.
    alices.sends(say(r#"{"seat":3}"#, "3")).await;
    assert_eq!(cys.hears().await, said(a, "3"));
    // Nobody there, and no program yet.
    alices.sends(say(r#"{"seat":9}"#, "4")).await;
    alices.sends(say(r#""program""#, "5")).await;
    for table in [&mut alices, &mut bobs, &mut cys] {
        table.hears_nothing("it was for somebody else").await;
    }
    // The leader goes, and the next one leads.
    drop(alices);
    cys.sees(&[2, 3], "alice went").await;
    cys.sends(say(LEAD, "6")).await;
    assert_eq!(bobs.hears().await, said(c, "6"));
}

#[sqlx::test(migrations = "./migrations")]
async fn the_app_is_told_who_is_who_and_everything_comes_in_order(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let (mut alices, a) = e.plays(&alice).await;
    let (mut bobs, b) = e.plays(&bob).await;
    let here = alices.here().await;
    assert_eq!((here.me, here.lead), (a, a));
    let who = |here: &TableHere| here.people.iter().map(|p| p.user_id).collect::<Vec<_>>();
    assert_eq!(who(&here), [alice.user, bob.user]);
    assert!(here.people.iter().all(|p| !p.name.is_empty()));
    for n in 0..50 {
        alices.sends(say(ALL, &n.to_string())).await;
    }
    for n in 0..50 {
        assert_eq!(bobs.hears().await, said(a, &n.to_string()));
    }
    // Of where somebody stands, whoever hears it hears the newest last, and never an older
    // one after a newer one.
    for n in 0..50 {
        bobs.sends(now(&n.to_string())).await;
    }
    let mut last = -1;
    while last != 49 {
        let line: Value = serde_json::from_str(&alices.hears().await).unwrap();
        assert_eq!(line["now"]["from"]["seat"], b);
        let next = line["now"]["m"].as_i64().unwrap();
        assert!(next > last, "{next} after {last}");
        last = next;
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_table_that_isnt_yours_gives_nothing(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob, carol) = (
        e.player("alice").await,
        e.player("bob").await,
        e.player("carol").await,
    );
    let (mut alices, _) = e.plays_in(&alice, e.c.s.a_private).await;
    let private = e.sits(&alice, e.c.s.a_private).await.table.unwrap();
    // Carol is in another community, and plays there.
    let (mut carols, _) = e.plays_in(&carol, e.c.s.b_general).await;
    let other = e.sits(&carol, e.c.s.b_general).await.table.unwrap();
    let bobs = e.sits(&bob, e.general).await.table.unwrap();
    assert!(private != other && other != bobs && bobs != private);
    let phone = e.c.login("alice").await;
    let tries = [
        (&bob.token, private, "a channel bob can't read"),
        (&bob.token, other, "a table in another community"),
        (&carol.token, private, "the other way round"),
        (&carol.token, bobs, "a seat somebody else holds"),
        (&bob.token, GameTableId::new(), "one that isn't there"),
        (&phone, private, "another device of the one who sits there"),
    ];
    for (token, table, why) in tries {
        let mut out = e.connect(token, table).await;
        let _ = out.ws.send(Message::Text(say(ALL, "1").into())).await;
        // The same for all of them: nothing says whether there is such a table.
        let code = out.is_closed(why).await;
        assert_eq!(code, Some(table_close::NOT_YOUR_SEAT), "{why}");
    }
    let mut nobody = e.connect("not-a-token", private).await;
    let code = nobody.is_closed("not signed in").await;
    assert_eq!(code, Some(close::AUTH_FAILED));
    alices.hears_nothing("nobody came").await;
    carols.hears_nothing("nobody came").await;
    // Nor is it said on sitting down.
    for table in [private, other, GameTableId::new()] {
        let this = json!({ "this": table });
        let r = e.try_sit(&bob, e.general, Some(this)).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        assert_eq!(error_code(r).await, "not_found");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_channel_can_have_several_tables_of_one_game(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob, cy, di) = (
        e.player("alice").await,
        e.player("bob").await,
        e.newcomer("cy").await,
        e.newcomer("di").await,
    );
    let (mut alices, _) = e.plays(&alice).await;
    let (mut bobs, _) = e.plays(&bob).await;
    alices
        .sees(&[1, 2], "they share one unless they say so")
        .await;
    let r = e.try_sit(&cy, e.general, Some(json!("new"))).await;
    let second = seat_in(r).await.table.unwrap();
    let mut cys = e.connect(&cy.token, second).await;
    assert_eq!(cys.here().await.people.len(), 1);
    let this = json!({ "this": second });
    let r = e.try_sit(&di, e.general, Some(this)).await;
    assert_eq!(seat_in(r).await.table, Some(second));
    let mut dis = e.connect(&di.token, second).await;
    cys.sees(&[1, 2], "di came").await;
    dis.here().await;
    dis.sends(say(ALL, "1")).await;
    assert_eq!(cys.hears().await, said(2, "1"));
    alices
        .hears_nothing("another table in the same channel")
        .await;
    bobs.hears_nothing("another table in the same channel")
        .await;
    // Said again without a word about tables, as an app does after each snapshot: they stay.
    assert_eq!(e.sits(&di, e.general).await.table, Some(second));
    // Over to the first one: out of the second at once.
    let first = e.sits(&alice, e.general).await.table.unwrap();
    let this = json!({ "this": first });
    let r = e.try_sit(&di, e.general, Some(this)).await;
    assert_eq!(seat_in(r).await.table, Some(first));
    let code = dis.ends("di is at another table").await;
    assert_eq!(code, Some(table_close::NOT_YOUR_SEAT));
    cys.sees(&[1], "di went").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_from_before_plays_as_it_did(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let (mut alices, _) = e.plays(&alice).await;
    let body = json!({ "channel_id": e.general, "game_id": e.game });
    let r = e.c.http.put(e.c.url("/v1/games/seat"));
    let r = r.bearer_auth(&bob.token);
    let r = r.header("Yapp-Features", "games.together.v1").json(&body);
    let seat = seat_in(r.send().await.unwrap()).await;
    assert_eq!(seat.table, None);
    alices.hears_nothing("bob's app knows no tables").await;
    // Updated, it asks again for the seat it has, and is at the table.
    let again = e.sits(&bob, e.general).await;
    assert_eq!(again.since, seat.since, "the same seat");
    let mut bobs = e.connect(&bob.token, again.table.unwrap()).await;
    bobs.sees(&[1, 2], "both").await;
}

// ---- what ends it ----------------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn whatever_ends_a_seat_ends_its_place_at_the_table(pool: PgPool) {
    let e = Evening::with(
        pool,
        Config {
            game_seats_per_user: (100, Duration::from_secs(60)),
            game_tables_per_user: (100, Duration::from_secs(60)),
            ..Config::default()
        },
    )
    .await;
    let alice = e.player("alice").await;
    let den = insert_channel(&e.c.pool, e.c.s.ws_a, "den", "private").await;
    add_channel_member(&e.c.pool, den, alice.user).await;
    let (mut alices, _) = e.plays_in(&alice, den).await;
    let ws = e.c.s.ws_a;
    let ends = [
        "got up",
        "signed out",
        "lost the channel",
        "timed out",
        "was removed",
        "was banned",
        "games were turned off",
    ];
    for (n, why) in ends.into_iter().enumerate() {
        let name = format!("p{n}");
        let bob = e.newcomer(&name).await;
        let who = bob.user;
        add_channel_member(&e.c.pool, den, who).await;
        // Joined past the server: a connection from now on reads it.
        let bob = Player {
            _gateway: e.c.gateway_with(&bob.token, APP).await,
            ..bob
        };
        let table = e.sits(&bob, den).await.table.unwrap();
        let mut bobs = e.connect(&bob.token, table).await;
        let b = bobs.here().await.me;
        alices.sees(&[1, b], why).await;
        let (by, method, path, body) = match why {
            "got up" => (&bob, Method::DELETE, "/v1/games/seat".into(), json!(null)),
            "signed out" => (
                &bob,
                Method::DELETE,
                "/v1/sessions/current".into(),
                json!(null),
            ),
            "lost the channel" => (
                &alice,
                Method::DELETE,
                format!("/v1/channels/{den}/members/{who}"),
                json!(null),
            ),
            "timed out" => (
                &alice,
                Method::PUT,
                format!("/v1/workspaces/{ws}/timeouts/{who}"),
                json!({ "minutes": 10 }),
            ),
            "was removed" => (
                &alice,
                Method::DELETE,
                format!("/v1/workspaces/{ws}/members/{who}"),
                json!(null),
            ),
            "was banned" => (
                &alice,
                Method::PUT,
                format!("/v1/workspaces/{ws}/bans/{who}"),
                json!({}),
            ),
            _ => (
                &alice,
                Method::PUT,
                format!("/v1/workspaces/{ws}/games"),
                json!({ "enabled": false }),
            ),
        };
        let asks = e.c.http.request(method, e.c.url(&path));
        let asks = asks.bearer_auth(&by.token);
        let asks = asks.header("Yapp-Features", APP.join(",")).json(&body);
        let r = asks.send().await.unwrap();
        assert!(r.status().is_success(), "{why}: {}", r.status());
        // The answer is there: nothing said from now on reaches them.
        if why != "games were turned off" {
            alices.sends(say(ALL, "\"after\"")).await;
        }
        let code = bobs.is_closed_after_who_is_here(why).await;
        assert_eq!(code, Some(table_close::NOT_YOUR_SEAT), "{why}");
        match why {
            "games were turned off" => {
                let code = alices.ends(why).await;
                assert_eq!(code, Some(table_close::NOT_YOUR_SEAT));
            }
            _ => alices.sees(&[1], why).await,
        }
        // Nor does anybody get back in with the place they had.
        let mut again = e.connect(&bob.token, table).await;
        let code = match why {
            "signed out" => close::AUTH_FAILED,
            _ => table_close::NOT_YOUR_SEAT,
        };
        assert_eq!(again.is_closed(why).await, Some(code), "{why}");
    }
    assert_eq!(e.c.srv.state().tables.count(), (0, 0));
}

impl Table {
    /// The code it's closed with. Nobody's word comes before that.
    async fn is_closed_after_who_is_here(&mut self, why: &str) -> Option<u16> {
        loop {
            let next = self.next(T).await;
            match next.unwrap_or_else(|| panic!("{why}: still open")) {
                Ok(line) => assert!(TableHere::read(&line).is_some(), "{why}: {line}"),
                Err(code) => return code,
            }
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_block_ends_a_table_for_two_and_not_one_in_a_channel(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let block = |on: bool| {
        let method = if on { Method::PUT } else { Method::DELETE };
        let path = e.c.url(&format!("/v1/account/blocks/{}", alice.user));
        let asks = e.c.http.request(method, path).bearer_auth(&bob.token);
        async { assert!(asks.send().await.unwrap().status().is_success()) }
    };
    let (mut alices, a) = e.plays(&alice).await;
    let (mut bobs, _) = e.plays(&bob).await;
    block(true).await;
    alices.sends(say(ALL, "1")).await;
    assert_eq!(bobs.hears().await, said(a, "1"), "as in a voice room");
    block(false).await;

    let body = json!({ "user_ids": [bob.user] });
    let r = e.c.post_json(&alice.token, "/v1/dms", &body).await;
    let two = r.json::<OpenDirectResponse>().await.unwrap().direct.id;
    let (mut alices, _) = e.plays_in(&alice, two).await;
    let (mut bobs, _) = e.plays_in(&bob, two).await;
    alices.sees(&[1, 2], "both").await;
    block(true).await;
    for table in [&mut alices, &mut bobs] {
        let code = table.ends("a block").await;
        assert_eq!(code, Some(table_close::NOT_YOUR_SEAT));
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn another_device_of_yours_takes_the_place_and_the_first_is_out(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let (mut alices, _) = e.plays(&alice).await;
    let (mut laptops, b) = e.plays(&bob).await;
    let phone = e.player("bob").await;
    let table = e.sits(&phone, e.general).await.table.unwrap();
    let code = laptops.ends("the phone has the seat").await;
    assert_eq!(code, Some(table_close::NOT_YOUR_SEAT));
    let mut phones = e.connect(&phone.token, table).await;
    assert_eq!(phones.here().await.me, b, "the same seat");
    // The laptop doesn't get back in with the place it had.
    let mut laptops = e.connect(&bob.token, table).await;
    let code = laptops.is_closed("the phone has it").await;
    assert_eq!(code, Some(table_close::NOT_YOUR_SEAT));
    alices.sends(say(ALL, "1")).await;
    assert_eq!(phones.hears().await, said(1, "1"));
    // A second connection of the phone's own takes the place of its first.
    let mut again = e.connect(&phone.token, table).await;
    assert_eq!(again.here().await.me, b);
    let code = phones.ends("a later one").await;
    assert_eq!(code, Some(table_close::REPLACED));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_line_that_drops_comes_back_to_the_same_seat(pool: PgPool) {
    let config = Config {
        game_seat_grace: Duration::from_millis(500),
        ..Config::default()
    };
    let e = Evening::with(pool, config).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let (mut alices, a) = e.plays(&alice).await;
    let (bobs, b) = e.plays(&bob).await;
    let table = e.sits(&alice, e.general).await.table.unwrap();
    alices.sees(&[a, b], "both").await;
    drop(bobs);
    alices.sees(&[a], "bob's line dropped").await;
    alices.sends(say(ALL, "\"while away\"")).await;
    let mut bobs = e.connect(&bob.token, table).await;
    assert_eq!(bobs.here().await.me, b, "his old seat");
    // What was said meanwhile isn't kept anywhere.
    bobs.hears_nothing("the table keeps nothing").await;
    // His whole app is gone for longer than a seat waits.
    let token = bob.token.clone();
    drop(bob);
    let code = bobs.ends("away for too long").await;
    assert_eq!(code, Some(table_close::NOT_YOUR_SEAT));
    let mut late = e.connect(&token, table).await;
    let code = late.is_closed("away for too long").await;
    assert_eq!(code, Some(table_close::NOT_YOUR_SEAT));
    // He sits down anew, as somebody new to the game.
    let bob = e.player("bob").await;
    let (_bobs, again) = e.plays(&bob).await;
    assert!(again > b, "{again}");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_session_that_runs_out_and_a_server_that_stops_end_it(pool: PgPool) {
    let e = Evening::new(pool.clone()).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let (mut alices, _) = e.plays(&alice).await;
    let ends = "UPDATE sessions SET expires_at = now() + interval '1 second' WHERE user_id = $1";
    let ends = sqlx::query(ends).bind(bob.user.as_uuid());
    let table = e.sits(&bob, e.general).await.table.unwrap();
    ends.execute(&e.c.pool).await.unwrap();
    let mut bobs = e.connect(&bob.token, table).await;
    let code = bobs.ends("his session ran out").await;
    assert_eq!(code, Some(close::SESSION_REVOKED));
    alices.sees(&[1], "bob is out").await;
    e.c.srv.state().shutdown.cancel();
    let code = alices.ends("the server stops").await;
    assert_eq!(code, Some(close::SERVER_RESTART));
}

// ---- limits ----------------------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn a_message_is_only_so_long_and_one_of_two_words(pool: PgPool) {
    let e = Evening::with(
        pool,
        Config {
            game_tables_per_user: (100, Duration::from_secs(60)),
            ..Config::default()
        },
    )
    .await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let (mut alices, _) = e.plays(&alice).await;
    let (mut bobs, b) = e.plays(&bob).await;
    let table = e.sits(&bob, e.general).await.table.unwrap();
    bobs.sends(say(ALL, &long(LONGEST_SAY))).await;
    assert_eq!(alices.hears().await, said(b, &long(LONGEST_SAY)));
    bobs.sends(now(&long(LONGEST_NOW))).await;
    assert!(alices.hears().await.starts_with(r#"{"now""#));
    let odd = [
        say(ALL, &long(LONGEST_SAY + 1)),
        now(&long(LONGEST_NOW + 1)),
        say(ALL, &long(1 << 20)),
        "[1]".into(),
        "\"afresh\"".into(),
        "\"listens\"".into(),
        r#"{"say":{"to":"all","from":{"seat":1},"m":1}}"#.into(),
        r#"{"say":{"from":{"seat":1},"m":1}}"#.into(),
        r#"{"here":{"me":1,"lead":1,"people":[]}}"#.into(),
        "{\"say\":{\"to\":\"all\",\"m\":1}}\n{\"say\":{\"to\":\"all\",\"m\":2}}".into(),
    ];
    for line in odd {
        let start = line.chars().take(40).collect::<String>();
        let _ = bobs.ws.send(Message::Text(line.into())).await;
        let code = bobs.ends(&start).await;
        // One that is longer than anything isn't even read to its end.
        assert!(matches!(code, None | Some(close::BAD_FRAME)), "{start}");
        bobs = e.connect(&bob.token, table).await;
        bobs.here().await;
    }
    let _ = bobs.ws.send(Message::Binary(vec![1].into())).await;
    assert_eq!(bobs.ends("bytes").await, Some(close::BAD_FRAME));
    // None of it got through: she only hears who is there, as bob comes and goes.
    while let Some(line) = alices.next(QUIET).await {
        let line = line.expect("open");
        assert!(TableHere::read(&line).is_some(), "{line}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_seat_says_only_so_much_in_a_second_and_nothing_is_lost(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob, cy) = (
        e.player("alice").await,
        e.player("bob").await,
        e.newcomer("cy").await,
    );
    let (mut alices, a) = e.plays(&alice).await;
    let (mut bobs, _) = e.plays(&bob).await;
    let (mut cys, c) = e.plays(&cy).await;
    bobs.sees(&[1, 2, 3], "all three").await;
    // Two seconds' worth passes at once, and what's above that at 30 a second.
    let (at_once, above) = (2 * MESSAGES_A_SECOND, MESSAGES_A_SECOND);
    let start = Instant::now();
    for n in 0..at_once + above {
        alices.sends(say(ALL, &n.to_string())).await;
    }
    // Cy, meanwhile, says what cy likes.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let asked = Instant::now();
    cys.sends(say(ALL, "\"cy\"")).await;
    let (mut next, mut below, mut heard_cy) = (0, None, None);
    while next < at_once + above {
        let line = bobs.hears().await;
        if line == said(c, "\"cy\"") {
            heard_cy = Some(asked.elapsed());
            continue;
        }
        assert_eq!(line, said(a, &next.to_string()), "in order, and none lost");
        next += 1;
        if next == at_once {
            below = Some(start.elapsed());
        }
    }
    let (below, all) = (below.unwrap(), start.elapsed());
    assert!(below < Duration::from_millis(700), "just below: {below:?}");
    assert!(all > Duration::from_millis(900), "just above: {all:?}");
    let heard_cy = heard_cy.expect("before alice was done");
    assert!(heard_cy < Duration::from_millis(500), "{heard_cy:?}");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_table_has_sixteen_people_and_the_next_one_another_table(pool: PgPool) {
    let e = Evening::new(pool).await;
    let first = e.player("alice").await;
    let table = e.sits(&first, e.general).await.table.unwrap();
    for n in 1..MOST_AT_A_TABLE {
        let next = e.newcomer(&format!("p{n}")).await;
        let seat = e.sits(&next, e.general).await;
        assert_eq!(seat.table, Some(table), "just below");
    }
    let late = e.newcomer("late").await;
    let this = json!({ "this": table });
    let r = e.try_sit(&late, e.general, Some(this)).await;
    assert_eq!(r.status(), StatusCode::CONFLICT, "just above");
    let seat = e.sits(&late, e.general).await;
    assert!(seat.table.is_some_and(|other| other != table));
}

#[sqlx::test(migrations = "./migrations")]
async fn a_server_carries_only_so_many_tables(pool: PgPool) {
    let config = Config {
        most_game_tables: 1,
        ..Config::default()
    };
    let e = Evening::with(pool, config).await;
    let (alice, bob, carol, dora) = (
        e.player("alice").await,
        e.player("bob").await,
        e.player("carol").await,
        e.newcomer("dora").await,
    );
    let den = insert_channel(&e.c.pool, e.c.s.ws_a, "den", "public").await;
    let (_alices, _) = e.plays(&alice).await;
    let (_dora, _) = e.plays_in(&dora, den).await;
    let (_carols, _) = e.plays_in(&carol, e.c.s.b_general).await;
    // Alone at a table is no game that others wait for.
    assert_eq!(e.c.srv.state().tables.count(), (3, 0));
    let (bobs, _) = e.plays(&bob).await;
    assert_eq!(e.c.srv.state().tables.count(), (3, 1), "just below");
    let cy = e.newcomer("cy").await;
    let second = e.sits(&cy, den).await.table.unwrap();
    let mut cys = e.connect(&cy.token, second).await;
    let code = cys.is_closed("just above").await;
    assert_eq!(code, Some(table_close::TOO_MANY_GAMES));
    drop(bobs);
    let free = async || e.c.srv.state().tables.count().1 == 0;
    assert!(comes_true(free).await);
    let mut cys = e.connect(&cy.token, second).await;
    assert_eq!(cys.here().await.people.len(), 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_account_connects_only_so_often(pool: PgPool) {
    let config = Config {
        game_tables_per_user: (3, Duration::from_secs(60)),
        hello_timeout: Duration::from_millis(300),
        ..Config::default()
    };
    let e = Evening::with(pool, config).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let table = e.sits(&bob, e.general).await.table.unwrap();
    for _ in 0..3 {
        e.connect(&bob.token, table).await.here().await;
    }
    let mut more = e.connect(&bob.token, table).await;
    let code = more.is_closed("just above").await;
    assert_eq!(code, Some(close::TOO_MANY_CONNECTIONS));
    let (_alices, _) = e.plays(&alice).await;
    // Whoever says nothing at all doesn't stay either.
    let url = format!("ws://{}/v1/games/table", e.c.srv.addr);
    let (ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let lines = Vec::new();
    let mut silent = Table { ws, lines };
    let code = silent.is_closed("no hello").await;
    assert_eq!(code, Some(close::HELLO_TIMEOUT));
}

/// A line that takes nothing more, as when a computer falls asleep in the middle of it.
#[sqlx::test(migrations = "./migrations")]
async fn one_player_with_a_dead_line_holds_up_nobody(pool: PgPool) {
    let config = Config {
        send_timeout: Duration::from_secs(2),
        ..Config::default()
    };
    let e = Evening::with(pool, config).await;
    let mut players = Vec::new();
    for name in ["alice", "bob"] {
        players.push(e.player(name).await);
    }
    for name in ["cy", "di"] {
        players.push(e.newcomer(name).await);
    }
    let dead = e.newcomer("dead").await;
    let mut tables = Vec::new();
    for player in &players {
        tables.push(e.plays(player).await.0);
    }
    let table = e.sits(&dead, e.general).await.table.unwrap();
    // Next to no room on its side, and nobody reads it.
    let socket = TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(4096).unwrap();
    let stream = socket.connect(e.c.srv.addr).await.unwrap();
    let url = format!("ws://{}/v1/games/table", e.c.srv.addr);
    let stream = MaybeTlsStream::Plain(stream);
    let (mut line, _) = tokio_tungstenite::client_async(url, stream).await.unwrap();
    line.send(hello(&dead.token, table)).await.unwrap();
    for table in &mut tables {
        table.sees(&[1, 2, 3, 4, 5], "all are here").await;
    }

    // The four go on: large moves, and each time where they stand. Every one of them comes to
    // each of the others at once, for as long as it takes to notice the dead line and after.
    let large = long(LONGEST_SAY / 2);
    let start = Instant::now();
    let (mut slowest, mut round, mut out_after) = (Duration::ZERO, 0, None);
    while out_after.is_none_or(|out: Duration| start.elapsed() < out + Duration::from_secs(1)) {
        assert!(start.elapsed() < Duration::from_secs(90), "still there");
        round += 1;
        let asked = Instant::now();
        for table in &mut tables {
            table.sends(say(ALL, &large)).await;
            table.sends(now(&round.to_string())).await;
        }
        for table in &mut tables {
            let (mut says, mut stand) = (0, 0);
            while says < 3 || stand < 3 {
                let line = table.next(T).await.unwrap().unwrap();
                match line.as_bytes()[2] {
                    b's' => says += 1,
                    b'n' => stand += 1,
                    _ => {
                        let here = TableHere::read(&line).unwrap();
                        assert_eq!(here.people.len(), 4, "only the dead one goes");
                        out_after.get_or_insert(start.elapsed());
                    }
                }
            }
        }
        slowest = slowest.max(asked.elapsed());
        // No more than each may say in a second.
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    println!("out after {out_after:?}, the slowest round took {slowest:?}");
    assert!(slowest < Duration::from_secs(1), "{slowest:?}");
    assert_eq!(e.c.srv.state().tables.count(), (1, 1));
    // Their chat has a connection of its own: they still sit there.
    assert!(
        e.c.srv
            .state()
            .hub
            .players_in(e.general)
            .contains(&dead.user)
    );
    drop(line);
}

// ---- what's kept -----------------------------------------------------------------------

/// Everything logged while its subscriber is the default one.
#[derive(Clone, Default)]
struct Kept(Arc<Mutex<Vec<u8>>>);

impl Write for Kept {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn what_is_said_at_a_table_is_in_no_log(pool: PgPool) {
    let kept = Kept::default();
    let writer = kept.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(move || writer.clone())
        .finish();
    // With one log alone, a line another test writes first, without a log, stays off here too.
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::new());
    let _here = tracing::subscriber::set_default(subscriber);
    let playing = async {
        let e = Evening::new(pool).await;
        let (alice, bob) = (e.player("alice").await, e.player("bob").await);
        let (_alices, _) = e.plays(&alice).await;
        let (mut bobs, _) = e.plays(&bob).await;
        bobs.sends(say(ALL, "\"hunter2\"")).await;
        bobs.sends(now("\"hunter3\"")).await;
        bobs.sends("hunter4".into()).await;
        bobs.ends("not a word").await;
        let table = e.sits(&bob, e.general).await.table.unwrap();
        (table, bob.token)
    };
    let (table, token) = playing.instrument(tracing::info_span!("a test")).await;
    let said = String::from_utf8(kept.0.lock().unwrap().clone()).unwrap();
    assert!(said.contains("sqlx::query"), "it hears the server: {said}");
    let secrets = ["hunter", &table.to_string(), &token];
    for secret in secrets {
        assert!(!said.contains(secret), "{secret} is in the log");
    }
}

// ---- shared by many --------------------------------------------------------------------

/// Sixteen who say large things, over real connections: what the table sends in a second.
#[sqlx::test(migrations = "./migrations")]
async fn a_full_table_sends_so_much_and_everybody_has_their_turn(pool: PgPool) {
    let config = Config {
        // Reading as slowly as all this takes isn't being gone.
        game_table_ping: Duration::from_millis(200),
        game_table_silent: Duration::from_millis(3000),
        ..Config::default()
    };
    let e = Evening::with(pool, config).await;
    // Signing in takes a while, so it's over before anybody sits.
    let mut players = Vec::new();
    for n in 0..MOST_AT_A_TABLE {
        players.push(e.newcomer(&format!("p{n}")).await);
    }
    let last = players.pop().unwrap();
    let mut come = Vec::new();
    for next in players {
        let (mut table, seat) = e.plays(&next).await;
        // Each answers as the others come.
        come.push(tokio::spawn(async move {
            let everyone: Vec<u8> = (1..=16).collect();
            table.sees(&everyone, "all came").await;
            (next, table, seat)
        }));
    }
    let (table, seat) = e.plays(&last).await;
    let mut last = (last, table, seat);
    let mut tables = Vec::new();
    for came in come {
        tables.push(came.await.unwrap());
    }
    let mut sees = tables.remove(0);

    // Fourteen say four large ones each, all at once: 13 MB, of 2 MB a second.
    let large = long(LONGEST_SAY);
    let each = LONGEST_SAY * 15;
    let start = Instant::now();
    let mut reads = Vec::new();
    for (player, mut table, seat) in tables {
        let line = say(ALL, &large);
        reads.push(tokio::spawn(async move {
            for _ in 0..4 {
                table.sends(line.clone()).await;
            }
            // Everybody hears everything: nobody is cut off for it.
            let mut heard = 0;
            while heard < 4 * 13 + 1 {
                table.hears().await;
                heard += 1;
            }
            (player, table, seat)
        }));
    }
    // The last one says theirs once the others are waiting.
    tokio::time::sleep(Duration::from_millis(300)).await;
    last.1.sends(say(ALL, &large)).await;
    let theirs = tokio::spawn(async move {
        for _ in 0..4 * 14 {
            last.1.hears().await;
        }
        last
    });
    let (mut place, mut below) = (None, None);
    for n in 0..4 * 14 + 1 {
        let line = sees.1.hears().await;
        if line.starts_with(&format!(r#"{{"say":{{"from":{{"seat":{}}}"#, 16)) {
            place = Some(n);
        }
        if (n + 1) * each <= 2 << 20 {
            below = Some(start.elapsed());
        }
    }
    let all = start.elapsed();
    let place = place.expect("the last one was heard");
    println!("just below {below:?}, all after {all:?}, the last one's was number {place}");
    assert!(below.unwrap() < Duration::from_secs(1), "just below");
    let least = (4 * 14 + 1) * each / (2 << 20) - 1;
    assert!(all >= Duration::from_secs(least as u64 - 1), "just above");
    // The ones that went before they asked, and one of everybody else's.
    assert!(place <= 10 + 14 + 2, "{place} came first");
    for read in reads {
        read.await.unwrap();
    }
    theirs.await.unwrap();
}

/// Whoever says too much is read more slowly, and what shows that they're there with it.
#[sqlx::test(migrations = "./migrations")]
async fn waiting_for_the_server_is_not_being_gone(pool: PgPool) {
    let config = Config {
        game_table_ping: Duration::from_millis(50),
        // Less than one wait. The app's own connection keeps its long clock: nothing reads that
        // one here, so nothing answers on it, and whoever isn't connected can't sit down.
        game_table_silent: Duration::from_millis(250),
        ..Config::default()
    };
    let e = Evening::with(pool, config).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let (alices, a) = e.plays(&alice).await;
    // Alice's own app answers all the while, from before anybody else is there to ask for it.
    let (mut to, mut from) = alices.ws.split();
    let reads = tokio::spawn(async move { while let Some(Ok(_)) = from.next().await {} });
    let (mut bobs, _) = e.plays(&bob).await;
    let large = long(LONGEST_SAY);
    let line = say(ALL, &large);
    // Beside what Bob hears, so that his answers go out, too.
    let says = tokio::spawn(async move {
        for _ in 0..8 {
            to.send(Message::Text(line.clone().into())).await.unwrap();
        }
        to
    });
    // Four go at once, and half a second passes before each of the others.
    for n in 0..8 {
        let line = bobs.next(T).await.unwrap().unwrap();
        match TableHere::read(&line) {
            Some(here) => assert_eq!(here.people.len(), 2, "after {n}"),
            None => assert!(line.starts_with(&said(a, &large)[..30])),
        }
    }
    assert!(!reads.is_finished(), "she's still there");
    drop(says.await.unwrap());
}

/// A computer that fell asleep: its line stands, and nothing answers.
#[sqlx::test(migrations = "./migrations")]
async fn a_leader_who_sleeps_leads_no_longer_than_it_takes_to_notice(pool: PgPool) {
    let config = Config {
        game_table_ping: Duration::from_millis(200),
        game_table_silent: Duration::from_millis(1000),
        ..Config::default()
    };
    let e = Evening::with(pool, config).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    // Alone at a table nobody waits for her: nobody asks more often than for the chat.
    let (alices, _) = e.plays(&alice).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(e.c.srv.state().tables.count(), (1, 0), "alone she stays");
    let (mut bobs, b) = e.plays(&bob).await;
    let slept = Instant::now();
    bobs.hears_nothing("just below, she's there").await;
    bobs.sees(&[b], "alice sleeps").await;
    let gone = slept.elapsed();
    assert!(gone > Duration::from_millis(900), "{gone:?}");
    assert!(gone < Duration::from_millis(2500), "{gone:?}");
    // Now he leads, and stays: he answers.
    bobs.sends(say(LEAD, "1")).await;
    assert_eq!(bobs.hears().await, said(b, "1"));
    drop(alices);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_account_has_three_connections_at_once(pool: PgPool) {
    let e = Evening::new(pool).await;
    let bob = e.player("bob").await;
    let table = e.sits(&bob, e.general).await.table.unwrap();
    let places = &e.c.srv.state().table_places;
    // Two that are on their way out, as with a line that takes no goodbye.
    let two = [(); 2].map(|()| places.take(bob.user).unwrap());
    let mut third = e.connect(&bob.token, table).await;
    third.here().await;
    let mut fourth = e.connect(&bob.token, table).await;
    let code = fourth.is_closed("just above").await;
    assert_eq!(code, Some(close::TOO_MANY_CONNECTIONS));
    third.hears_nothing("it stays as it was").await;
    drop(two);
    let mut next = e.connect(&bob.token, table).await;
    next.here().await;
}

/// Signed in when asked, and signed out before the seat is looked at, or right after.
#[sqlx::test(migrations = "./migrations")]
async fn a_session_revoked_on_the_way_in_doesnt_get_there(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let (mut alices, _) = e.plays(&alice).await;
    let table = e.sits(&bob, e.general).await.table.unwrap();
    let state = e.c.srv.state();
    let signed_in = yapp_server::auth::authenticate(&state.pool, &bob.token).await;
    let session = signed_in.unwrap().session_id;
    let seat = || state.hub.seat_at_table(bob.user, session, table);
    let looked_before = seat().expect("he sits there");
    let out = e.c.http.delete(e.c.url("/v1/sessions/current"));
    let out = out.bearer_auth(&bob.token).send().await.unwrap();
    assert!(out.status().is_success());
    assert!(seat().is_none(), "looked at after it");
    // Looked at a moment earlier, it's worth nothing either.
    let of = TableOf {
        channel: e.general,
        game: e.game,
        name: GameLabel::parse("Pong").unwrap(),
        app: None,
        workspace: Some(e.c.s.ws_a),
    };
    let who = Comes {
        seat: looked_before,
        user: bob.user,
        name: "Bob".into(),
        player: None,
        is_ours: false,
        has_our_page: false,
    };
    let at = state.tables.come(table, of, who).unwrap();
    assert_eq!(at.over().await, Over::GotUp);
    alices.sends(say(ALL, "1")).await;
    // It gets as far as the server; of him she may still hear who's here.
    while alices.next(QUIET).await.is_some() {}
    assert!(at.take(usize::MAX).is_empty());
}

/// Somebody whose line is slow hears all of it late, and what asks for a sign of life after it.
#[sqlx::test(migrations = "./migrations")]
async fn a_slow_line_that_takes_what_comes_is_not_being_gone(pool: PgPool) {
    let config = Config {
        game_table_ping: Duration::from_millis(100),
        game_table_silent: Duration::from_millis(2000),
        ..Config::default()
    };
    let e = Evening::with(pool, config).await;
    // Bob's line takes 100 KB a second. What's behind it is in the socket already.
    let slow = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (near, server) = (slow.local_addr().unwrap(), e.c.srv.addr);
    tokio::spawn(async move {
        let (mut app, _) = slow.accept().await.unwrap();
        let mut server = TcpStream::connect(server).await.unwrap();
        let (mut from_app, mut to_app) = app.split();
        let (mut from_server, mut to_server) = server.split();
        let up = tokio::io::copy(&mut from_app, &mut to_server);
        // It holds whatever the line is too slow for, as the way between two homes does.
        let (holds, mut held) = tokio::sync::mpsc::unbounded_channel();
        let takes = async move {
            let mut some = [0; 2000];
            while let Ok(n @ 1..) = from_server.read(&mut some).await {
                let _ = holds.send(some[..n].to_vec());
            }
        };
        let down = async {
            // By the clock: a short sleep takes half as long again on Windows, and longer still
            // on a busy machine, and the line would be slower than it says.
            let mut free = Instant::now();
            while let Some(some) = held.recv().await {
                to_app.write_all(&some).await.unwrap();
                free = free.max(Instant::now() - Duration::from_millis(500));
                free += Duration::from_micros(some.len() as u64 * 10);
                tokio::time::sleep_until(free.into()).await;
            }
            let _ = to_app.shutdown().await;
        };
        let _ = tokio::join!(up, takes, down);
    });
    let bob = e.player("bob").await;
    let table = e.sits(&bob, e.general).await.table.unwrap();
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{near}/v1/games/table"))
        .await
        .unwrap();
    ws.send(hello(&bob.token, table)).await.unwrap();
    let mut bobs = Table {
        ws,
        lines: Vec::new(),
    };
    bobs.here().await;
    // Everybody at the table answers all the while, also as the others come.
    let come = async {
        let mut others = Vec::new();
        for n in 0..6 {
            let next = e.newcomer(&format!("p{n}")).await;
            let (table, _) = e.plays(&next).await;
            let (to, mut from) = table.ws.split();
            tokio::spawn(async move { while let Some(Ok(_)) = from.next().await {} });
            others.push((next, to));
        }
        others
    };
    let all = [1, 2, 3, 4, 5, 6, 7];
    let (mut others, ()) = tokio::join!(come, bobs.sees(&all, "all came"));
    // 384 KB for him at once: nearly four seconds.
    let line = say(r#"{"seat":1}"#, &long(LONGEST_SAY));
    for (_, to) in &mut others {
        for _ in 0..4 {
            to.send(Message::Text(line.clone().into())).await.unwrap();
        }
    }
    let start = Instant::now();
    for n in 0..24 {
        let next = bobs.next(T).await.expect("it goes on");
        let line = next.unwrap_or_else(|code| panic!("closed with {code:?} after {n}"));
        assert!(line.starts_with(r#"{"say""#), "{line}");
    }
    assert!(
        start.elapsed() > Duration::from_secs(2),
        "the line was slow"
    );
    // What was on its way comes also from a server that has given him up: he's still there.
    assert_eq!(bobs.next(Duration::from_secs(2)).await, None);
}

/// An app can say how it goes just as you go somewhere else: on the way it's overtaken.
#[sqlx::test(migrations = "./migrations")]
async fn how_it_goes_at_one_table_never_stands_on_a_seat_at_another(pool: PgPool) {
    let e = Evening::new(pool).await;
    let alice = e.player("alice").await;
    let says = async |table: Option<GameTableId>, score: &str| {
        let asks = e.c.http.put(e.c.url("/v1/games/seat/score"));
        let asks = asks.bearer_auth(&alice.token);
        let asks = asks.header(
            "Yapp-Features",
            [APP, &["games.score.v1"]].concat().join(","),
        );
        let body = json!({ "game_id": e.game, "table": table, "score": score });
        asks.json(&body).send().await.unwrap().status()
    };
    let den = e.sits(&alice, e.c.s.a_private).await.table;
    assert_eq!(says(den, "3:1").await, StatusCode::NO_CONTENT);
    let general = e.sits(&alice, e.general).await.table;
    for other in [den, None] {
        assert_eq!(says(other, "private 3:1").await, StatusCode::NOT_FOUND);
    }
    let stands = || e.c.srv.state().hub.game_seat_of(alice.user).unwrap().score;
    assert_eq!(stands(), None);
    assert_eq!(says(general, "1:0").await, StatusCode::NO_CONTENT);
    assert_eq!(stands().unwrap().as_str(), "1:0");
}
