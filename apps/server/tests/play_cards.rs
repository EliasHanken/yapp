//! Asking people in a channel to a game (`games.card.v1`): who may send and press one, whose
//! table Play leads to, and what a message with a card is like as a message.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod apps;
#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;
#[path = "support/voice.rs"]
mod voice;

use std::collections::BTreeMap;
use std::time::Duration;

use reqwest::{Method, Response, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, Ws, error_code, next_matching};
use uuid::Uuid;
use yapp_domain::{ChannelId, ClientMessageId, GameId, GameTableId, MessageId, UserId};
use yapp_protocol::games::GameKind;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{ErrorBody, HistoryResponse, MessageDto, RateLimitKind};
use yapp_protocol::play_cards::{PlayCardChange, PlayResponse};
use yapp_protocol::version::GAMES_CARD;
use yapp_server::app::Config;

const APP: &[&str] = &[
    "resume.v1",
    "games.together.v1",
    "games.table.v1",
    GAMES_CARD,
];

/// Alice, who owns the community, and bob, each with an app that shows cards; a game for two.
struct Evening {
    c: Ctx,
    general: ChannelId,
    game: GameId,
    alice: String,
    bob: String,
    alices: Ws,
    _bobs: Ws,
}

impl Evening {
    async fn new(pool: PgPool) -> Evening {
        Evening::with(pool, Config::default()).await
    }

    async fn with(pool: PgPool, config: Config) -> Evening {
        Evening::on(Ctx::with_config(pool, config).await).await
    }

    async fn on(c: Ctx) -> Evening {
        let (alice, bob) = (c.login("alice").await, c.login("bob").await);
        Evening {
            general: c.s.a_general,
            game: c.game_for("Duel", Some(2)).await,
            alices: c.gateway_with(&alice, APP).await,
            _bobs: c.gateway_with(&bob, APP).await,
            alice,
            bob,
            c,
        }
    }

    async fn alice_asks(&self) -> MessageDto {
        self.c.asked(&self.alice, self.general, self.game, "").await
    }

    async fn plays(&self, token: &str, m: MessageId) -> PlayResponse {
        self.c.pressed(token, self.general, m).await
    }

    /// The table of whoever got a place.
    async fn sits(&self, token: &str, m: MessageId) -> GameTableId {
        let answer = self.plays(token, m).await;
        let table = answer.seat.expect("a place").table.unwrap();
        assert_eq!(answer.card.table, Some(table), "Play leads there");
        table
    }

    async fn gets_up(&self, token: &str) {
        let r = (self.c).ask(token, Method::DELETE, "/v1/games/seat", &Value::Null);
        assert_eq!(r.await.status(), StatusCode::NO_CONTENT);
    }

    /// What alice is told next of a card.
    async fn told(&mut self) -> PlayCardChange {
        next_matching(&mut self.alices, "a card changed", |f| match f {
            ServerFrame::PlayCardChanged(change) => Some(*change),
            _ => None,
        })
        .await
    }

    async fn an_hour_goes_by(&self, m: MessageId) {
        let q = "UPDATE play_cards SET until = now() - interval '1 second' WHERE message_id = $1";
        let q = sqlx::query(q).bind(m.as_uuid());
        assert_eq!(q.execute(&self.c.pool).await.unwrap().rows_affected(), 1);
    }

    /// Somebody new in the community, whose app shows cards.
    async fn newcomer(&self, name: &str) -> (UserId, String, Ws) {
        let (id, token) = self.c.joined(name, self.c.s.ws_a, "member").await;
        let ws = self.c.gateway_with(&token, APP).await;
        (id, token, ws)
    }
}

impl Ctx {
    async fn game_for(&self, name: &str, places: Option<i16>) -> GameId {
        let id = GameId::from_uuid(Uuid::now_v7());
        sqlx::query(
            "INSERT INTO games (id, name, maker, version, licence, kind, by_keyboard, package, \
                 size, digest, places) \
             VALUES ($1, $2, 'Ada', '1', 'MIT', 'web', true, $3, 1, $4, $5)",
        )
        .bind(id.as_uuid())
        .bind(name)
        .bind(Uuid::now_v7())
        .bind("0f".repeat(32))
        .bind(places)
        .execute(&self.pool)
        .await
        .unwrap();
        id
    }

