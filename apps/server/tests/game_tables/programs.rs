//! A game's own program at its tables (`games.program.v1`, T132): what it hears and what it
//! never learns, everything that ends its connection, and players' numbers and taking them back.

use std::collections::HashSet;

use futures_util::FutureExt as _;

use reqwest::Method;
use tokio_tungstenite::tungstenite;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use yapp_domain::{AppId, GamePlayerId, ProgramTableId, SessionId, WorkspaceId};
use yapp_protocol::apps::{InstallAppResponse, RegisterAppResponse};
use yapp_protocol::bot_gateway::close as bot_close;
use yapp_protocol::game_program::{GamePlayersResponse, KnownToDto, ProgramHears};
use yapp_protocol::game_seats::SeatGameDto;
use yapp_protocol::games::{GameKind, GameListResponse};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{ErrorBody, ErrorCode};
use yapp_server::apps::panels::Whose;
use yapp_server::games::tables::{OTHERS, OURS, Served, Whose as WhoseProgram};
use yapp_server::hub::WantedTable;
use yapp_web_game::link::talk::LONGEST_HEARD;

use super::support::next_matching;
use super::*;
use crate::shared::app_support::manifest_for;

const GAMES: &[&str] = &["games"];
const PROGRAM: &str = "\"program\"";

type Word = ProgramHears<Value>;

/// A game's program, connected.
struct Program {
    ws: Ws,
    lines: Vec<String>,
    /// Everything it ever heard.
    all: String,
}

/// Those at a table, as the program knows them: seats, and numbers.
type People = Vec<(u8, Option<GamePlayerId>)>;

impl Program {
    async fn next(&mut self, within: Duration) -> Option<Result<Word, Option<u16>>> {
        let deadline = tokio::time::Instant::now() + within;
        while self.lines.is_empty() {
            let next = tokio::time::timeout_at(deadline, self.ws.next()).await;
            match next.ok()? {
                Some(Ok(Message::Text(text))) => {
                    self.all.push_str(&text);
                    self.lines = text.split('\n').map(str::to_owned).collect();
                }
                Some(Ok(Message::Close(frame))) => return Some(Err(frame.map(|f| f.code.into()))),
                Some(Ok(_)) => {}
                Some(Err(_)) | None => return Some(Err(None)),
            }
        }
        let line = self.lines.remove(0);
        let word = serde_json::from_str(&line);
        Some(Ok(word.unwrap_or_else(|e| panic!("{line}: {e}"))))
    }

    async fn hears(&mut self) -> Word {
        let next = self.next(T).await.expect("nothing came");
        next.expect("closed")
    }

    /// The tables it's told of as it comes: each with who is there.
    async fn comes(&mut self) -> Vec<(ProgramTableId, People)> {
        let mut here = Vec::new();
        loop {
            match self.hears().await {
                ProgramHears::Here { table, people, .. } => {
                    here.push((table, people.iter().map(|p| (p.seat, p.player)).collect()));
                }
                ProgramHears::Tables(all) => {
                    let mut told: Vec<_> = here.iter().map(|(table, _)| *table).collect();
                    told.sort();
                    assert_eq!(told, all);
                    return here;
                }
                ProgramHears::Forget { .. } => {}
                other => panic!("{other:?}"),
            }
        }
    }

    /// Who is at a table now.
    async fn here(&mut self) -> (ProgramTableId, People) {
        match self.hears().await {
            ProgramHears::Here { table, people, .. } => {
                (table, people.iter().map(|p| (p.seat, p.player)).collect())
            }
            other => panic!("who is here, not {other:?}"),
        }
    }

    async fn hears_nothing(&mut self, why: &str) {
        let next = self.next(QUIET).await;
        assert_eq!(next, None, "{why}");
    }

    async fn sends(&mut self, word: Value) {
        let word = Message::Text(word.to_string().into());
        self.ws.send(word).await.unwrap();
    }

    /// The next it hears but for a table that's gone: whoever sat there may get up before the
    /// connection ends, and it hears of that or not.
    async fn is_closed_as_its_paused(&mut self, why: &str) -> Option<u16> {
        loop {
            match self.next(T).await {
                Some(Ok(ProgramHears::Gone { .. })) => {}
                Some(end) => return end.expect_err(why),
                None => panic!("{why}: still open"),
            }
        }
    }

    async fn is_closed(&mut self, why: &str) -> Option<u16> {
        let end = self.next(T).await;
        let end = end.unwrap_or_else(|| panic!("{why}: still open"));
        end.expect_err(why)
    }
}

impl Evening {
    /// Alice registers the app `id`, adds it to her community, and it's the program of `game`.
    async fn program_of(&self, game: GameId, id: &str, alice: &Player) -> InstallAppResponse {
        let app = self.c.bot_app(&alice.token, id, GAMES, "").await;
        self.names_program(game, Some(app.installation.app_id))
            .await;
        app
    }

    /// What whoever runs the server does, as they approve the game.
    pub(super) async fn names_program(&self, game: GameId, app: Option<AppId>) {
        sqlx::query("UPDATE games SET app_id = $2 WHERE id = $1")
            .bind(game.as_uuid())
            .bind(app.map(|app| app.as_uuid()))
            .execute(&self.c.pool)
            .await
            .unwrap();
    }

    async fn sql(&self, sql: &'static str, id: UserId) {
        let sql = sqlx::query(sql).bind(id.as_uuid());
        sql.execute(&self.c.pool).await.unwrap();
    }

    async fn try_program(&self, token: &str) -> Result<Program, u16> {
        let url = format!("ws://{}/v1/bot/games", self.c.srv.addr);
        let mut asks = url.into_client_request().unwrap();
        if !token.is_empty() {
            let token = format!("Bearer {token}").parse().unwrap();
            asks.headers_mut().insert("authorization", token);
        }
        match tokio_tungstenite::connect_async(asks).await {
            Ok((ws, _)) => Ok(Program {
                ws,
                lines: Vec::new(),
                all: String::new(),
            }),
            Err(tungstenite::Error::Http(r)) => Err(r.status().as_u16()),
            Err(e) => panic!("{e}"),
        }
    }

    async fn program(&self, token: &str) -> Program {
        self.try_program(token)
            .await
            .unwrap_or_else(|code| panic!("refused with {code}"))
    }

    /// `who` sits down in `channel`, where the program then comes too: the table, and their
    /// number. The page hears first who is there, and then that the program is. But of what
    /// waits for it only the newest is kept, so it may be told both at once.
    async fn plays_with_program(&self, who: &Player, channel: ChannelId) -> (Table, u8) {
        let table = self.sits(who, channel).await.table.unwrap();
        let mut table = self.connect(&who.token, table).await;
        let here = sees_program(&mut table, true, "the program is there").await;
        (table, here.me)
    }

    async fn player_at(&self, method: Method, who: &str, ws: WorkspaceId, app: AppId) -> Response {
        let url = self
            .c
            .url(&format!("/v1/workspaces/{ws}/apps/{app}/player"));
        let asks = self.c.http.request(method, url).bearer_auth(who);
        let asks = asks.header("Yapp-Features", "games.program.v1");
        asks.send().await.unwrap()
    }

