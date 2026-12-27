//! "How was the call?": the client knows whether its server takes answers, and sends one.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use sqlx::PgPool;
use support::{Env, PATIENCE, eventually};
use yapp_protocol::call_answers::{CallAnswer, CallAnswerRequest};

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_answer_reaches_a_server_that_takes_them(pool: PgPool) {
    let env = Env::new(pool).await;
    let bob = env.client("bob").await;
    assert!(eventually(PATIENCE, || async { bob.server_takes_call_answers() }).await);
    let answer = CallAnswerRequest {
        answer: CallAnswer::BadSound,
        app_version: "0.0.10".into(),
        os: "linux".into(),
    };
    bob.send_call_answer(&answer).await.unwrap();
    let kept: Vec<(String, String, String, i64)> =
        sqlx::query_as("SELECT answer, app_version, os, count FROM call_answers")
            .fetch_all(&env.pool)
            .await
            .unwrap();
    let one = ("bad_sound".into(), "0.0.10".into(), "linux".into(), 1);
    assert_eq!(kept, [one]);
}
