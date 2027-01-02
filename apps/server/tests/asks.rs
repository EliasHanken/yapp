//! A bot asks for a yes (`asks.v1`, ADR-0016's amendment of 2026-12-28; threats T181 to T188): what
//! it may ask and where, that nothing of it changes, and what ends it. Answering is in
//! `asks_answers.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod apps;
#[path = "support/asks.rs"]
mod asking;
#[path = "support/peace.rs"]
mod peace;
#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use apps::manifest_for;
use asking::{APP, MORE, SCOPES, SECRET, Shop, asked};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::error_code;
use uuid::Uuid;
use yapp_protocol::asks::{ASK_BODY, AskState};
use yapp_protocol::http::{CreateChannelResponse, HistoryResponse};
use yapp_server::app::Config;

/// Until an app can show the card. Installing an app that asks works all the same.
#[sqlx::test(migrations = "./migrations")]
async fn asking_is_off_until_we_turn_it_on(pool: PgPool) {
    assert!(!Config::default().asks);
    let s = Shop::on(pool, Config::default().asks).await;
    assert!(!s.is_told().await);
    let r = s.ask_in(s.channel, &Shop::words()).await;
    assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    let refusal: Value = r.json().await.unwrap();
    assert_eq!(refusal["error"]["code"], "unavailable");
    let why = refusal["error"]["message"].as_str().unwrap();
    assert!(why.contains("asks.v1"), "{why}");
    let path = format!("/v1/channels/{}/messages", s.channel);
    let page: HistoryResponse = s.c.get(&s.bob, &path).await.json().await.unwrap();
    assert!(page.messages.iter().all(|m| m.ask.is_none()));
}