    /// `who` says yes to being known to `app`.
    async fn says_yes(&self, who: &Player, ws: WorkspaceId, app: AppId) -> KnownToDto {
        let r = self.player_at(Method::PUT, &who.token, ws, app).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    pub(super) async fn takes_back(&self, who: &Player, ws: WorkspaceId, app: AppId) {
        let r = self.player_at(Method::DELETE, &who.token, ws, app).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }

    async fn gets_up(&self, who: &Player) {
        let up = self.c.http.delete(self.c.url("/v1/games/seat"));
        let up = up.bearer_auth(&who.token);
        let up = up.header("Yapp-Features", APP.join(","));
        assert!(up.send().await.unwrap().status().is_success());
    }

    async fn known_to(&self, who: &Player) -> Vec<KnownToDto> {
        let asks = self.c.http.get(self.c.url("/v1/games/players"));
        let asks = asks.bearer_auth(&who.token);
        let asks = asks.header("Yapp-Features", "games.program.v1");
        let r = asks.send().await.unwrap();
        r.json::<GamePlayersResponse>().await.unwrap().known_to
    }
}

/// What the program says.
fn says(table: ProgramTableId, to: Value, m: &str) -> Value {
    json!({ "say": { "table": table, "to": to, "m": m } })
}

fn heard(table: ProgramTableId, from: u8, m: Value) -> Word {
    ProgramHears::Say { table, from, m }
}

/// Waits until the page is told that the program is, or isn't there.
async fn sees_program(table: &mut Table, there: bool, why: &str) -> TableHere {
    loop {
        let line = table.next(T).await;
        let line = line
            .unwrap_or_else(|| panic!("{why}: nothing came"))
            .unwrap();
        if let Some(here) = TableHere::read(&line)
            && here.program == there
        {
            return here;
        }
    }
}

// ---- what reaches whom -----------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn a_program_sits_at_its_own_games_tables_and_at_no_other(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob, cy) = (
        e.player("alice").await,
        e.player("bob").await,
        e.newcomer("cy").await,
    );
    let app = e.program_of(e.game, "com.example.pong", &alice).await;
    // Bob plays before the program is there.
    let (mut bobs, b) = e.plays(&bob).await;
    let mut program = e.program(&app.token).await;
    let there = program.comes().await;
    let table = there[0].0;
    assert_eq!(there, [(table, vec![(b, None)])]);
    sees_program(&mut bobs, true, "it came").await;

    // Alice comes later.
    let (mut alices, a) = e.plays(&alice).await;
    assert_eq!(program.here().await, (table, vec![(b, None), (a, None)]));
    // A page says something to the program, and nobody else hears it.
    alices.sends(say(PROGRAM, r#"{"card":7}"#)).await;
    assert_eq!(program.hears().await, heard(table, a, json!({ "card": 7 })));
    // What pages say to each other isn't the program's.
    alices.sends(say(ALL, "1")).await;
    alices.sends(now("2")).await;
    assert_eq!(bobs.hears().await, said(a, "1"));
    assert_eq!(
        bobs.hears().await,
        format!(r#"{{"now":{{"from":{{"seat":{a}}},"m":2}}}}"#)
    );
    program.hears_nothing("it's between players").await;
    // It says something to everybody, to one, and where things stand.
    program.sends(says(table, json!("all"), "x")).await;
    program.sends(says(table, json!({ "seat": a }), "y")).await;
    program
        .sends(json!({ "now": { "table": table, "m": [1, 2] } }))
        .await;
    let from_it = |word: &str, m: &str| format!(r#"{{"{word}":{{"from":"program","m":{m}}}}}"#);
    for line in [
        from_it("say", "\"x\""),
        from_it("say", "\"y\""),
        from_it("now", "[1,2]"),
    ] {
        assert_eq!(alices.hears().await, line);
    }
    for line in [from_it("say", "\"x\""), from_it("now", "[1,2]")] {
        assert_eq!(bobs.hears().await, line);
    }

    // Another game, which has no program or another one, isn't its business.
    let other = Evening {
        game: a_game(&e.c, "Chess").await,
        ..e
    };
    let (mut cys, _) = other.plays(&cy).await;
    cys.sends(say(PROGRAM, "1")).await;
    cys.hears_nothing("no program is there").await;
    program.hears_nothing("another game's table").await;
    // Nor is a table that isn't there, or that somebody made up.
    program
        .sends(says(ProgramTableId::random(), json!("all"), "z"))
        .await;
    program.sends(says(table, json!({ "seat": 99 }), "z")).await;
    alices.hears_nothing("not at this table").await;

    // One after the other gets up, and the table is gone.
    drop(alices);
    assert_eq!(program.here().await, (table, vec![(b, None)]));
    drop(bobs);
    assert_eq!(program.hears().await, ProgramHears::Gone { table });
}

/// The same app in two communities is two programs, each with its own people.
#[sqlx::test(migrations = "./migrations")]
async fn another_communitys_tables_are_not_its_own(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob, carol) = (
        e.player("alice").await,
        e.player("bob").await,
        e.player("carol").await,
    );
    let app = e.program_of(e.game, "com.example.pong", &alice).await;
    let id = app.installation.app_id;
    let r =
        e.c.patch_app(&alice.token, id, json!({ "shared": true }))
            .await;
    assert_eq!(r.status(), StatusCode::OK);
    let r =
        e.c.install(&carol.token, e.c.s.ws_b, id, "1.0.0", GAMES)
            .await;
    assert_eq!(r.status(), StatusCode::OK);
    let theirs: InstallAppResponse = r.json().await.unwrap();

    let mut ours = e.program(&app.token).await;
    let mut other = e.program(&theirs.token).await;
    assert_eq!((ours.comes().await, other.comes().await), (vec![], vec![]));
    let (_bobs, b) = e.plays(&bob).await;
    let (table, people) = ours.here().await;
    assert_eq!(people, [(b, None)]);
    let (mut carols, c) = e.plays_with_program(&carol, e.c.s.b_general).await;
    let (their_table, people) = other.here().await;
    assert_eq!(people, [(c, None)]);
    carols.sends(say(PROGRAM, "1")).await;
    assert_eq!(other.hears().await, heard(their_table, c, json!(1)));
    ours.hears_nothing("theirs").await;
    // And it can't say anything there, even with the table's name.
    ours.sends(says(their_table, json!("all"), "x")).await;
    carols.hears_nothing("not from another community's").await;
    assert_ne!(table, their_table);
}

/// Whoever runs a community pauses a game by switching its program's app off there: everybody gets
/// up, and nobody sits down until it goes on. Elsewhere it's played as before.
#[sqlx::test(migrations = "./migrations")]
async fn a_game_paused_in_a_community_is_played_everywhere_else(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob, carol) = (
        e.player("alice").await,
        e.player("bob").await,
        e.player("carol").await,
    );
    let app = e.program_of(e.game, "com.example.pong", &alice).await;
    let other = a_game(&e.c, "Lantern").await;
    let pause = async |who: &Player, what: &str| {
        let it = app.installation.id;
        let path = format!("/v1/installations/{it}/{what}");
        let r = e.c.post_json(&who.token, &path, &json!({})).await;
        r.status()
    };
    let hub = &e.c.srv.state().hub;
    e.sits(&bob, e.general).await;
    e.sits(&carol, e.c.s.b_general).await;
    assert_eq!(pause(&bob, "disable").await, StatusCode::FORBIDDEN);
    assert_eq!(pause(&carol, "disable").await, StatusCode::NOT_FOUND);
    assert_eq!(hub.players_in(e.general), [bob.user]);

    let mut ws = e.c.gateway_with(&bob.token, APP).await;
    assert_eq!(pause(&alice, "disable").await, StatusCode::OK);
    let left = next_matching(&mut ws, "that Bob got up", |frame| match frame {
        ServerFrame::GameLeft {
            user_id,
            channel_id,
            paused,
        } => Some((user_id, channel_id, paused)),
        _ => None,
    });
    assert_eq!(left.await, (bob.user, e.general, true), "and why");
    assert_eq!(hub.players_in(e.general), [], "not a moment later");
    assert_eq!(hub.players_in(e.c.s.b_general), [carol.user]);
    let r = e.try_sit(&bob, e.general, None).await;
    // As when a community turned games off: an app shows such a refusal's own words.
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let said: ErrorBody = r.json().await.unwrap();
    assert_eq!(said.error.code, ErrorCode::Forbidden);
    assert_eq!(said.error.message, "this game is paused here");
    // A conversation is no community's.
    let with = json!({ "user_ids": [alice.user] });
    let r = e.c.post_json(&bob.token, "/v1/dms", &with);
    let direct: OpenDirectResponse = r.await.json().await.unwrap();
    e.sits(&bob, direct.direct.id).await;
    // Another game there isn't its program's.
    let body = json!({ "channel_id": e.general, "game_id": other });
    let asks = e.c.http.put(e.c.url("/v1/games/seat"));
    let asks = asks.bearer_auth(&bob.token);
    let asks = asks.header("Yapp-Features", APP.join(","));
    let r = asks.json(&body).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);

    assert_eq!(pause(&alice, "enable").await, StatusCode::OK);
    e.sits(&bob, e.general).await;
}