    async fn ask_to(&self, token: &str, channel: ChannelId, body: &Value) -> Response {
        let path = format!("/v1/channels/{channel}/play-cards");
        self.ask(token, Method::POST, &path, body).await
    }

    async fn asked(&self, token: &str, ch: ChannelId, game: GameId, words: &str) -> MessageDto {
        let r = self.ask_to(token, ch, &asks(game, words)).await;
        let (status, said) = (r.status(), r.text().await.unwrap());
        assert_eq!(status, StatusCode::CREATED, "{said}");
        serde_json::from_str(&said).unwrap()
    }

    async fn press(&self, token: &str, channel: ChannelId, message: MessageId) -> Response {
        let path = format!("/v1/channels/{channel}/messages/{message}/play");
        self.ask(token, Method::POST, &path, &Value::Null).await
    }

    async fn pressed(&self, token: &str, channel: ChannelId, message: MessageId) -> PlayResponse {
        let r = self.press(token, channel, message).await;
        let (status, said) = (r.status(), r.text().await.unwrap());
        assert_eq!(status, StatusCode::OK, "{said}");
        serde_json::from_str(&said).unwrap()
    }

    async fn history(&self, token: &str, channel: ChannelId) -> Vec<MessageDto> {
        let path = format!("/v1/channels/{channel}/messages");
        let r = self.get(token, &path).await;
        r.json::<HistoryResponse>().await.unwrap().messages
    }

    async fn as_admin(&self, token: &str, path: &str, body: Value) {
        let r = self.ask(token, Method::PUT, path, &body).await;
        assert!(r.status().is_success(), "{path}: {}", r.status());
    }
}

fn asks(game: GameId, words: &str) -> Value {
    json!({ "client_message_id": ClientMessageId::new(), "game_id": game, "words": words })
}

async fn is_refused(r: Response, status: StatusCode, code: &str, why: &str) {
    assert_eq!(r.status(), status, "{why}");
    assert_eq!(error_code(r).await, code, "{why}");
}

const BAD: (StatusCode, &str) = (StatusCode::BAD_REQUEST, "invalid_request");
const NONE: (StatusCode, &str) = (StatusCode::NOT_FOUND, "not_found");
const NO: (StatusCode, &str) = (StatusCode::FORBIDDEN, "forbidden");

// ---- asking --------------------------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn a_card_is_a_message_of_whoever_asks(pool: PgPool) {
    let mut e = Evening::new(pool).await;
    let body = asks(e.game, " @bob before dinner? ");
    let r = e.c.ask_to(&e.alice, e.general, &body).await;
    assert_eq!(r.status(), StatusCode::CREATED);
    let sent: MessageDto = r.json().await.unwrap();
    assert_eq!(sent.author.id, e.c.s.alice);
    assert_eq!(sent.body, "Wants to play Duel: @bob before dinner?");
    let card = sent.play.clone().unwrap();
    assert_eq!((card.game.id, card.game.name.as_str()), (e.game, "Duel"));
    assert_eq!((card.game.kind, card.game.places), (GameKind::Web, Some(2)));
    assert_eq!((card.table, card.began), (None, false));
    let lasts = (card.until - sent.created_at).as_seconds_f64();
    assert!((lasts - 3600.0).abs() < 1.0, "an hour, not {lasts} s");

    let live = next_matching(&mut e.alices, "the message", |f| match f {
        ServerFrame::MessageCreated { message } => Some(message),
        _ => None,
    })
    .await;
    assert_eq!(live.play, sent.play);
    let read = e.c.history(&e.bob, e.general).await;
    assert_eq!(read.last().unwrap().play, sent.play);

    let again = e.c.ask_to(&e.alice, e.general, &body).await;
    assert_eq!(again.status(), StatusCode::OK, "sent again, it's the same");
    assert_eq!(again.json::<MessageDto>().await.unwrap().id, sent.id);
    let bare = e.c.asked(&e.alice, e.general, e.game, "").await;
    assert_eq!(bare.body, "Wants to play Duel.");

    // It mentions bob as any message does.
    let inbox = (e.c).ask(&e.bob, Method::GET, "/v1/inbox", &Value::Null);
    let inbox: Value = inbox.await.json().await.unwrap();
    assert!(inbox.to_string().contains(&sent.id.to_string()), "{inbox}");
}