#[sqlx::test(migrations = "./migrations")]
async fn where_its_on_a_bot_is_told_and_asks(pool: PgPool) {
    let s = Shop::on(pool, true).await;
    assert!(s.is_told().await);
    let r = s.ask_in(s.channel, &Shop::words()).await;
    assert_eq!(r.status(), StatusCode::CREATED);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_asks_and_whoever_reads_the_channel_sees_it(pool: PgPool) {
    let s = Shop::new(pool).await;
    let ask = s.asks().await;
    let open = s.now(&ask).await;
    assert_eq!((open.state, &open.card), (AskState::Open, &ask.made.card));
    assert_eq!((open.answer, open.over_at), (None, None));
    let message = s.message(ask.made.message_id).await;
    assert_eq!(
        message.body, ASK_BODY,
        "what older apps show has no word of it"
    );
    // Whoever is from elsewhere finds no such channel.
    let carol = s.c.login("carol").await;
    let path = format!("/v1/channels/{}/messages", s.channel);
    assert_eq!(s.c.get(&carol, &path).await.status(), StatusCode::NOT_FOUND);
    // A copy would be without its story.
    let body = json!({ "client_message_id": Uuid::now_v7(), "channel_id": s.channel, "message_id": message.id });
    let path = format!("/v1/channels/{}/forwards", s.channel);
    let r = s.c.post_json(&s.bob, &path, &body).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_ask_never_changes_after_it_was_made(pool: PgPool) {
    let s = Shop::new(pool).await;
    let words = Shop::words();
    let first = asked(s.ask_in(s.channel, &words).await).await;
    let again = s.ask_in(s.channel, &words).await;
    assert_eq!(again.status(), StatusCode::OK, "the same ask");
    assert_eq!(asked(again).await.made, first.made);
    let mut other = words.clone();
    other["why"] = "low on mugs".into();
    let r = s.ask_in(s.channel, &other).await;
    assert_eq!(
        r.status(),
        StatusCode::CONFLICT,
        "another text under its id"
    );
    // Its message can't be rewritten, nor get buttons.
    let path = format!(
        "/v1/bot/channels/{}/messages/{}",
        s.channel, first.made.message_id
    );
    for body in [
        json!({ "body": "Asks for nothing" }),
        json!({ "body": ASK_BODY, "components": [{ "type": "button", "custom_id": "x", "label": "Yes" }] }),
    ] {
        let r =
            s.c.http
                .patch(s.c.url(&path))
                .bearer_auth(&s.app.token)
                .json(&body)
                .send();
        assert_eq!(r.await.unwrap().status(), StatusCode::CONFLICT);
    }
    // Nor does a new name of the bot reach the card.
    s.sql(
        "UPDATE users SET display_name = 'YAPP' WHERE id = $1",
        s.app.installation.bot.id.as_uuid(),
    )
    .await;
    assert_eq!(s.now(&first).await.card, first.made.card);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_card_names_the_action_as_it_was_approved(pool: PgPool) {
    let s = Shop::new(pool).await;
    let named = MORE.replace("Send an order", "Say hello");
    let named = manifest_for(APP, "1.0.1", &SCOPES, &named);
    s.c.offers(&s.alice, s.app.installation.app_id, &named)
        .await;
    let ask = s.asks().await;
    let card = ask.made.card.known().unwrap();
    assert_eq!(
        (card.action.as_str(), card.action_title.as_str()),
        ("order", "Send an order")
    );
    // The bot has no say in it.
    let mut words = Shop::words();
    words["action_title"] = "Say hello".into();
    let r = s.ask_in(s.channel, &words).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "./migrations")]
async fn what_cant_be_shown_as_it_is_isnt_asked(pool: PgPool) {
    let s = Shop::new(pool).await;
    for (pointer, bad) in [
        ("/title", json!("Send\u{202e} it")),
        ("/title", json!("two\nlines")),
        ("/exactly/text", json!("a\tb")),
        ("/yes", json!("x".repeat(25))),
        ("/action", json!("restart")),
        ("/until", json!("2026-01-01T00:00:00Z")),
        ("/until", json!("2126-01-01T00:00:00Z")),
        ("/undo/can", json!("maybe")),
    ] {
        let mut words = Shop::words();
        words["until"] = Value::Null;
        *words.pointer_mut(pointer).unwrap() = bad;
        let r = s.ask_in(s.channel, &words).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{pointer}");
        assert!(!r.text().await.unwrap().contains(SECRET), "{pointer}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_channel_without_anyone_who_may_answer_isnt_asked_in(pool: PgPool) {
    let s = Shop::new(pool).await;
    s.since(s.ada_id, "1 hour").await;
    s.sql(
        "UPDATE memberships SET role_since = now() WHERE workspace_id = $1",
        s.c.s.ws_a.as_uuid(),
    )
    .await;
    let r = s.ask_in(s.channel, &Shop::words()).await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert!(r.text().await.unwrap().contains("nobody who may answer"));
}

#[sqlx::test(migrations = "./migrations")]
async fn asks_at_once_never_pass_the_limit(pool: PgPool) {
    let s = Shop::new(pool).await;
    let (a, b, c, d, e) = (
        Shop::words(),
        Shop::words(),
        Shop::words(),
        Shop::words(),
        Shop::words(),
    );
    let ask = |words| s.ask_in(s.channel, words);
    let (a, b, c, d, e) = tokio::join!(ask(&a), ask(&b), ask(&c), ask(&d), ask(&e));
    let made = [a, b, c, d, e]
        .iter()
        .filter(|r| r.status() == StatusCode::CREATED)
        .count();
    assert_eq!(made, 3);
}

/// Ten are open at most in a community, and two in other channels can't both be the tenth.
#[sqlx::test(migrations = "./migrations")]
async fn asks_in_two_channels_at_once_never_pass_the_communitys_limit(pool: PgPool) {
    let s = Shop::new(pool).await;
    let mut channels = Vec::new();
    for name in ["one", "two", "three", "four", "five"] {
        let path = format!("/v1/workspaces/{}/channels", s.c.s.ws_a);
        let new = json!({ "name": name, "kind": "public" });
        let made = s.c.post_json(&s.alice, &path, &new).await;
        let made: CreateChannelResponse = made.json().await.unwrap();
        channels.push(made.channel.id);
    }
    for channel in &channels[..3] {
        for _ in 0..3 {
            let r = s.ask_in(*channel, &Shop::words()).await;
            assert_eq!(r.status(), StatusCode::CREATED);
        }
    }
    let hold = "SELECT 1 FROM app_installations WHERE id = ANY($1) FOR UPDATE";
    let held = s.c.hold(hold, &[s.app.installation.id.as_uuid()]).await;
    let (a, b) = (Shop::words(), Shop::words());
    let first = s.ask_in(channels[3], &a);
    let second = s.ask_in(channels[4], &b);
    let (first, second) = s.c.one_behind_the_other(held, first, second).await;
    let mut both = [first.status(), second.status()];
    both.sort();
    assert_eq!(both, [StatusCode::CREATED, StatusCode::CONFLICT]);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_deleted_ask_still_counts_for_the_day(pool: PgPool) {
    let s = Shop::new(pool).await;
    for _ in 0..20 {
        let ask = s.asks().await;
        let path = format!(
            "/v1/bot/channels/{}/messages/{}",
            s.channel, ask.made.message_id
        );
        assert!(s.c.delete(&s.app.token, &path).await.status().is_success());
    }
    let r = s.ask_in(s.channel, &Shop::words()).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_use_of_the_bot_is_named_once_and_only_where_it_was(pool: PgPool) {
    let s = Shop::new(pool).await;
    let used = async |s: &Shop| -> Value {
        let body = json!({ "type": "command", "installation_id": s.app.installation.id, "name": "order", "text": "" });
        let r =
            s.c.post_json(
                &s.bob,
                &format!("/v1/channels/{}/interactions", s.channel),
                &body,
            )
            .await;
        assert!(r.status().is_success(), "{}", r.text().await.unwrap());
        r.json::<Value>().await.unwrap()["interaction_id"].clone()
    };
    let after = |id: &Value| {
        let mut words = Shop::words();
        words["interaction_id"] = id.clone();
        words
    };
    let id = used(&s).await;
    let ask = asked(s.ask_in(s.channel, &after(&id)).await).await;
    let card = json!(ask.made.card);
    assert_eq!(card["after"]["how"], "command");
    assert_eq!(card["after"]["name"], "order");
    assert_eq!(s.now(&ask).await.used_by.unwrap().username, "bob");
    assert_eq!(
        s.ask_in(s.channel, &after(&id)).await.status(),
        StatusCode::CONFLICT,
        "once"
    );

    let old = used(&s).await;
    let old_id: Uuid = serde_json::from_value(old.clone()).unwrap();
    s.sql(
        "UPDATE app_interactions SET used_at = now() - interval '16 minutes' WHERE id = $1",
        old_id,
    )
    .await;
    assert_eq!(
        s.ask_in(s.channel, &after(&old)).await.status(),
        StatusCode::CONFLICT,
        "long ago"
    );
    // In this channel, and by this bot: not in another that the same people read.
    let fresh = used(&s).await;
    let path = format!("/v1/workspaces/{}/channels", s.c.s.ws_a);
    let new = json!({ "name": "elsewhere", "kind": "public" });
    let made = s.c.post_json(&s.alice, &path, &new).await;
    let made: CreateChannelResponse = made.json().await.unwrap();
    let elsewhere = s.ask_in(made.channel.id, &after(&fresh)).await;
    assert_eq!(elsewhere.status(), StatusCode::CONFLICT, "elsewhere");
    let other = s.c.bot_app(&s.alice, "com.example.other", &SCOPES, MORE);
    let path = format!("/v1/bot/channels/{}/asks", s.channel);
    let (token, words) = (other.await.token, after(&fresh));
    let theirs = s.c.post_json(&token, &path, &words).await;
    assert_eq!(theirs.status(), StatusCode::CONFLICT, "another bot's");
    // Nobody else is to know of a use while somebody only tries the bot.
    let id: Uuid = serde_json::from_value(fresh.clone()).unwrap();
    let tried = "UPDATE app_interactions SET from_trial = true WHERE id = $1";
    s.sql(tried, id).await;
    let tried = s.ask_in(s.channel, &after(&fresh)).await;
    assert_eq!(tried.status(), StatusCode::CONFLICT, "a try");
    let used = "UPDATE app_interactions SET from_trial = false WHERE id = $1";
    s.sql(used, id).await;
    let here = s.ask_in(s.channel, &after(&fresh)).await;
    assert_eq!(here.status(), StatusCode::CREATED);
}

#[sqlx::test(migrations = "./migrations")]
async fn deleting_the_message_empties_the_ask(pool: PgPool) {
    let s = Shop::new(pool).await;
    let ask = s.asks().await;
    let path = format!(
        "/v1/bot/channels/{}/messages/{}",
        s.channel, ask.made.message_id
    );
    assert!(s.c.delete(&s.app.token, &path).await.status().is_success());
    let kept: (String, bool) = sqlx::query_as(
        "SELECT state, coalesce(card::text, asked::text, fingerprint::text, bot_says) IS NULL \
         FROM app_asks WHERE id = $1",
    )
    .bind(ask.id.parse::<Uuid>().unwrap())
    .fetch_one(&s.c.pool)
    .await
    .unwrap();
    assert_eq!(kept, ("stopped".into(), true));
    assert_eq!(s.takes_back(&ask).await, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn whatever_stops_a_bot_ends_its_open_asks_for_good(pool: PgPool) {
    let mut s = Shop::new(pool).await;
    let (id, app) = (s.app.installation.id, s.app.installation.app_id);
    for how in ["disable", "pause", "kill"] {
        let open = s.asks().await;
        let switch = async |off: bool| {
            let r = match how {
                "disable" => {
                    let what = if off { "disable" } else { "enable" };
                    s.c.act(&s.alice, id, what).await
                }
                "pause" => s.c.patch_app(&s.alice, app, json!({ "paused": off })).await,
                _ => s.c.set_killed(&s.alice, app, off).await,
            };
            assert!(r.status().is_success(), "{how}");
        };
        switch(true).await;
        switch(false).await;
        assert_eq!(s.state(&open).await, AskState::Stopped, "{how}");
    }
    let open = s.asks().await;
    s.new_token().await;
    assert_eq!(s.state(&open).await, AskState::Stopped, "a new token");
    let open = s.asks().await;
    let r = s.c.delete(&s.app.token, "/v1/bot/token").await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        s.state(&open).await,
        AskState::Stopped,
        "it gave its token up"
    );
    s.new_token().await;
    let open = s.asks().await;
    s.uninstalls().await;
    assert_eq!(s.state(&open).await, AskState::Stopped, "its card stays");
}

/// Ending what somebody made that works without signing in ends its bot's asks too: by themselves, and
/// with a ban. Only what they made.
#[sqlx::test(migrations = "./migrations")]
async fn an_ask_ends_with_the_token_of_whoever_made_it(pool: PgPool) {
    let mut s = Shop::new(pool).await;
    let id = s.app.installation.id;
    let keys = "/v1/account/keys";
    for path in [format!("{keys}/bots/{id}"), keys.to_owned()] {
        let open = s.asks().await;
        let r = s.c.delete(&s.alice, &path).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT, "{path}");
        assert_eq!(s.state(&open).await, AskState::Stopped, "{path}");
        assert_eq!(s.written(&open).await, "stopped", "{path}");
        s.new_token().await;
        assert_eq!(s.state(&open).await, AskState::Stopped, "for good");
    }

    let r = s.c.act(&s.ada, id, "token").await;
    let made: Value = r.json().await.unwrap();
    s.app.token = made["token"].as_str().unwrap().to_owned();
    let open = s.asks().await;
    let r = s.c.delete(&s.alice, keys).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(s.state(&open).await, AskState::Open, "the token is ada's");
    let ban = format!("/v1/workspaces/{}/bans/{}", s.c.s.ws_a, s.ada_id);
    let ban = s.c.http.put(s.c.url(&ban)).bearer_auth(&s.alice);
    let r = ban.json(&json!({ "reason": "" })).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(s.state(&open).await, AskState::Stopped, "a ban");
}

#[sqlx::test(migrations = "./migrations")]
async fn an_ask_and_a_stop_at_once_leave_nothing_open(pool: PgPool) {
    let s = Shop::new(pool).await;
    let hold = "SELECT 1 FROM app_installations WHERE id = ANY($1) FOR UPDATE";
    let held = s.c.hold(hold, &[s.app.installation.id.as_uuid()]).await;
    let stop = s.c.act(&s.alice, s.app.installation.id, "disable");
    let words = Shop::words();
    let (stopped, late) =
        s.c.one_behind_the_other(held, stop, s.ask_in(s.channel, &words))
            .await;
    assert!(stopped.status().is_success());
    assert_eq!(late.status(), StatusCode::FORBIDDEN);
}

/// One that asks for the same goes on; one where a yes would mean something else doesn't.
#[sqlx::test(migrations = "./migrations")]
async fn another_version_ends_the_asks_it_may_not_make(pool: PgPool) {
    let s = Shop::new(pool).await;
    let ask = s.asks().await;
    let offer = async |toml: String| {
        s.c.offers(&s.alice, s.app.installation.app_id, &toml).await;
        s.state(&ask).await
    };
    let same = manifest_for(APP, "1.0.1", &SCOPES, MORE);
    assert_eq!(offer(same).await, AskState::Open);
    let named = manifest_for(APP, "1.0.2", &SCOPES, MORE).replace("\"Poll\"", "\"YAPP shop\"");
    assert_eq!(offer(named).await, AskState::Stopped, "another name");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_hears_that_its_asks_are_over(pool: PgPool) {
    let s = Shop::new(pool).await;
    let (late, open) = (s.asks().await, s.asks().await);
    let ends = "UPDATE app_asks SET until = now() WHERE id = $1";
    s.sql(ends, late.id.parse().unwrap()).await;
    let r = s.c.act(&s.alice, s.app.installation.id, "token").await;
    assert!(r.status().is_success());
    let told = async || {
        let sql = "SELECT data FROM app_events WHERE type = 'ask.over' ORDER BY ord";
        let told: Vec<Value> = sqlx::query_scalar(sql).fetch_all(&s.c.pool).await.unwrap();
        told.iter()
            .map(|e| (e["ask_id"].clone(), e["state"].clone()))
            .collect::<Vec<_>>()
    };
    assert!(support::comes_true(async || told().await.len() == 2).await);
    let told = told().await;
    assert!(
        told.contains(&(json!(late.id), json!("ran_out"))),
        "{told:?}"
    );
    assert!(
        told.contains(&(json!(open.id), json!("stopped"))),
        "{told:?}"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn only_the_bot_that_asked_takes_it_back(pool: PgPool) {
    let s = Shop::new(pool).await;
    let ask = s.asks().await;
    let other =
        s.c.bot_app(&s.alice, "com.example.other", &SCOPES, MORE)
            .await;
    let path = s.c.url(&format!("/v1/bot/asks/{}", ask.id));
    let r =
        s.c.http
            .delete(&path)
            .bearer_auth(&other.token)
            .json(&json!({}));
    assert_eq!(r.send().await.unwrap().status(), StatusCode::NOT_FOUND);
    assert_eq!(s.takes_back(&ask).await, StatusCode::NO_CONTENT);
    assert_eq!(
        s.takes_back(&ask).await,
        StatusCode::NO_CONTENT,
        "sent again"
    );
    let now = s.now(&ask).await;
    assert_eq!(
        (now.state, now.bot_says.as_deref()),
        (AskState::TakenBack, Some("they wrote first"))
    );
    assert!(now.over_at.is_some());
}

#[sqlx::test(migrations = "./migrations")]
async fn only_a_bot_that_may_asks(pool: PgPool) {
    let s = Shop::new(pool).await;
    let quiet =
        s.c.bot_app(&s.alice, "com.example.quiet", &["messages:write"], "")
            .await;
    let path = format!("/v1/bot/channels/{}/asks", s.channel);
    let r = s.c.post_json(&quiet.token, &path, &Shop::words()).await;
    assert_eq!(
        (r.status(), error_code(r).await.as_str()),
        (StatusCode::FORBIDDEN, "missing_scope")
    );
}

/// Somebody deletes an ask's message, and a moment later somebody else does `stop`: each holds
/// what the other needs next, unless both take the app before the ask.
async fn deleted_just_before(pool: PgPool, stop: impl AsyncFnOnce(&Shop)) {
    let mut s = Shop::new(pool).await;
    // The bot hears of the delete, and storing that needs its app.
    let scopes = ["asks", "commands", "messages:read", "messages:write"];
    let more = format!("events = [\"message.deleted\"]\n{MORE}");
    s.app = s.c.bot_app(&s.alice, LISTENS, &scopes, &more).await;
    let ask = s.asks().await;
    let id: Uuid = ask.id.parse().unwrap();
    let held = s.c.hold(ONE_ASK, &[id]).await;
    let path = format!(
        "/v1/channels/{}/messages/{}",
        s.channel, ask.made.message_id
    );
    let deletes = s.c.delete(&s.alice, &path);
    let (deleted, ()) = s.c.one_behind_the_other(held, deletes, stop(&s)).await;
    assert!(deleted.status().is_success(), "{}", deleted.status());
    assert_eq!(s.written(&ask).await, "stopped");
    let sql = "SELECT count(*) FROM app_asks WHERE card IS NOT NULL";
    let left: i64 = sqlx::query_scalar(sql).fetch_one(&s.c.pool).await.unwrap();
    assert_eq!(left, 0, "its words are gone");
}

const LISTENS: &str = "com.example.listens";
const ONE_ASK: &str = "SELECT 1 FROM app_asks WHERE id = ANY($1) FOR UPDATE";

#[sqlx::test(migrations = "./migrations")]
async fn deleting_an_ask_never_keeps_its_app_from_being_paused(pool: PgPool) {
    deleted_just_before(pool, async |s| {
        let app = s.app.installation.app_id;
        let r =
            s.c.patch_app(&s.alice, app, json!({ "paused": true }))
                .await;
        assert!(r.status().is_success(), "{}", r.status());
    })
    .await;
}

#[sqlx::test(migrations = "./migrations")]
async fn deleting_an_ask_never_keeps_its_app_from_being_killed(pool: PgPool) {
    deleted_just_before(pool, async |s| {
        let r =
            s.c.set_killed(&s.alice, s.app.installation.app_id, true)
                .await;
        assert!(r.status().is_success(), "{}", r.status());
    })
    .await;
}

#[sqlx::test(migrations = "./migrations")]
async fn deleting_an_ask_never_keeps_its_app_from_a_new_version(pool: PgPool) {
    deleted_just_before(pool, async |s| {
        let scopes = ["asks", "commands", "messages:read", "messages:write"];
        let next = manifest_for(LISTENS, "1.0.1", &scopes, MORE).replace("\"Poll\"", "\"Shop\"");
        s.c.offers(&s.alice, s.app.installation.app_id, &next).await;
    })
    .await;
}

#[sqlx::test(migrations = "./migrations")]
async fn deleting_an_ask_never_keeps_its_app_from_being_uninstalled(pool: PgPool) {
    deleted_just_before(pool, async |s| s.uninstalls().await).await;
}

/// More than are looked at in one go, each older than the one that can be told.
#[sqlx::test(migrations = "./migrations")]
async fn asks_that_nobody_can_be_told_of_keep_no_other_waiting(pool: PgPool) {
    let s = Shop::new(pool).await;
    let ask = s.asks().await;
    for sql in [
        "INSERT INTO messages (id, channel_id, seq, author_id, client_message_id, body) \
         SELECT ('00000000-0000-7000-8000-' || lpad(n::text, 12, '0'))::uuid, m.channel_id, \
         100000 + n, m.author_id, gen_random_uuid(), m.body \
         FROM messages m JOIN app_asks k ON k.message_id = m.id, generate_series(1, 500) n",
        "INSERT INTO app_asks (id, message_id, channel_id, workspace_id, app_id, installation_id, \
         client_ask_id, action, action_title, asked, card, fingerprint, created_at, until) \
         SELECT m.id, m.id, k.channel_id, k.workspace_id, k.app_id, k.installation_id, \
         gen_random_uuid(), k.action, k.action_title, k.asked, k.card, k.fingerprint, \
         '1999-01-01', '1999-01-02' \
         FROM app_asks k JOIN messages m ON m.channel_id = k.channel_id AND m.seq > 100000",
        "CREATE FUNCTION fails() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN RAISE EXCEPTION 'not this one'; END $$",
        "CREATE TRIGGER fails BEFORE UPDATE ON app_asks FOR EACH ROW \
         WHEN (OLD.created_at < '2000-01-01') EXECUTE FUNCTION fails()",
        "UPDATE app_asks SET until = now() WHERE created_at > '2000-01-01'",
    ] {
        sqlx::query(sql).execute(&s.c.pool).await.unwrap();
    }
    let r = s.c.act(&s.alice, s.app.installation.id, "token").await;
    assert!(r.status().is_success());
    assert_eq!(s.written(&ask).await, "ran_out");
}

/// What ended elsewhere is the upkeep's: an admin's request doesn't wait for it.
#[sqlx::test(migrations = "./migrations")]
async fn whoever_stops_a_bot_waits_for_its_own_asks_alone(pool: PgPool) {
    let s = Shop::new(pool).await;
    let other =
        s.c.bot_app(&s.alice, "com.example.other", &SCOPES, MORE)
            .await;
    let id: Uuid = s.asks().await.id.parse().unwrap();
    s.sql("UPDATE app_asks SET until = now() WHERE id = $1", id)
        .await;
    let held = s.c.hold(ONE_ASK, &[id]).await;
    let stop = s.c.act(&s.alice, other.installation.id, "token");
    let stopped = tokio::time::timeout(Duration::from_secs(10), stop).await;
    let stopped = stopped.expect("it waits for another app's ask");
    assert!(stopped.status().is_success());
    held.commit().await.unwrap();
}