/// A bot's eyes: a private channel it isn't in, and one it's kept out of with its host.
#[sqlx::test(migrations = "./migrations")]
async fn a_table_in_a_channel_the_bot_cant_see_isnt_there_for_it(pool: PgPool) {
    let e = Evening::new(pool).await;
    let alice = e.player("alice").await;
    let app = e.program_of(e.game, "com.example.pong", &alice).await;
    let private = e.c.s.a_private;
    let mut program = e.program(&app.token).await;
    program.comes().await;
    let (mut alices, a) = e.plays_in(&alice, private).await;
    program.hears_nothing("nobody let it in").await;
    alices.sends(say(PROGRAM, "1")).await;
    program.hears_nothing("nor what's said there").await;
    add_channel_member(&e.c.pool, private, app.installation.bot.id).await;
    let (table, people) = program.here().await;
    assert_eq!(people, [(a, None)]);
    e.sql(
        "DELETE FROM channel_members WHERE user_id = $1",
        app.installation.bot.id,
    )
    .await;
    assert_eq!(program.hears().await, ProgramHears::Gone { table });
    sees_program(&mut alices, false, "it was put out").await;

    // Bob, who wrote it, is kept out of a channel, and so is his program: by the time whoever did
    // it is told.
    let (bob, cy) = (e.player("bob").await, e.newcomer("cy").await);
    e.sql("UPDATE apps SET developer_id = $1", bob.user).await;
    let (mut cys, c) = e.plays_with_program(&cy, e.general).await;
    let (table, _) = program.here().await;
    let ban = format!("/v1/channels/{}/bans/{}", e.general, bob.user);
    let ban = e.c.http.put(e.c.url(&ban)).bearer_auth(&alice.token);
    let ban = ban.header("Yapp-Features", "channel.bans.v1");
    let ban = ban.json(&json!({ "minutes": null, "reason": "" }));
    let r = ban.send().await.unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    cys.sends(say(PROGRAM, "1")).await;
    assert_eq!(program.hears().await, ProgramHears::Gone { table });
    program.hears_nothing("it's kept out").await;
    assert_eq!(c, 1);

    // Nor where games are off, which nobody told it: it's looked at every second.
    let r = sqlx::raw_sql("DELETE FROM channel_bans").execute(&e.c.pool);
    r.await.unwrap();
    let (table, _) = program.here().await;
    let off = sqlx::raw_sql("UPDATE workspaces SET games = false").execute(&e.c.pool);
    off.await.unwrap();
    assert_eq!(program.hears().await, ProgramHears::Gone { table });
}

// ---- who may connect, and what ends it --------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn only_the_apps_token_with_the_right_gets_in(pool: PgPool) {
    let e = Evening::new(pool).await;
    let alice = e.player("alice").await;
    let app = e.program_of(e.game, "com.example.pong", &alice).await;
    let quiet = ["messages:write"];
    let other =
        e.c.bot_app(&alice.token, "com.example.other", &quiet, "")
            .await;
    let refused = async |token: &str| e.try_program(token).await.err();
    assert_eq!(refused("").await, Some(401), "no token");
    assert_eq!(
        refused("yapp_bot_made_up").await,
        Some(401),
        "a made-up one"
    );
    assert_eq!(refused(&alice.token).await, Some(401), "a person's");
    assert_eq!(refused(&other.token).await, Some(403), "without the right");
    let no_games =
        e.c.bot_app(&alice.token, "com.example.nogame", GAMES, "")
            .await;
    assert_eq!(
        refused(&no_games.token).await,
        Some(403),
        "it's no game's program"
    );
    // A program's token is nobody's at a table.
    let table = e.sits(&alice, e.general).await.table.unwrap();
    let mut at = e.connect(&app.token, table).await;
    assert_eq!(at.is_closed("not a person").await, Some(close::AUTH_FAILED));
    let r = e.c.act(&alice.token, app.installation.id, "disable").await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(refused(&app.token).await, Some(403), "switched off");
}