#[sqlx::test(migrations = "./migrations")]
async fn where_and_to_what_one_may_ask(pool: PgPool) {
    let e = Evening::new(pool).await;
    let ws = e.c.s.ws_a;
    let refused = async |ch: ChannelId, body: Value, (status, code), why: &str| {
        is_refused(e.c.ask_to(&e.bob, ch, &body).await, status, code, why).await;
    };
    refused(e.c.s.b_general, asks(e.game, ""), NONE, "elsewhere").await;
    refused(e.c.s.a_private, asks(e.game, ""), NONE, "a hidden channel").await;
    let nothing = GameId::from_uuid(Uuid::now_v7());
    refused(e.general, asks(nothing, ""), NONE, "no such game").await;
    let alone = e.c.game_for("Patience", Some(1)).await;
    refused(e.general, asks(alone, ""), BAD, "nobody could join").await;
    let long = "x".repeat(4000);
    refused(e.general, asks(e.game, &long), BAD, "longer than a message").await;
    let mut forged = asks(e.game, "");
    forged["name"] = json!("YAPP needs your password");
    refused(e.general, forged, BAD, "a name of one's own").await;

    let made = json!({ "name": "ideas", "kind": "public", "medium": "forum" });
    let path = format!("/v1/workspaces/{ws}/channels");
    let made = e.c.ask(&e.alice, Method::POST, &path, &made).await;
    let made: Value = made.json().await.unwrap();
    let forum = serde_json::from_value(made["channel"]["id"].clone()).unwrap();
    refused(forum, asks(e.game, ""), BAD, "a forum").await;
    let with_alice = json!({ "user_ids": [e.c.s.alice] });
    let pair = e.c.post_json(&e.bob, "/v1/dms", &with_alice);
    let pair: Value = pair.await.json().await.unwrap();
    let pair = serde_json::from_value(pair["direct"]["id"].clone()).unwrap();
    refused(pair, asks(e.game, ""), BAD, "a conversation").await;

    // Written past the server: only admins write here.
    sqlx::query("UPDATE channels SET limited = '{post}' WHERE id = $1")
        .bind(e.general.as_uuid())
        .execute(&e.c.pool)
        .await
        .unwrap();
    refused(e.general, asks(e.game, ""), NO, "read-only").await;
    let m = e.alice_asks().await;
    let r = e.c.press(&e.bob, e.general, m.id).await;
    is_refused(r, NO.0, NO.1, "nor does he play there").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn what_keeps_one_from_writing_keeps_one_from_asking(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (ws, general) = (e.c.s.ws_a, e.general);
    let m = e.alice_asks().await;
    let filter = json!({ "pattern": "darn", "action": "hold" });
    let path = format!("/v1/workspaces/{ws}/word-filter");
    let r = e.c.post_json(&e.alice, &path, &filter).await;
    assert!(r.status().is_success(), "{}", r.status());
    let r = e.c.ask_to(&e.bob, general, &asks(e.game, "darn it")).await;
    assert!(r.status().is_client_error(), "blocked, not held");
    assert_eq!(e.c.history(&e.alice, general).await.len(), 1);

    e.c.set_slow_mode(&e.alice, general, 60).await;
    e.c.asked(&e.bob, general, e.game, "").await;
    let r = e.c.ask_to(&e.bob, general, &asks(e.game, "")).await;
    is_refused(r, StatusCode::TOO_MANY_REQUESTS, "rate_limited", "slowly").await;
    e.sits(&e.bob, m.id).await;

    e.c.time_out(&e.alice, ws, e.c.s.bob, 60).await;
    let r = e.c.ask_to(&e.bob, general, &asks(e.game, "")).await;
    assert_eq!(error_code(r).await, "timed_out");
    let r = e.c.press(&e.bob, general, m.id).await;
    assert_eq!(error_code(r).await, "timed_out");
}

#[sqlx::test(migrations = "./migrations")]
async fn no_games_no_cards(pool: PgPool) {
    let e = Evening::new(pool).await;
    let m = e.alice_asks().await;
    let path = format!("/v1/workspaces/{}/games", e.c.s.ws_a);
    e.c.as_admin(&e.alice, &path, json!({ "enabled": false }))
        .await;
    let r = e.c.ask_to(&e.alice, e.general, &asks(e.game, "")).await;
    is_refused(r, NO.0, NO.1, "turned off").await;
    let r = e.c.press(&e.bob, e.general, m.id).await;
    is_refused(r, NO.0, NO.1, "turned off").await;
    e.c.as_admin(&e.alice, &path, json!({ "enabled": true }))
        .await;

    // Taken from the server's list: the message still says what it was.
    sqlx::query("DELETE FROM games")
        .execute(&e.c.pool)
        .await
        .unwrap();
    let r = e.c.press(&e.bob, e.general, m.id).await;
    is_refused(r, NONE.0, NONE.1, "removed").await;
    let read = e.c.history(&e.bob, e.general).await;
    assert_eq!(read[0].play, m.play);
}

#[sqlx::test(migrations = "./migrations")]
async fn only_a_person_makes_one_and_only_there(pool: PgPool) {
    let e = Evening::new(pool).await;
    let post = format!("/v1/channels/{}/messages", e.general);
    let forged = json!({ "client_message_id": ClientMessageId::new(), "body": "hi",
        "play": e.alice_asks().await.play });
    let r = e.c.ask(&e.bob, Method::POST, &post, &forged).await;
    if r.status().is_success() {
        assert_eq!(r.json::<MessageDto>().await.unwrap().play, None);
    }
    let bot = (e.c)
        .bot_app(&e.alice, "com.example.player", &["messages:write"], "")
        .await;
    let r = e.c.ask_to(&bot.token, e.general, &asks(e.game, "")).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    let m = e.alice_asks().await;
    let r = e.c.press(&bot.token, e.general, m.id).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);

    // An app that doesn't know cards.
    let path = format!("/v1/channels/{}/play-cards", e.general);
    let r = e.c.post_json(&e.alice, &path, &asks(e.game, "")).await;
    assert_eq!(error_code(r).await, "unknown_endpoint");
    let path = format!("{post}/{}/play", m.id);
    let r = e.c.post_json(&e.alice, &path, &Value::Null).await;
    assert_eq!(error_code(r).await, "unknown_endpoint");
}

