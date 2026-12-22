//! What a bot keeps between its runs (ADR-0016 section 9): JSON values by key, each
//! installation's its own, bounded however many are written at once, and gone when the
//! app is uninstalled.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/mod.rs"]
mod support;

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, error_code};
use yapp_domain::InstallationId;
use yapp_protocol::bot_storage::{
    MAX_STORAGE_BYTES, MAX_STORAGE_KEYS, MAX_STORAGE_VALUE_BYTES, StoredValueDto,
};
use yapp_server::app::Config;
use yapp_server::apps::limits::Budget;

/// Limits no test here reaches, for tests about something else.
fn roomy() -> Config {
    Config {
        bot_limits: Budget {
            reads_per_minute: 10_000,
            storage_writes_per_minute: 10_000,
            ..Budget::default()
        },
        ..Config::default()
    }
}

impl Ctx {
    async fn storage(
        &self,
        token: &str,
        method: Method,
        key: &str,
        body: Option<Value>,
    ) -> reqwest::Response {
        let mut req = self
            .http
            .request(method, self.url(&format!("/v1/bot/storage/{key}")))
            .bearer_auth(token);
        if let Some(body) = body {
            req = req.json(&body);
        }
        req.send().await.unwrap()
    }

    async fn keep(&self, token: &str, key: &str, value: Value) -> reqwest::Response {
        self.storage(token, Method::PUT, key, Some(json!({ "value": value })))
            .await
    }

    async fn kept(&self, token: &str, key: &str) -> Option<Value> {
        let r = self.storage(token, Method::GET, key, None).await;
        match r.status() {
            StatusCode::NOT_FOUND => None,
            StatusCode::OK => Some(r.json::<StoredValueDto>().await.unwrap().value),
            other => panic!("{other}"),
        }
    }

    /// Fill `installation`'s storage with `keys` values of `bytes` JSON bytes each,
    /// behind the API's back.
    async fn fill(&self, installation: InstallationId, keys: usize, bytes: usize) {
        for n in 0..keys {
            sqlx::query(
                "INSERT INTO bot_storage (installation_id, key, value) VALUES ($1, $2, $3)",
            )
            .bind(installation.as_uuid())
            .bind(format!("full{n:04}"))
            .bind(format!("\"{}\"", "x".repeat(bytes - 2)))
            .execute(&self.pool)
            .await
            .unwrap();
        }
    }