/// Each way to take the right or the app away. By the time whoever did it is told that it's
/// done, the program hears nothing more and nobody hears it. Switched off by whoever runs the
/// community, the game is paused there: Bob gets up, and sits down again once it goes on.
#[sqlx::test(migrations = "./migrations")]
async fn taking_the_app_or_its_right_away_ends_it_at_once(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let app = e.program_of(e.game, "com.example.pong", &alice).await;
    let (id, installation) = (app.installation.app_id, app.installation.id);
    let (mut bobs, _) = e.plays(&bob).await;
    let mut token = app.token.clone();
    let ask = async |method: Method, path: String, body: Value| {
        let asks =
            e.c.http
                .request(method, e.c.url(&path))
                .bearer_auth(&alice.token);
        let r = asks.json(&body).send().await.unwrap();
        assert!(r.status().is_success(), "{path}: {}", r.status());
        r
    };
    let of_app = |rest: &str| format!("/v1/apps/{id}{rest}");
    let of_it = |rest: &str| format!("/v1/installations/{installation}{rest}");
    let steps = [
        "disable",
        "pause",
        "kill",
        "rotate",
        "new version",
        "uninstall",
    ];
    for step in steps {
        let mut program = e.program(&token).await;
        let table = program.comes().await[0].0;
        sees_program(&mut bobs, true, step).await;
        bobs.sends(say(PROGRAM, "1")).await;
        assert!(
            matches!(program.hears().await, ProgramHears::Say { .. }),
            "{step}"
        );
        let none = json!({});
        match step {
            "disable" => drop(ask(Method::POST, of_it("/disable"), none).await),
            "pause" => drop(ask(Method::PATCH, of_app(""), json!({ "paused": true })).await),
            "kill" => drop(ask(Method::PUT, of_app("/killed"), json!({ "killed": true })).await),
            "rotate" => {
                let r = ask(
                    Method::POST,
                    of_it("/token"),
                    json!({ "proof": { "password": PW } }),
                )
                .await;
                let r: Value = r.json().await.unwrap();
                token = r["token"].as_str().unwrap().to_owned();
            }
            "new version" => {
                // It asks for less, so nobody has to approve it.
                let less = manifest_for("com.example.pong", "1.1.0", &[], "");
                ask(
                    Method::POST,
                    of_app("/versions"),
                    json!({ "manifest": less }),
                )
                .await;
            }
            _ => drop(ask(Method::DELETE, of_it(""), none).await),
        }
        // Not a moment later.
        let left = e.c.srv.state().tables.programs();
        let over = |p: &Arc<yapp_server::games::tables::Program>| p.over().now_or_never();
        assert!(
            left.iter().all(|p| over(p).is_some()),
            "{step}: it's still there"
        );
        bobs.sends(say(PROGRAM, "2")).await;
        let _ = program
            .ws
            .send(Message::Text(
                says(table, json!("all"), "x").to_string().into(),
            ))
            .await;
        // It's closed either way. But where it said something after that, Windows may throw away
        // the reason before it's read.
        let code = match step {
            "disable" => program.is_closed_as_its_paused(step).await,
            _ => program.is_closed(step).await,
        };
        let lost = cfg!(windows) && code.is_none();
        assert!(lost || code == Some(bot_close::REVOKED), "{step}: {code:?}");
        if step == "disable" {
            assert_eq!(e.c.srv.state().hub.players_in(e.general), [], "{step}");
        } else {
            sees_program(&mut bobs, false, step).await;
            bobs.hears_nothing(step).await;
        }
        match step {
            "disable" => {
                ask(Method::POST, of_it("/enable"), json!({})).await;
                bobs = e.plays(&bob).await.0;
            }
            "pause" => drop(ask(Method::PATCH, of_app(""), json!({ "paused": false })).await),
            "kill" => drop(ask(Method::PUT, of_app("/killed"), json!({ "killed": false })).await),
            "new version" => {
                assert_eq!(
                    e.try_program(&token).await.err(),
                    Some(403),
                    "no right any more"
                );
                let again = manifest_for("com.example.pong", "1.2.0", GAMES, "");
                ask(
                    Method::POST,
                    of_app("/versions"),
                    json!({ "manifest": again }),
                )
                .await;
                let r =
                    e.c.approve(&alice.token, installation, "1.2.0", GAMES)
                        .await;
                assert_eq!(r.status(), StatusCode::OK);
            }
            _ => {}
        }
    }
    assert_eq!(e.try_program(&token).await.err(), Some(401), "uninstalled");
}

/// What nobody told the server of: whoever runs it did so with a command.
#[sqlx::test(migrations = "./migrations")]
async fn a_game_that_has_another_program_now_leaves_the_first(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let app = e.program_of(e.game, "com.example.pong", &alice).await;
    let other = a_game(&e.c, "Chess").await;
    e.names_program(other, Some(app.installation.app_id)).await;
    let (mut bobs, b) = e.plays(&bob).await;
    let mut program = e.program(&app.token).await;
    let table = program.comes().await[0].0;
    e.names_program(e.game, None).await;
    // It has another game, so it stays, though not at this table.
    assert_eq!(program.hears().await, ProgramHears::Gone { table });
    sees_program(&mut bobs, false, "it isn't its game any more").await;
    program.hears_nothing("and that's all").await;
    // With no game at all it has no business here.
    e.names_program(other, None).await;
    let code = program.is_closed("no game names it").await;
    assert_eq!(code, Some(bot_close::REVOKED));

    // Alice comes to a table that was opened when the game had another program: Bob comes in
    // afresh, so that both know each other the same way.
    let table = e.sits(&alice, e.general).await.table.unwrap();
    let mut alices = e.connect(&alice.token, table).await;
    assert_eq!(alices.here().await.people.len(), 1);
    assert_eq!(bobs.ends("afresh").await, Some(table_close::REPLACED));
    let mut bobs = e.connect(&bob.token, table).await;
    let names = |here: TableHere| here.people.into_iter().map(|p| p.name).collect::<Vec<_>>();
    assert_eq!(names(bobs.here().await), ["Alice", "Bob"]);
    // And the other way round: nobody's name is told any more.
    e.names_program(e.game, Some(app.installation.app_id)).await;
    drop(alices);
    let mut alices = e.connect(&alice.token, table).await;
    assert_eq!(names(alices.here().await), ["Guest 2"]);
    bobs.ends("afresh").await;
    let mut bobs = e.connect(&bob.token, table).await;
    assert_eq!(names(bobs.here().await), ["Guest 2", "Guest 1"]);
    assert_eq!(b, 1);
}

