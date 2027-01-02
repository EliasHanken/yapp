//! "How was the call?" (docs/plans/2026-12-27-how-was-the-call.md, T171): the server counts
//! what people press after a call, without who pressed it, for 90 days, and only the
//! operator reads the counts.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/own.rs"]
mod support;

use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, error_code};
use time::OffsetDateTime;
use yapp_protocol::version::{CALL_ANSWERS, FEATURES};
use yapp_server::app::Config;
use yapp_server::call_answers::{self, Tally};

fn answer(said: &str) -> Value {
    json!({ "answer": said, "app_version": "0.0.10", "os": "windows" })
}

impl Ctx {
    async fn say(&self, token: &str, body: &Value) -> reqwest::Response {
        self.post_json(token, "/v1/call-answers", body).await
    }

    async fn tallies(&self, age: Option<time::Duration>) -> Vec<Tally> {
        call_answers::tallies(&self.pool, age, OffsetDateTime::now_utc())
            .await
            .unwrap()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn answers_are_counted_without_who_gave_them(pool: PgPool) {
    assert!(FEATURES.contains(&CALL_ANSWERS));
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    for (who, said) in [(&alice, "good"), (&bob, "good"), (&bob, "poor")] {
        let r = c.say(who, &answer(said)).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }
    let tally = Tally {
        app_version: "0.0.10".into(),
        os: "windows".into(),
        good: 2,
        bad_sound: 1,
    };
    assert_eq!(c.tallies(None).await, [tally]);
    // Two people's "good" is one row, and no column could say who, which call or when.
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM call_answers")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(rows, 2);
    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns
         WHERE table_name = 'call_answers' ORDER BY ordinal_position",
    )
    .fetch_all(&c.pool)
    .await
    .unwrap();
    assert_eq!(columns, ["day", "answer", "app_version", "os", "count"]);
}

#[sqlx::test(migrations = "./migrations")]
async fn only_signed_in_apps_answer_and_nobody_reads_over_http(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let r = (c.http.post(c.url("/v1/call-answers")))
        .json(&answer("good"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert!(c.tallies(None).await.is_empty());
    let alice = c.login("alice").await;
    let r = (c.http.get(c.url("/v1/call-answers")))
        .bearer_auth(&alice)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::METHOD_NOT_ALLOWED);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_answer_with_anything_else_in_it_is_refused(pool: PgPool) {
    let config = Config {
        call_answers_per_user: (100, Duration::from_secs(60)),
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let bob = c.login("bob").await;
    let with = |field: &str, value: Value| {
        let mut body = answer("good");
        body[field] = value;
        body
    };
    let refused = [
        with("answer", json!("dreadful")),
        with("comment", json!("Eve was too loud")),
        with("channel_id", json!("0193a1c2-0000-7000-8000-000000000001")),
        with("app_version", json!("")),
        with("app_version", json!("0.0.10\u{1b}[2J")),
        with("app_version", json!("bob")),
        with("app_version", json!("1.2")),
        with("app_version", json!("1.2.3.4")),
        with("app_version", json!("0.0.10-bob")),
        with("app_version", json!("0..10")),
        with("app_version", json!("0.0.12345")),
        with("app_version", json!("0.0.+1")),
        with("os", json!("")),
        with("os", json!("bobs laptop")),
        with("os", json!("plan9")),
        with("os", json!("Windows")),
    ];
    for body in &refused {
        let r = c.say(&bob, body).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(error_code(r).await, "invalid_request", "{body}");
    }
    assert!(c.tallies(None).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn one_account_cant_outvote_everyone(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    for _ in 0..2 {
        let r = c.say(&bob, &answer("poor")).await;
        assert_eq!(r.status(), StatusCode::NO_CONTENT);
    }
    let r = c.say(&bob, &answer("poor")).await;
    assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    let r = c.say(&alice, &answer("good")).await;
    assert_eq!(r.status(), StatusCode::NO_CONTENT, "others still answer");
    assert_eq!(c.tallies(None).await[0].bad_sound, 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn answers_are_forgotten_after_90_days(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let now = OffsetDateTime::now_utc();
    for (version, days_ago) in [("0.0.8", 90), ("0.0.9", 89), ("0.0.10", 0)] {
        sqlx::query(
            "INSERT INTO call_answers (day, answer, app_version, os)
             VALUES ($1, 'good', $2, 'linux')",
        )
        .bind((now - time::Duration::days(days_ago)).date())
        .bind(version)
        .execute(&c.pool)
        .await
        .unwrap();
    }
    call_answers::sweep(&c.pool, now).await.unwrap();
    let versions = |tallies: Vec<Tally>| -> Vec<String> {
        tallies.into_iter().map(|t| t.app_version).collect()
    };
    assert_eq!(versions(c.tallies(None).await), ["0.0.10", "0.0.9"]);
    let week = Some(time::Duration::days(7));
    assert_eq!(versions(c.tallies(week).await), ["0.0.10"]);
}