    /// How many keys `installation` has, and their bytes, as stored.
    async fn used(&self, installation: InstallationId) -> (usize, usize) {
        let (keys, bytes): (i64, i64) = sqlx::query_as(
            "SELECT count(*), coalesce(sum(octet_length(key) + octet_length(value)), 0) \
             FROM bot_storage WHERE installation_id = $1",
        )
        .bind(installation.as_uuid())
        .fetch_one(&self.pool)
        .await
        .unwrap();
        (keys.try_into().unwrap(), bytes.try_into().unwrap())
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_keeps_replaces_and_forgets_values(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let alice = c.login("alice").await;
    // No scope: it's the bot's own, and nobody else's data is in it.
    let bot = c.bot_app(&alice, "com.example.keeper", &[], "").await;

    assert_eq!(c.kept(&bot.token, "games").await, None);
    let game = json!({ "what": "Valorant", "in": ["ada"], "text": "a\u{0}b", "n": 1.5 });
    let r = c.keep(&bot.token, "games", game.clone()).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(c.kept(&bot.token, "games").await, Some(game));

    c.keep(&bot.token, "games", json!(null)).await;
    assert_eq!(c.kept(&bot.token, "games").await, Some(json!(null)));

    for _ in 0..2 {
        let r = c.storage(&bot.token, Method::DELETE, "games", None).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT, "deleting twice is fine");
    }
    assert_eq!(c.kept(&bot.token, "games").await, None);
    let logged: i64 = sqlx::query_scalar("SELECT count(*) FROM app_log")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(logged, 0, "finding nothing is no refusal");

    for bad in ["a%20b", "-a", &"k".repeat(101)] {
        for method in [Method::GET, Method::PUT, Method::DELETE] {
            let body = (method == Method::PUT).then(|| json!({ "value": 1 }));
            let r = c.storage(&bot.token, method.clone(), bad, body).await;
            assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{method} {bad}");
        }
    }
    // A person's session is no bot token.
    let r = c.storage(&alice, Method::GET, "games", None).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_bot_never_sees_another_installations_values(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let alice = c.login("alice").await;
    let one = c.bot_app(&alice, "com.example.one", &[], "").await;
    let two = c.bot_app(&alice, "com.example.two", &[], "").await;
    // And the same app in another workspace.
    c.patch_app(&alice, one.installation.app_id, json!({ "shared": true }))
        .await;
    let carol = c.login("carol").await;
    sqlx::query("UPDATE memberships SET role = 'owner' WHERE user_id = $1")
        .bind(c.s.carol.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let r = c
        .install(&carol, c.s.ws_b, one.installation.app_id, "1.0.0", &[])
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    let elsewhere: yapp_protocol::apps::InstallAppResponse = r.json().await.unwrap();

    c.keep(&one.token, "mine", json!("one")).await;
    for other in [&two.token, &elsewhere.token] {
        assert_eq!(c.kept(other, "mine").await, None);
        c.storage(other, Method::DELETE, "mine", None).await;
        c.keep(other, "mine", json!("theirs")).await;
    }
    assert_eq!(c.kept(&one.token, "mine").await, Some(json!("one")));
}

#[sqlx::test(migrations = "./migrations")]
async fn values_go_with_the_installation_and_wait_while_its_disabled(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let alice = c.login("alice").await;
    let bot = c.bot_app(&alice, "com.example.keeper", &[], "").await;
    let id = bot.installation.id;
    c.keep(&bot.token, "game", json!(1)).await;

    c.act(&alice, id, "disable").await;
    let r = c.storage(&bot.token, Method::GET, "game", None).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    c.act(&alice, id, "enable").await;
    assert_eq!(c.kept(&bot.token, "game").await, Some(json!(1)));

    let r = c
        .http
        .delete(c.url(&format!("/v1/installations/{id}")))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    assert_eq!(c.used(id).await, (0, 0));
    let r = c.keep(&bot.token, "game", json!(2)).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_value_has_a_largest_size(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let alice = c.login("alice").await;
    let bot = c.bot_app(&alice, "com.example.keeper", &[], "").await;
    // With its quotes, exactly the most; then a byte more.
    let most = "x".repeat(MAX_STORAGE_VALUE_BYTES - 2);
    let r = c.keep(&bot.token, "big", json!(most)).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = c.keep(&bot.token, "big", json!(format!("{most}x"))).await;
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(c.kept(&bot.token, "big").await, Some(json!(most)));
}

/// Writes that each fit alone, sent at once, never pass a limit together.
#[sqlx::test(migrations = "./migrations")]
async fn writes_at_once_never_pass_the_limits(pool: PgPool) {
    let c = Ctx::with_config(pool, roomy()).await;
    let alice = c.login("alice").await;

    // Two keys left.
    let keys = c.bot_app(&alice, "com.example.keys", &[], "").await;
    let id = keys.installation.id;
    c.fill(id, MAX_STORAGE_KEYS - 2, 2).await;
    let writes = (0..12).map(|n| {
        let (c, token) = (&c, keys.token.clone());
        async move { c.keep(&token, &format!("new{n}"), json!(n)).await }
    });
    let answers = futures_util::future::join_all(writes).await;
    let kept = answers
        .iter()
        .filter(|r| r.status() == StatusCode::NO_CONTENT)
        .count();
    assert_eq!(kept, 2);
    for r in answers {
        if r.status() != StatusCode::NO_CONTENT {
            assert_eq!(r.status(), StatusCode::CONFLICT);
            assert_eq!(error_code(r).await, "storage_full");
        }
    }
    assert_eq!(c.used(id).await.0, MAX_STORAGE_KEYS);
    // Full, a key that's there can still be replaced, and deleting makes room.
    let r = c.keep(&keys.token, "full0000", json!(2)).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    c.storage(&keys.token, Method::DELETE, "full0000", None)
        .await;
    let r = c.keep(&keys.token, "after", json!(1)).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);

    // Room for two of these values.
    let bytes = c.bot_app(&alice, "com.example.bytes", &[], "").await;
    let id = bytes.installation.id;
    let each = MAX_STORAGE_VALUE_BYTES;
    c.fill(id, MAX_STORAGE_BYTES / each - 3, each).await;
    let writes = (0..12).map(|n| {
        let (c, token) = (&c, bytes.token.clone());
        let value = json!("y".repeat(each - 2));
        async move { c.keep(&token, &format!("new{n}"), value).await.status() }
    });
    let answers = futures_util::future::join_all(writes).await;
    let kept = answers
        .iter()
        .filter(|s| **s == StatusCode::NO_CONTENT)
        .count();
    assert_eq!(kept, 2, "{answers:?}");
    assert!(c.used(id).await.1 <= MAX_STORAGE_BYTES);
    // Growing a value counts what it replaces only once.
    let r = c.keep(&bytes.token, "full0000", json!("small")).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
    let r = c
        .keep(&bytes.token, "full0000", json!("y".repeat(each - 2)))
        .await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT);
}

/// Keeping things has its own limit, so a bot that saves each press can still post.
#[sqlx::test(migrations = "./migrations")]
async fn keeping_things_has_a_limit_of_its_own(pool: PgPool) {
    let config = Config {
        bot_limits: Budget {
            storage_writes_per_minute: 3,
            writes_per_minute: 1,
            ..Budget::default()
        },
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let bot = c
        .bot_app(&alice, "com.example.keeper", &["messages:write"], "")
        .await;
    c.keep(&bot.token, "a", json!(1)).await;
    c.storage(&bot.token, Method::DELETE, "a", None).await;
    let r = c.keep(&bot.token, "bad key", json!(1)).await;
    assert_eq!(r.status(), StatusCode::BAD_REQUEST, "refused, and counted");
    let r = c.keep(&bot.token, "a", json!(1)).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    let r = c
        .post_json(
            &bot.token,
            &format!("/v1/bot/channels/{}/messages", c.s.a_general),
            &json!({ "client_message_id": uuid::Uuid::now_v7(), "body": "still talking" }),
        )
        .await;
    assert_eq!(r.status(), StatusCode::CREATED);
}

#[sqlx::test(migrations = "./migrations")]
async fn looking_things_up_counts_as_reading(pool: PgPool) {
    let config = Config {
        bot_limits: Budget {
            reads_per_minute: 2,
            ..Budget::default()
        },
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let alice = c.login("alice").await;
    let bot = c.bot_app(&alice, "com.example.keeper", &[], "").await;
    for (key, status) in [
        ("a", StatusCode::NOT_FOUND),
        ("bad key", StatusCode::BAD_REQUEST),
        ("a", StatusCode::TOO_MANY_REQUESTS),
    ] {
        let r = c.storage(&bot.token, Method::GET, key, None).await;
        assert_eq!(r.status(), status, "{key}");
    }
    let r = c.bot_me(&bot.token).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS, "one budget");
}