/// Its line was gone, and nobody moved meanwhile: it's told who sits at every table all the same,
/// before anything else. It can tell by itself that its line is dead, also with nobody there.
#[sqlx::test(migrations = "./migrations")]
async fn a_program_that_comes_back_hears_who_is_at_every_table(pool: PgPool) {
    let config = Config {
        game_table_ping: Duration::from_millis(100),
        ..Config::default()
    };
    let e = Evening::with(pool, config).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let app = e.program_of(e.game, "com.example.pong", &alice).await;
    let mut program = e.program(&app.token).await;
    assert_eq!(program.comes().await, []);
    // Asked for a sign of life again and again, though it serves nobody yet.
    for _ in 0..3 {
        let next = tokio::time::timeout(T, program.ws.next()).await;
        let next = next.expect("asked in time").unwrap().unwrap();
        assert!(matches!(next, Message::Ping(_)), "{next:?}");
    }
    let (mut bobs, b) = e.plays(&bob).await;
    let first = program.here().await;
    let elsewhere = insert_channel(&e.c.pool, e.c.s.ws_a, "elsewhere", "public").await;
    let (mut alices, a) = e.plays_in(&alice, elsewhere).await;
    let second = program.here().await;
    for _ in 0..3 {
        drop(program);
        for (page, table) in [(&mut bobs, 1), (&mut alices, 2)] {
            sees_program(page, false, &format!("it's gone from {table}")).await;
            // Said while it's away or on its way: never before who is there.
            page.sends(say(PROGRAM, "1")).await;
        }
        program = e.program(&app.token).await;
        bobs.sends(say(PROGRAM, "2")).await;
        let mut there = program.comes().await;
        there.sort();
        let mut right = [(first.0, vec![(b, None)]), (second.0, vec![(a, None)])];
        right.sort();
        assert_eq!(there, right);
        for page in [&mut bobs, &mut alices] {
            sees_program(page, true, "it's back").await;
        }
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_later_connection_takes_the_place_of_the_first(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let app = e.program_of(e.game, "com.example.pong", &alice).await;
    let (mut bobs, b) = e.plays(&bob).await;
    let mut first = e.program(&app.token).await;
    let there = first.comes().await;
    let mut second = e.program(&app.token).await;
    assert_eq!(
        second.comes().await,
        there,
        "the same table by the same name"
    );
    loop {
        match first.next(T).await.unwrap() {
            Ok(word) => assert!(matches!(word, ProgramHears::Gone { .. }), "{word:?}"),
            Err(code) => break assert_eq!(code, Some(bot_close::REPLACED)),
        }
    }
    bobs.sends(say(PROGRAM, "1")).await;
    assert_eq!(second.hears().await, heard(there[0].0, b, json!(1)));
}

/// Somebody owns many communities and adds a program to each. They get so many places, and
/// another owner's program still connects. It's the same with YAPP's own bots, which have places
/// of their own.
#[sqlx::test(migrations = "./migrations")]
async fn no_owner_takes_the_places_of_others(pool: PgPool) {
    let e = Evening::new(pool).await;
    let alice = e.player("alice").await;
    let app = e.program_of(e.game, "com.example.pong", &alice).await;
    let owner: Uuid = sqlx::query_scalar(
        "SELECT user_id FROM memberships WHERE workspace_id = $1 AND role = 'owner'",
    )
    .bind(app.installation.workspace_id.as_uuid())
    .fetch_one(&e.c.pool)
    .await
    .unwrap();
    let tables = &e.c.srv.state().tables;
    let fills = |official, owner| {
        let whose = WhoseProgram { official, owner };
        let another = || Served {
            app: AppId::new(),
            workspace: WorkspaceId::new(),
        };
        let places = std::iter::from_fn(|| tables.place_for(another(), whose));
        places.take(1000).collect::<Vec<_>>()
    };
    let (owner, somebody) = (UserId::from_uuid(owner), UserId::new());
    for (official, limits) in [(false, OTHERS), (true, OURS)] {
        if official {
            sqlx::query(
                "UPDATE apps SET official = true, developer_id = NULL, \
                     manifest_id = 'yapp.pong' WHERE id = $1",
            )
            .bind(app.installation.app_id.as_uuid())
            .execute(&e.c.pool)
            .await
            .unwrap();
        }
        // The other kind is full, and somebody else has all they get of this one.
        let mut others = Vec::new();
        for _ in 0..100 {
            others.extend(fills(!official, UserId::new()));
        }
        let theirs = fills(official, somebody);
        assert_eq!(theirs.len(), limits.of_an_owner);
        let program = e.program(&app.token).await;
        // The community's own owner has all theirs now.
        let mine = fills(official, owner);
        assert_eq!(mine.len(), limits.of_an_owner - 1);
        assert_eq!(e.try_program(&app.token).await.err(), Some(429));
        drop((program, others, theirs, mine));
    }
}

/// A program may take its time to be looked at. Whoever changes something about another app, or
/// about a person who has nothing to do with it, doesn't wait for that.
#[sqlx::test(migrations = "./migrations")]
async fn a_change_waits_for_no_program_it_has_nothing_to_do_with(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob, carol) = (
        e.player("alice").await,
        e.player("bob").await,
        e.player("carol").await,
    );
    let app = e.program_of(e.game, "com.example.pong", &alice).await;
    let mut program = e.program(&app.token).await;
    program.comes().await;
    let chess = a_game(&e.c, "Chess").await;
    let manifest = manifest_for("com.example.chess", "1.0.0", GAMES, "");
    let r = e.c.register(&carol.token, &manifest).await;
    let id = r.json::<RegisterAppResponse>().await.unwrap().app.id;
    let r =
        e.c.install(&carol.token, e.c.s.ws_b, id, "1.0.0", GAMES)
            .await;
    let other: InstallAppResponse = r.json().await.unwrap();
    e.names_program(chess, Some(id)).await;
    let state = e.c.srv.state();
    let its = state.tables.programs().pop().unwrap();
    let looking = its.looking.lock().await;
    let soon = Duration::from_secs(5);
    for (whose, why) in [
        (Whose::App(other.installation.app_id), "another app"),
        (Whose::Installation(other.installation.id), "one of it"),
        (Whose::Keeper(bob.user, None), "somebody without a bot"),
        (Whose::Keeper(carol.user, None), "another bot's keeper"),
    ] {
        let done = tokio::time::timeout(soon, yapp_server::apps::changed(state, whose)).await;
        assert!(done.is_ok(), "{why}");
    }
    for (whose, why) in [
        (Whose::App(app.installation.app_id), "the app"),
        (Whose::Installation(app.installation.id), "it"),
        (Whose::Keeper(alice.user, None), "its keeper"),
    ] {
        let done = tokio::time::timeout(QUIET, yapp_server::apps::changed(state, whose)).await;
        assert!(done.is_err(), "{why}");
    }
    drop(looking);
}

// ---- who somebody is --------------------------------------------------------------------

/// All it ever hears, from its first word on: seats, and numbers that lead nowhere.
#[sqlx::test(migrations = "./migrations")]
async fn a_program_never_learns_who_somebody_is(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let app = e.program_of(e.game, "com.example.pong", &alice).await;
    let (ws, id) = (e.c.s.ws_a, app.installation.app_id);
    e.says_yes(&bob, ws, id).await;
    let mut program = e.program(&app.token).await;
    program.comes().await;
    let seat = e.sits(&bob, e.general).await;
    let mut bobs = e.connect(&bob.token, seat.table.unwrap()).await;
    bobs.here().await;
    let (table, people) = program.here().await;
    let player = people[0].1.expect("he said yes");
    assert_eq!(player.as_uuid().get_version_num(), 4, "not when he did");
    assert_eq!(
        table.as_uuid().get_version_num(),
        4,
        "nor when they sat down"
    );
    let table = e.sits(&alice, e.general).await.table.unwrap();
    let mut alices = e.connect(&alice.token, table).await;
    let (_, people) = program.here().await;
    assert_eq!(people[1].1, None, "a guest");
    // Nor does either page, which would tell it: only their apps know, as from the row above
    // the chat.
    for page in [&mut bobs, &mut alices] {
        let here = sees_program(page, true, "it's there").await;
        let names: Vec<_> = here.people.iter().map(|p| p.name.clone()).collect();
        assert!(names.iter().all(|n| n.starts_with("Guest ")), "{names:?}");
    }
    bobs.sends(say(PROGRAM, "1")).await;
    program.hears().await;
    let secrets = [
        alice.user.to_string(),
        bob.user.to_string(),
        "alice".into(),
        "bob".into(),
        "general".into(),
        "example".into(),
        e.general.to_string(),
        ws.to_string(),
        e.game.to_string(),
        app.installation.bot.id.to_string(),
        seat.table.unwrap().to_string(),
    ];
    let all = program.all.to_lowercase();
    for secret in secrets {
        assert!(
            !all.contains(&secret),
            "{secret} is in what it heard: {all}"
        );
    }
}

/// Two apps, and two communities with the same app: four lists nobody can put together.
#[sqlx::test(migrations = "./migrations")]
async fn a_number_is_for_one_person_one_app_and_one_community(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob, carol) = (
        e.player("alice").await,
        e.player("bob").await,
        e.player("carol").await,
    );
    add_member(&e.c.pool, e.c.s.ws_b, bob.user, "member").await;
    let pong = e.program_of(e.game, "com.example.pong", &alice).await;
    let chess = Evening {
        game: a_game(&e.c, "Chess").await,
        ..e
    };
    let e = &chess;
    let chess_app = e.program_of(e.game, "com.example.chess", &alice).await;
    let (pong_id, chess_id) = (pong.installation.app_id, chess_app.installation.app_id);
    let r =
        e.c.patch_app(&alice.token, pong_id, json!({ "shared": true }))
            .await;
    assert_eq!(r.status(), StatusCode::OK);
    let r =
        e.c.install(&carol.token, e.c.s.ws_b, pong_id, "1.0.0", GAMES)
            .await;
    assert_eq!(r.status(), StatusCode::OK);
    let (a, b) = (e.c.s.ws_a, e.c.s.ws_b);
    let first = e.says_yes(&bob, a, pong_id).await;
    assert_eq!(
        (first.workspace_id, first.app_id, &*first.name),
        (a, pong_id, "Poll")
    );
    assert_eq!(e.says_yes(&bob, a, pong_id).await, first, "once is enough");
    e.says_yes(&bob, a, chess_id).await;
    e.says_yes(&bob, b, pong_id).await;
    e.says_yes(&alice, a, pong_id).await;
    assert_eq!(e.known_to(&bob).await.len(), 3);
    assert_eq!(e.known_to(&carol).await, []);
    let numbers: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM game_players")
        .fetch_all(&e.c.pool)
        .await
        .unwrap();
    assert_eq!(numbers.iter().collect::<HashSet<_>>().len(), 4);

    // Not to an app that isn't there, that has no game or no right, or from outside.
    let other =
        e.c.bot_app(&alice.token, "com.example.other", GAMES, "")
            .await;
    let other = other.installation.app_id;
    for (who, ws, app, why) in [
        (&bob, a, other, "no game has it"),
        (&bob, b, chess_id, "not added there"),
        (&carol, a, pong_id, "she isn't in that community"),
        (&bob, a, AppId::new(), "no such app"),
    ] {
        let r = e.player_at(Method::PUT, &who.token, ws, app).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND, "{why}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_takes_it_back_is_somebody_new(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let app = e.program_of(e.game, "com.example.pong", &alice).await;
    let (ws, id) = (e.c.s.ws_a, app.installation.app_id);
    e.says_yes(&bob, ws, id).await;
    let mut program = e.program(&app.token).await;
    program.comes().await;
    let (mut bobs, seat) = e.plays(&bob).await;
    let (table, people) = program.here().await;
    let player = people[0].1.expect("he said yes");

    // He gets up, or the program would know the seat by the number. It's told as he's told.
    e.takes_back(&bob, ws, id).await;
    assert_eq!(
        bobs.ends("he got up").await,
        Some(table_close::NOT_YOUR_SEAT)
    );
    let (mut gone, mut forget) = (false, false);
    while !(gone && forget) {
        match program.hears().await {
            ProgramHears::Gone { table: which } => gone = which == table,
            ProgramHears::Forget { player: who } => forget = who == player,
            ProgramHears::Here { people, .. } => assert!(people.is_empty()),
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(e.known_to(&bob).await, []);
    let (mut bobs, again) = e.plays(&bob).await;
    assert_eq!(
        (again, program.here().await.1),
        (seat, vec![(seat, None)]),
        "a guest"
    );
    // Told until it says it did, also when it was away meanwhile.
    drop(program);
    sees_program(&mut bobs, false, "it's off").await;
    let mut program = e.program(&app.token).await;
    let told = async |program: &mut Program| loop {
        match program.next(Duration::from_millis(1500)).await {
            Some(Ok(ProgramHears::Forget { player })) => return Some(player),
            Some(Ok(_)) => {}
            Some(Err(code)) => panic!("closed with {code:?}"),
            None => return None,
        }
    };
    assert_eq!(told(&mut program).await, Some(player));
    assert_eq!(told(&mut program).await, None, "once a connection");
    program
        .sends(json!({ "forgot": { "player": player } }))
        .await;
    // One it wasn't told of is nobody's business.
    let made_up = GamePlayerId::random();
    program
        .sends(json!({ "forgot": { "player": made_up } }))
        .await;
    let left = async || -> i64 {
        let left = sqlx::query_scalar("SELECT count(*) FROM game_players_to_forget");
        left.fetch_one(&e.c.pool).await.unwrap()
    };
    assert!(comes_true(async || left().await == 0).await, "it was heard");

    // Another yes is another number. One that no program ever heard needn't be forgotten.
    e.says_yes(&bob, ws, id).await;
    e.takes_back(&bob, ws, id).await;
    assert_eq!(left().await, 0);
    e.says_yes(&bob, ws, id).await;
    drop(bobs);
    let (_bobs, seat) = e.plays(&bob).await;
    loop {
        let ProgramHears::Here { people, .. } = program.hears().await else {
            continue;
        };
        if let Some(number) = people.first().and_then(|p| p.player) {
            assert_eq!(people[0].seat, seat);
            break assert_ne!(number, player);
        }
    }
}

/// Asking for the same seat again at that very moment doesn't keep them there, and once the
/// program is to forget their number it doesn't hear it again.
#[sqlx::test(migrations = "./migrations")]
async fn whoever_sits_down_again_as_they_take_it_back_is_somebody_new_too(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let app = e.program_of(e.game, "com.example.pong", &alice).await;
    let (ws, id) = (e.c.s.ws_a, app.installation.app_id);
    e.says_yes(&bob, ws, id).await;
    let mut program = e.program(&app.token).await;
    program.comes().await;
    let (mut bobs, _) = e.plays(&bob).await;
    let number = program.here().await.1[0].1.expect("he said yes");
    let session: Uuid = sqlx::query_scalar("SELECT id FROM sessions WHERE user_id = $1")
        .bind(bob.user.as_uuid())
        .fetch_one(&e.c.pool)
        .await
        .unwrap();

    // His number is gone, and which game he sits at can't be read for a moment.
    let mut holds_up = e.c.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE games IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *holds_up)
        .await
        .unwrap();
    let again = async {
        let gone = comes_true(async || {
            let left = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM game_players");
            left.fetch_one(&e.c.pool).await.unwrap() == 0
        });
        assert!(gone.await);
        tokio::time::sleep(QUIET).await;
        let hub = &e.c.srv.state().hub;
        let game = SeatGameDto {
            id: e.game,
            name: GameLabel::parse("Pong").unwrap(),
            kind: GameKind::Web,
            places: None,
        };
        let (session, turn) = (SessionId::from_uuid(session), hub.game_turn());
        let same = WantedTable::One(None);
        hub.sit_at_table(bob.user, session, e.general, game, turn, same)
            .unwrap();
        holds_up.rollback().await.unwrap();
    };
    tokio::join!(e.takes_back(&bob, ws, id), again);
    let code = bobs.ends("he got up").await;
    assert_eq!(code, Some(table_close::NOT_YOUR_SEAT));
    let _bobs = e.plays(&bob).await;
    let mut forget = false;
    while let Some(word) = program.next(Duration::from_millis(1500)).await {
        match word.unwrap() {
            ProgramHears::Forget { player } => forget |= player == number,
            ProgramHears::Here { people, .. } if forget => {
                assert!(people.iter().all(|p| p.player.is_none()));
            }
            _ => {}
        }
    }
    assert!(forget);
}

/// A yes said at the table would tell the program who the guest there was all along.
#[sqlx::test(migrations = "./migrations")]
async fn a_yes_counts_from_when_they_next_sit_down(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let app = e.program_of(e.game, "com.example.pong", &alice).await;
    let mut program = e.program(&app.token).await;
    program.comes().await;
    let (bobs, seat) = e.plays(&bob).await;
    let (_, guest) = program.here().await;
    assert_eq!(guest, [(seat, None)]);
    e.says_yes(&bob, e.c.s.ws_a, app.installation.app_id).await;
    // His page comes in afresh, and his app asks for the same seat again.
    drop(bobs);
    assert!(matches!(program.hears().await, ProgramHears::Gone { .. }));
    let (mut bobs, same) = e.plays(&bob).await;
    assert_eq!(
        (same, program.here().await.1),
        (seat, guest),
        "still a guest"
    );
    let told: bool = sqlx::query_scalar("SELECT told FROM game_players")
        .fetch_one(&e.c.pool)
        .await
        .unwrap();
    assert!(!told);
    // He gets up and sits down again.
    e.gets_up(&bob).await;
    bobs.ends("he got up").await;
    assert!(matches!(program.hears().await, ProgramHears::Gone { .. }));
    let _bobs = e.plays(&bob).await;
    assert!(program.here().await.1[0].1.is_some());
}

/// Two apps in two communities that are told in the same moment could tell that it was one
/// person. Each hears of it at a moment of its own, and of the person nothing more at once.
#[sqlx::test(migrations = "./migrations")]
async fn a_deleted_accounts_apps_are_told_at_moments_of_their_own(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let app = e.program_of(e.game, "com.example.pong", &alice).await;
    let chess = a_game(&e.c, "Chess").await;
    let other = e.program_of(chess, "com.example.chess", &alice).await;
    let ws = e.c.s.ws_a;
    e.says_yes(&bob, ws, app.installation.app_id).await;
    e.says_yes(&bob, ws, other.installation.app_id).await;
    let mut program = e.program(&app.token).await;
    program.comes().await;
    let (_bobs, _) = e.plays(&bob).await;
    let number = program.here().await.1[0].1.unwrap();
    e.sql(
        "UPDATE game_players SET told = true WHERE user_id = $1",
        bob.user,
    )
    .await;
    e.sql(
        "INSERT INTO account_deletions (user_id, requested_at, delete_messages) \
         VALUES ($1, now() - interval '100 days', false)",
        bob.user,
    )
    .await;
    yapp_server::account::deletion::round(e.c.srv.state())
        .await
        .unwrap();
    // The table is gone at once. Not why.
    assert!(matches!(program.hears().await, ProgramHears::Gone { .. }));
    let next = program.next(Duration::from_millis(1500)).await;
    assert_eq!(next, None, "it's told later");
    let waits: Vec<f64> = sqlx::query_scalar(
        "SELECT extract(epoch FROM tell_at - now())::float8 FROM game_players_to_forget",
    )
    .fetch_all(&e.c.pool)
    .await
    .unwrap();
    assert_eq!(waits.len(), 2);
    let week = 7.0 * 24.0 * 3600.0;
    assert!(
        waits.iter().all(|wait| (1.0..=week).contains(wait)),
        "{waits:?}"
    );
    assert!((waits[0] - waits[1]).abs() > 0.001, "{waits:?}");
    // Its moment comes.
    sqlx::query("UPDATE game_players_to_forget SET tell_at = now()")
        .execute(&e.c.pool)
        .await
        .unwrap();
    assert_eq!(
        program.hears().await,
        ProgramHears::Forget { player: number }
    );
}

/// One that never says it forgot is asked for thirty days.
#[sqlx::test(migrations = "./migrations")]
async fn an_answer_that_never_comes_isnt_waited_for_forever(pool: PgPool) {
    let e = Evening::new(pool).await;
    let alice = e.player("alice").await;
    let app = e.program_of(e.game, "com.example.pong", &alice).await;
    let [old, new] = [(); 2].map(|()| GamePlayerId::random());
    for (player, days) in [(old, 30), (new, 29)] {
        sqlx::query(
            "INSERT INTO game_players_to_forget (player_id, installation_id, tell_at) \
             VALUES ($1, $2, now() - make_interval(days => $3))",
        )
        .bind(player.as_uuid())
        .bind(app.installation.id.as_uuid())
        .bind(days)
        .execute(&e.c.pool)
        .await
        .unwrap();
    }
    let gone = yapp_server::games::players::sweep(&e.c.pool).await.unwrap();
    assert_eq!(gone, 1);
    let left: Vec<Uuid> = sqlx::query_scalar("SELECT player_id FROM game_players_to_forget")
        .fetch_all(&e.c.pool)
        .await
        .unwrap();
    assert_eq!(left, [new.as_uuid()]);
}

/// From outside the community too, and with the account.
#[sqlx::test(migrations = "./migrations")]
async fn a_number_goes_with_the_account_and_with_the_app(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let app = e.program_of(e.game, "com.example.pong", &alice).await;
    let (ws, id) = (e.c.s.ws_a, app.installation.app_id);
    let count = async |table: &'static str| -> i64 {
        let sql = match table {
            "players" => "SELECT count(*) FROM game_players",
            _ => "SELECT count(*) FROM game_players_to_forget",
        };
        sqlx::query_scalar(sql).fetch_one(&e.c.pool).await.unwrap()
    };
    e.says_yes(&bob, ws, id).await;
    e.says_yes(&alice, ws, id).await;
    e.sql("DELETE FROM memberships WHERE user_id = $1", bob.user)
        .await;
    assert_eq!(
        e.known_to(&bob).await.len(),
        1,
        "he left, and it still knows him"
    );
    e.takes_back(&bob, ws, id).await;
    assert_eq!((count("players").await, count("to forget").await), (1, 0));

    // Alice sits down, so the program may have heard of her.
    let (_alices, _) = e.plays(&alice).await;
    let r = e.c.act(&alice.token, app.installation.id, "disable").await;
    assert_eq!(r.status(), StatusCode::OK);
    e.takes_back(&alice, ws, id).await;
    assert_eq!((count("players").await, count("to forget").await), (0, 1));
    let url = format!("/v1/installations/{}", app.installation.id);
    let out = e.c.http.delete(e.c.url(&url)).bearer_auth(&alice.token);
    assert!(out.send().await.unwrap().status().is_success());
    assert_eq!(count("to forget").await, 0, "nobody is left to tell");
}

/// Such an app would keep what a game's page stores in one place, evening after evening, so the
/// program would know its guests again. It isn't offered the game, and gets no seat at it.
#[sqlx::test(migrations = "./migrations")]
async fn an_app_that_doesnt_know_programs_finds_none_of_it(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let listed = async |features: &str| {
        let asks = e.c.http.get(e.c.url("/v1/games")).bearer_auth(&bob.token);
        let r = asks.header("Yapp-Features", features).send().await.unwrap();
        r.json::<GameListResponse>().await.unwrap().games
    };
    let sits = async |features: &str| {
        let asks = e.c.http.put(e.c.url("/v1/games/seat"));
        let asks = asks.bearer_auth(&bob.token);
        let asks = asks.header("Yapp-Features", features);
        let place = json!({ "channel_id": e.general, "game_id": e.game });
        asks.json(&place).send().await.unwrap().status()
    };
    let (old, new) = ("games.v1", "games.v1,games.program.v1");
    let together = "games.together.v1,games.table.v1";
    assert_eq!(listed(old).await[0].program, None);
    assert_eq!(sits(together).await, StatusCode::OK);
    let app = e.program_of(e.game, "com.example.pong", &alice).await;
    assert_eq!(listed(old).await, []);
    assert_eq!(sits(together).await, StatusCode::NOT_FOUND);
    let app = Some(app.installation.app_id);
    assert_eq!(listed(new).await[0].program, app);
    assert_eq!(sits(&APP.join(",")).await, StatusCode::OK);
    let r = e.c.get(&bob.token, "/v1/games/players").await;
    let unknown = e.c.get(&bob.token, "/v1/nothing/here").await;
    assert_eq!(r.status(), unknown.status());
    assert_eq!(error_code(r).await, error_code(unknown).await);
}

// ---- limits -----------------------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn a_program_says_words_of_ours_and_only_so_long(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let app = e.program_of(e.game, "com.example.pong", &alice).await;
    let (mut bobs, _) = e.plays(&bob).await;
    let mut program = e.program(&app.token).await;
    let table = program.comes().await[0].0;
    let longest = "x".repeat(LONGEST_HEARD - 2);
    // As any language writes it, with room between the signs.
    let word = format!(
        r#" {{ "say" : {{ "to": {{"seat": 1}}, "table": "{table}", "m": "{longest}" }} }} "#
    );
    program.ws.send(Message::Text(word.into())).await.unwrap();
    let line = bobs.hears().await;
    assert_eq!(
        line.len(),
        r#"{"say":{"from":"program","m":}}"#.len() + LONGEST_HEARD
    );
    let odd = [
        says(table, json!("all"), &format!("{longest}x")).to_string(),
        says(table, json!("program"), "x").to_string(),
        json!({ "say": { "table": table, "to": "all" } }).to_string(),
        json!({ "say": { "table": table, "to": "all", "m": 1, "name": 1 } }).to_string(),
        json!({ "say": { "table": e.general, "to": "all" }, "now": 1 }).to_string(),
        "[1,\n2]".into(),
        "hello".into(),
    ];
    for word in odd {
        let mut program = e.program(&app.token).await;
        program.comes().await;
        let short: String = word.chars().take(60).collect();
        program.ws.send(Message::Text(word.into())).await.unwrap();
        let code = program.is_closed(&short).await;
        assert_eq!(code, Some(close::BAD_FRAME), "{short}");
    }
    while let Some(line) = bobs.next(QUIET).await {
        assert!(
            TableHere::read(&line.unwrap()).is_some(),
            "none of it arrived"
        );
    }
}