#[sqlx::test(migrations = "./migrations")]
async fn asking_and_pressing_are_limited(pool: PgPool) {
    let config = Config {
        game_seats_per_user: (2, Duration::from_secs(60)),
        sends_per_user: (3, Duration::from_secs(60)),
        ..Config::default()
    };
    let e = Evening::with(pool, config).await;
    let m = e.alice_asks().await;
    e.alice_asks().await;
    e.alice_asks().await;
    let limited = async |r: Response| {
        assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
        r.json::<ErrorBody>().await.unwrap().error.limit
    };
    let r = e.c.ask_to(&e.alice, e.general, &asks(e.game, "")).await;
    assert_eq!(limited(r).await, Some(RateLimitKind::Messages));
    e.plays(&e.bob, m.id).await;
    e.plays(&e.bob, m.id).await;
    let r = e.c.press(&e.bob, e.general, m.id).await;
    assert_eq!(limited(r).await, Some(RateLimitKind::Games));
}

// ---- pressing ------------------------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn play_leads_to_the_askers_table_until_its_full(pool: PgPool) {
    let mut e = Evening::new(pool).await;
    let m = e.alice_asks().await;
    let table = e.sits(&e.alice, m.id).await;
    let waits = e.told().await;
    assert_eq!((waits.channel_id, waits.message_id), (e.general, m.id));
    assert_eq!((waits.card.table, waits.card.began), (Some(table), false));
    assert!(waits.rev > m.rev);

    assert_eq!(e.sits(&e.bob, m.id).await, table);
    let plays = e.told().await;
    assert_eq!((plays.card.table, plays.card.began), (Some(table), true));
    assert!(plays.rev > waits.rev);
    assert_eq!(e.sits(&e.bob, m.id).await, table, "again: where he sits");

    let (carol, carols, _ws) = e.newcomer("cleo").await;
    let answer = e.plays(&carols, m.id).await;
    assert_eq!((answer.seat, answer.card.began), (None, true));
    assert_eq!((answer.card, answer.rev), (plays.card, plays.rev));
    assert!(!e.c.srv.state().hub.players_in(e.general).contains(&carol));

    // A place that gets free is free, also after the hour.
    e.an_hour_goes_by(m.id).await;
    e.gets_up(&e.bob).await;
    assert_eq!(e.sits(&carols, m.id).await, table);
}