/// Everything it sends is counted before it's looked at, whatever it says.
#[sqlx::test(migrations = "./migrations")]
async fn a_program_that_says_too_much_is_read_more_slowly(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let app = e.program_of(e.game, "com.example.pong", &alice).await;
    let (mut bobs, _) = e.plays(&bob).await;
    let mut program = e.program(&app.token).await;
    let table = program.comes().await[0].0;
    let made_up = json!({ "forgot": { "player": GamePlayerId::random() } });
    let start = Instant::now();
    for _ in 0..1800 {
        program.sends(made_up.clone()).await;
    }
    program.sends(says(table, json!("all"), "x")).await;
    assert_eq!(bobs.hears().await, r#"{"say":{"from":"program","m":"x"}}"#);
    let took = start.elapsed();
    assert!(took > Duration::from_millis(1900), "{took:?}");
}

/// Too much waits for it: it's out, and the players go on.
#[sqlx::test(migrations = "./migrations")]
async fn a_program_with_a_dead_line_holds_up_nobody(pool: PgPool) {
    let config = Config {
        send_timeout: Duration::from_secs(60),
        ..Config::default()
    };
    let e = Evening::with(pool, config).await;
    let (alice, bob) = (e.player("alice").await, e.player("bob").await);
    let app = e.program_of(e.game, "com.example.pong", &alice).await;
    let mut seats = Vec::new();
    for n in 0..8 {
        let next = e.newcomer(&format!("p{n}")).await;
        seats.push((e.plays(&next).await.0, next));
    }
    let (mut alices, _) = e.plays(&alice).await;
    let (mut bobs, b) = e.plays(&bob).await;
    let mut program = e.program(&app.token).await;
    program.comes().await;
    sees_program(&mut alices, true, "it came").await;
    // From here on it reads nothing.
    let large = long(LONGEST_SAY);
    let talks = seats.into_iter().map(|(mut table, player)| {
        let line = say(PROGRAM, &large);
        async move {
            for _ in 0..60 {
                table.sends(line.clone()).await;
            }
            (table, player)
        }
    });
    let talks = tokio::spawn(futures_util::future::join_all(talks.collect::<Vec<_>>()));
    // Alice may be told that it's out before what bob said last.
    let mut told = false;
    let gone = async {
        while !e.c.srv.state().tables.programs().is_empty() {
            let asked = Instant::now();
            bobs.sends(say(LEAD, "1")).await;
            bobs.sends(say(ALL, "1")).await;
            loop {
                let line = alices.next(T).await.expect("nothing came");
                let line = line.expect("closed");
                if line == said(b, "1") {
                    break;
                }
                told |= TableHere::read(&line).is_some_and(|here| !here.program);
            }
            assert!(
                asked.elapsed() < Duration::from_secs(1),
                "{:?}",
                asked.elapsed()
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::time::timeout(T * 2, gone).await.expect("it's out");
    if !told {
        sees_program(&mut alices, false, "it's out").await;
    }
    talks.abort();
}

#[sqlx::test(migrations = "./migrations")]
async fn what_a_program_and_its_players_say_is_in_no_log(pool: PgPool) {
    let kept = Kept::default();
    let writer = kept.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(move || writer.clone())
        .finish();
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::new());
    let _here = tracing::subscriber::set_default(subscriber);
    let playing = async {
        let e = Evening::new(pool).await;
        let (alice, bob) = (e.player("alice").await, e.player("bob").await);
        let app = e.program_of(e.game, "com.example.pong", &alice).await;
        e.says_yes(&bob, e.c.s.ws_a, app.installation.app_id).await;
        let mut program = e.program(&app.token).await;
        program.comes().await;
        let (mut bobs, _) = e.plays(&bob).await;
        let (table, people) = program.here().await;
        bobs.sends(say(PROGRAM, "\"hunter2\"")).await;
        program.hears().await;
        program.sends(says(table, json!("all"), "hunter3")).await;
        bobs.hears().await;
        program.sends(json!("hunter4")).await;
        program.is_closed("not a word").await;
        (app.token, table, people[0].1.unwrap())
    };
    let (token, table, player) = playing.instrument(tracing::info_span!("a test")).await;
    let said = String::from_utf8(kept.0.lock().unwrap().clone()).unwrap();
    assert!(said.contains("sqlx::query"), "it hears the server: {said}");
    for secret in ["hunter", &table.to_string(), &player.to_string(), &token] {
        assert!(!said.contains(secret), "{secret} is in the log");
    }
}

/// All a program ever hears, as it is on the wire.
#[test]
fn what_a_program_hears_has_no_place_for_a_name() {
    let table = ProgramTableId::random();
    let player = GamePlayerId::random();
    let words: [Word; 5] = [
        ProgramHears::Here {
            table,
            game: GameLabel::parse("Pong").unwrap(),
            people: vec![yapp_protocol::game_program::ProgramPersonDto {
                seat: 3,
                player: Some(player),
            }],
        },
        ProgramHears::Tables(vec![table]),
        ProgramHears::Gone { table },
        heard(table, 3, json!(1)),
        ProgramHears::Forget { player },
    ];
    let written = words.map(|word| serde_json::to_string(&word).unwrap());
    let right = [
        format!(
            r#"{{"here":{{"table":"{table}","game":"Pong","people":[{{"seat":3,"player":"{player}"}}]}}}}"#
        ),
        format!(r#"{{"tables":["{table}"]}}"#),
        format!(r#"{{"gone":{{"table":"{table}"}}}}"#),
        format!(r#"{{"say":{{"table":"{table}","from":3,"m":1}}}}"#),
        format!(r#"{{"forget":{{"player":"{player}"}}}}"#),
    ];
    assert_eq!(written, right);
}