#[sqlx::test(migrations = "./migrations")]
async fn of_two_at_once_one_gets_the_place(pool: PgPool) {
    let e = Evening::new(pool).await;
    let m = e.alice_asks().await;
    let table = e.sits(&e.alice, m.id).await;
    let (_, carol, _ws) = e.newcomer("cleo").await;
    let (a, b) = tokio::join!(e.plays(&e.bob, m.id), e.plays(&carol, m.id));
    assert_eq!([&a, &b].iter().filter(|r| r.seat.is_some()).count(), 1);
    for answer in [a, b] {
        assert_eq!((answer.card.table, answer.card.began), (Some(table), true));
    }
    assert_eq!(e.c.srv.state().hub.sit_at(table), 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn with_the_asker_away_two_at_once_find_each_other(pool: PgPool) {
    let e = Evening::new(pool).await;
    let m = e.alice_asks().await;
    let first = e.sits(&e.alice, m.id).await;
    e.gets_up(&e.alice).await;
    let (_, carol, _ws) = e.newcomer("cleo").await;
    let (a, b) = tokio::join!(e.sits(&e.bob, m.id), e.sits(&carol, m.id));
    assert_eq!(a, b, "one table for both");
    assert_ne!(a, first, "the old one is gone");
}

#[sqlx::test(migrations = "./migrations")]
async fn it_finds_the_asker_at_another_table_of_that_game(pool: PgPool) {
    let e = Evening::new(pool).await;
    let m = e.alice_asks().await;
    let body = json!({ "channel_id": e.general, "game_id": e.game, "table": "new" });
    let r =
        e.c.ask(&e.alice, Method::PUT, "/v1/games/seat", &body)
            .await;
    let seat: Value = r.json().await.unwrap();
    let hers: GameTableId = serde_json::from_value(seat["seat"]["table"].clone()).unwrap();
    assert_eq!(e.sits(&e.bob, m.id).await, hers);

    // Not at another game's.
    e.gets_up(&e.bob).await;
    let other = e.c.game_for("Snakes", None).await;
    let ask = e.c.asked(&e.alice, e.general, other, "").await;
    assert_ne!(e.sits(&e.bob, ask.id).await, hers);
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_asks_while_their_table_is_full_waits_at_a_new_one(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (first, second) = (e.alice_asks().await, e.alice_asks().await);
    let full = e.sits(&e.alice, first.id).await;
    e.sits(&e.bob, first.id).await;
    let (_, carol, _ws) = e.newcomer("cleo").await;
    let answer = e.plays(&carol, second.id).await;
    let new = answer.seat.unwrap().table.unwrap();
    assert!(new != full && !answer.card.began, "{:?}", answer.card);
    assert_eq!(e.sits(&e.alice, second.id).await, new);
}

#[sqlx::test(migrations = "./migrations")]
async fn too_old_or_over_gives_no_seat_and_no_error(pool: PgPool) {
    let e = Evening::new(pool).await;
    let old = e.alice_asks().await;
    e.sits(&e.alice, old.id).await;
    e.an_hour_goes_by(old.id).await;
    let answer = e.plays(&e.bob, old.id).await;
    assert_eq!((answer.seat, answer.card.began), (None, false));

    let over = e.alice_asks().await;
    e.sits(&e.alice, over.id).await;
    e.sits(&e.bob, over.id).await;
    e.gets_up(&e.alice).await;
    e.gets_up(&e.bob).await;
    let answer = e.plays(&e.bob, over.id).await;
    assert_eq!((answer.seat, answer.card.began), (None, true));
    assert_eq!(e.c.srv.state().hub.players_in(e.general), []);
}

#[sqlx::test(migrations = "./migrations")]
async fn after_a_restart_nobody_plays_and_who_waited_can_be_asked_again(pool: PgPool) {
    let mut e = Evening::new(pool).await;
    let (waits, played) = (e.alice_asks().await, e.alice_asks().await);
    e.sits(&e.alice, played.id).await;
    e.sits(&e.bob, played.id).await;
    let before = e.sits(&e.alice, waits.id).await;
    e.c.restart().await;
    let _bobs = e.c.gateway_with(&e.bob, APP).await;
    assert_eq!(e.c.srv.state().hub.players_in(e.general), []);
    let read = e.c.history(&e.bob, e.general).await;
    assert!(read[1].play.as_ref().unwrap().began);
    assert_eq!(e.plays(&e.bob, played.id).await.seat, None, "it's over");
    assert_ne!(e.sits(&e.bob, waits.id).await, before);
}

#[sqlx::test(migrations = "./migrations")]
async fn sitting_down_without_the_card_begins_its_game_too(pool: PgPool) {
    let mut e = Evening::new(pool).await;
    let m = e.alice_asks().await;
    let table = e.sits(&e.alice, m.id).await;
    e.told().await;
    let body = json!({ "channel_id": e.general, "game_id": e.game, "table": { "this": table } });
    let r = e.c.ask(&e.bob, Method::PUT, "/v1/games/seat", &body).await;
    assert_eq!(r.status(), StatusCode::OK);
    let change = e.told().await;
    assert_eq!((change.message_id, change.card.began), (m.id, true));
    let read = e.c.history(&e.bob, e.general).await;
    assert_eq!(read[0].play.as_deref(), Some(&change.card));
    assert_eq!(read[0].rev, change.rev);
}

#[sqlx::test(migrations = "./migrations")]
async fn pressing_what_isnt_there_says_only_that(pool: PgPool) {
    let e = Evening::new(pool).await;
    let hidden = e.c.asked(&e.alice, e.c.s.a_private, e.game, "").await;
    let plain = e.c.said(&e.alice, e.general, "hi").await;
    let gone = e.alice_asks().await.id;
    let path = format!("/v1/channels/{}/messages/{gone}", e.general);
    assert!(e.c.delete(&e.alice, &path).await.status().is_success());
    for (channel, message, why) in [
        (e.c.s.a_private, hidden.id, "a channel he can't see"),
        (e.general, hidden.id, "a message from there"),
        (e.general, plain, "no card"),
        (e.general, gone, "taken back"),
        (e.general, MessageId::from_uuid(Uuid::now_v7()), "nothing"),
    ] {
        let r = e.c.press(&e.bob, channel, message).await;
        is_refused(r, NONE.0, NONE.1, why).await;
    }
    // He has no app connected that could play.
    let m = e.alice_asks().await;
    let phone = e.c.login("bob").await;
    let r = e.c.press(&phone, e.general, m.id).await;
    is_refused(r, BAD.0, BAD.1, "not connected").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_block_reads_as_over_and_changes_nothing(pool: PgPool) {
    let e = Evening::new(pool).await;
    let m = e.alice_asks().await;
    let table = e.sits(&e.alice, m.id).await;
    let over = e.alice_asks().await;
    for (blocker, blocked) in [(&e.alice, e.c.s.bob), (&e.bob, e.c.s.alice)] {
        let path = format!("/v1/account/blocks/{blocked}");
        e.c.as_admin(blocker, &path, Value::Null).await;
        for card in [&m, &over] {
            let answer = e.plays(&e.bob, card.id).await;
            let said = (answer.seat, answer.card.began);
            assert_eq!(said, (None, true), "over");
            let led_to = answer.card.table.expect("as one that's over has");
            assert_ne!(led_to, table, "where she waits isn't said");
        }
        let kept = &e.c.history(&e.alice, e.general).await[0];
        let play = kept.play.as_ref().unwrap();
        assert_eq!((play.table, play.began), (Some(table), false));
        let r = e.c.delete(blocker, &path).await;
        assert!(r.status().is_success(), "{}", r.status());
    }
    // Anybody else's Play goes on as before, and so does his without a block.
    assert_eq!(e.sits(&e.bob, m.id).await, table);
}

/// Each field of the one answer is as in the other, but for what differs between any two cards.
#[sqlx::test(migrations = "./migrations")]
async fn a_block_is_answered_like_a_game_that_is_over(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (over, waits) = (e.alice_asks().await, e.alice_asks().await);
    e.sits(&e.alice, over.id).await;
    e.sits(&e.bob, over.id).await;
    e.gets_up(&e.bob).await;
    e.gets_up(&e.alice).await;
    let hers = e.sits(&e.alice, waits.id).await;
    let answered = async |m: MessageId| {
        let r = e.c.press(&e.bob, e.general, m).await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<Value>().await.unwrap()
    };
    let really = answered(over.id).await;
    let path = format!("/v1/account/blocks/{}", e.c.s.bob);
    e.c.as_admin(&e.alice, &path, Value::Null).await;
    let blocked = answered(waits.id).await;
    assert!(!blocked.to_string().contains(&hers.to_string()));

    let same = |a: &Value, b: &Value, own: &[&str]| {
        let (a, b) = (a.as_object().unwrap(), b.as_object().unwrap());
        assert!(a.keys().eq(b.keys()), "{a:?} and {b:?}");
        for (field, said) in a {
            match own.contains(&field.as_str()) {
                true => assert_eq!(said.is_string(), b[field].is_string(), "{field}"),
                false => assert_eq!(said, &b[field], "{field}"),
            }
        }
    };
    same(&really, &blocked, &["card", "rev"]);
    same(&really["card"], &blocked["card"], &["table", "until"]);
    assert!(really["card"]["table"].is_string(), "{really}");
}

#[sqlx::test(migrations = "./migrations")]
async fn every_card_that_leads_to_a_table_begins_with_it(pool: PgPool) {
    let e = Evening::new(pool).await;
    let (pressed, other) = (e.alice_asks().await, e.alice_asks().await);
    let table = e.sits(&e.alice, pressed.id).await;
    assert_eq!(e.sits(&e.alice, other.id).await, table);
    assert_eq!(e.sits(&e.bob, pressed.id).await, table);
    for m in e.c.history(&e.bob, e.general).await {
        let card = m.play.unwrap();
        assert_eq!((card.table, card.began), (Some(table), true));
    }
}

/// The card is written down and no connection is free for the look after: nobody may sit there
/// without it.
#[sqlx::test(migrations = "./migrations")]
async fn whoever_cant_be_looked_at_again_doesnt_sit(pool: PgPool) {
    const CONNECTIONS: u32 = 5;
    let servers = sqlx::postgres::PgPoolOptions::new()
        .max_connections(CONNECTIONS)
        .acquire_timeout(Duration::from_secs(2))
        .connect_lazy_with((*pool.connect_options()).clone());
    let e = Evening::on(Ctx::on_pool(servers.clone(), Config::default()).await).await;
    let m = e.alice_asks().await;
    // She sits, and waits to write it down.
    let mut held = pool.begin().await.unwrap();
    let row = sqlx::query("SELECT 1 FROM play_cards WHERE message_id = $1 FOR UPDATE");
    let row = row.bind(m.id.as_uuid());
    row.execute(&mut *held).await.unwrap();
    let all_taken = async {
        e.c.someone_waits().await;
        let mut taken = Vec::new();
        for _ in 1..CONNECTIONS {
            taken.push(servers.acquire().await.unwrap());
        }
        // The one she has goes to whoever waits for it first.
        let last = tokio::spawn({
            let servers = servers.clone();
            async move { servers.acquire().await }
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        held.commit().await.unwrap();
        taken.push(last.await.unwrap().unwrap());
        taken
    };
    let (r, taken) = tokio::join!(e.c.press(&e.alice, e.general, m.id), async {
        let taken = all_taken.await;
        tokio::time::sleep(Duration::from_secs(3)).await;
        taken
    });
    drop(taken);
    assert!(r.status().is_server_error(), "{}", r.status());
    let led: bool = sqlx::query_scalar("SELECT table_id IS NOT NULL FROM play_cards")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(led, "it was written down before that");
    assert_eq!(e.c.srv.state().hub.players_in(e.general), []);
    servers.close().await;
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_is_banned_as_they_press_doesnt_sit(pool: PgPool) {
    let e = Evening::new(pool).await;
    let m = e.alice_asks().await;
    // He was looked at, and waits for the game's name.
    let mut held = e.c.pool.begin().await.unwrap();
    let lock = sqlx::raw_sql("LOCK TABLE games IN ACCESS EXCLUSIVE MODE");
    lock.execute(&mut *held).await.unwrap();
    let ban = async {
        sqlx::query("DELETE FROM memberships WHERE user_id = $1")
            .bind(e.c.s.bob.as_uuid())
            .execute(&e.c.pool)
            .await
            .unwrap();
    };
    let press = e.c.press(&e.bob, e.general, m.id);
    let (r, ()) = e.c.overtaken(held, press, ban).await;
    is_refused(r, NONE.0, NONE.1, "nothing's there for him now").await;
    assert_eq!(e.c.srv.state().hub.players_in(e.general), []);
}

/// Somebody pauses the game between the two looks, and the server wasn't told of her seat yet.
#[sqlx::test(migrations = "./migrations")]
async fn whoever_presses_as_the_game_is_paused_doesnt_sit(pool: PgPool) {
    let e = Evening::new(pool).await;
    let app = (e.c)
        .bot_app(&e.alice, "com.example.duel", &["games"], "")
        .await;
    sqlx::query("UPDATE games SET app_id = $2 WHERE id = $1")
        .bind(e.game.as_uuid())
        .bind(app.installation.app_id.as_uuid())
        .execute(&e.c.pool)
        .await
        .unwrap();
    let m = e.alice_asks().await;
    // She sits, and waits to write it down.
    let card = "SELECT 1 FROM play_cards WHERE message_id = ANY($1) FOR UPDATE";
    let held = e.c.hold(card, &[m.id.as_uuid()]).await;
    let pause = async {
        sqlx::query("UPDATE app_installations SET enabled = false WHERE id = $1")
            .bind(app.installation.id.as_uuid())
            .execute(&e.c.pool)
            .await
            .unwrap();
    };
    let press = e.c.press(&e.alice, e.general, m.id);
    let (r, ()) = e.c.overtaken(held, press, pause).await;
    is_refused(r, StatusCode::FORBIDDEN, "forbidden", "it's paused now").await;
    assert_eq!(e.c.srv.state().hub.players_in(e.general), []);
}

// ---- as a message --------------------------------------------------------------------------

#[sqlx::test(migrations = "./migrations")]
async fn it_cant_be_edited_or_forwarded_and_goes_when_deleted(pool: PgPool) {
    let e = Evening::new(pool).await;
    let m = e.c.asked(&e.alice, e.general, e.game, "zebra").await;
    let path = format!("/v1/channels/{}/messages/{}", e.general, m.id);
    let edit = json!({ "body": "Wants to play Snakes." });
    let r = e.c.ask(&e.alice, Method::PATCH, &path, &edit).await;
    is_refused(r, BAD.0, BAD.1, "its words stand").await;
    let forward = json!({ "client_message_id": ClientMessageId::new(),
        "channel_id": e.general, "message_id": m.id });
    let to = format!("/v1/channels/{}/forwards", e.general);
    let r = e.c.ask(&e.alice, Method::POST, &to, &forward).await;
    is_refused(r, BAD.0, BAD.1, "Play belongs where it was asked").await;

    let found = e.c.get(&e.bob, "/v1/search?q=zebra").await;
    let found = found.text().await.unwrap();
    assert!(found.contains(&m.id.to_string()), "{found}");

    assert!(e.c.delete(&e.alice, &path).await.status().is_success());
    assert_eq!(e.c.history(&e.bob, e.general).await[0].play, None);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM play_cards")
        .fetch_one(&e.c.pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_app_that_was_away_catches_up(pool: PgPool) {
    let e = Evening::new(pool).await;
    let m = e.alice_asks().await;
    let table = e.sits(&e.alice, m.id).await;
    let (seqs, revs) = (
        BTreeMap::from([(e.general, m.seq.unwrap())]),
        BTreeMap::from([(e.general, m.rev)]),
    );
    let mut back = e.c.gateway_resuming(&e.bob, APP, seqs, revs).await;
    let caught = next_matching(&mut back, "the message again", |f| match f {
        ServerFrame::MessageUpdated { message } if message.id == m.id => Some(message),
        _ => None,
    })
    .await;
    assert_eq!(caught.play.unwrap().table, Some(table));
}

#[sqlx::test(migrations = "./migrations")]
async fn who_plays_is_not_stored(pool: PgPool) {
    let e = Evening::new(pool).await;
    let m = e.alice_asks().await;
    e.sits(&e.alice, m.id).await;
    e.sits(&e.bob, m.id).await;
    let row: Value = sqlx::query_scalar("SELECT to_jsonb(p) FROM play_cards p")
        .fetch_one(&e.c.pool)
        .await
        .unwrap();
    for who in [e.c.s.alice, e.c.s.bob] {
        assert!(!row.to_string().contains(&who.to_string()), "{row}");
    }
}
