//! How many passwords are checked at once is bounded, for the whole process. The slots are
//! the process's own, so these tests take turns, and no other test file shares them.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::{Ctx, PW};
use tokio::sync::{Mutex, MutexGuard, OwnedSemaphorePermit};
use yapp_server::app::Config;
use yapp_server::password_slots::waiting::{self, Patience};
use yapp_server::{invites, password_slots};

/// How long something may take before it counts as never.
const NEVER: Duration = Duration::from_secs(20);

static TURN: Mutex<()> = Mutex::const_new(());

/// Every slot, held; and this test's turn with them.
struct Full {
    _slots: OwnedSemaphorePermit,
}

async fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().await
}

async fn full() -> Full {
    let all = u32::try_from(password_slots::at_once()).unwrap();
    Full {
        _slots: password_slots::slots()
            .acquire_many_owned(all)
            .await
            .unwrap(),
    }
}

async fn sign_in(c: &Ctx, username: &str, password: &str) -> reqwest::Response {
    c.http
        .post(c.url("/v1/sessions"))
        .json(&json!({ "username": username, "password": password }))
        .send()
        .await
        .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn when_busy_a_known_and_an_unknown_name_are_answered_alike(pool: PgPool) {
    let _turn = turn().await;
    let c = Ctx::new(pool).await;
    let held = full().await;
    let mut answers = Vec::new();
    for (name, password) in [("alice", PW), ("alice", "wrong"), ("nobody", "wrong")] {
        let asked = tokio::time::Instant::now();
        let r = sign_in(&c, name, password).await;
        assert!(asked.elapsed() >= password_slots::WAIT, "{name} waited");
        assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS, "{name}");
        let retry = r.headers()["retry-after"].to_str().unwrap().to_owned();
        answers.push((retry, r.text().await.unwrap()));
    }
    assert!(answers.iter().all(|a| *a == answers[0]), "{answers:?}");
    drop(held);
    assert_eq!(sign_in(&c, "alice", PW).await.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_sign_in_never_checked_isnt_counted_as_a_guess(pool: PgPool) {
    let _turn = turn().await;
    let config = Config {
        login_backoff_free: 2,
        ..Config::default()
    };
    let c = Ctx::with_config(pool, config).await;
    let held = full().await;
    let busy = futures_util::future::join_all((0..2).map(|_| sign_in(&c, "alice", PW))).await;
    for r in busy {
        assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
    }
    drop(held);
    // Two counted attempts would have made this one wait.
    assert_eq!(sign_in(&c, "alice", PW).await.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn everything_that_takes_a_password_waits_for_a_slot(pool: PgPool) {
    let _turn = turn().await;
    let c = Ctx::with_config(
        pool,
        Config {
            mcp: true,
            ..Config::default()
        },
    )
    .await;
    let token = c.login("alice").await;
    let new = invites::NewInvite {
        workspace: Some(c.s.ws_a),
        creates_accounts: true,
        issued_as: invites::IssuedAs::Instance,
        landing: None,
        max_uses: None,
        expires_in_hours: None,
    };
    let invite = invites::create(&c.pool, None, &new).await.unwrap().0;
    let codes = yapp_server::recovery::renew(&c.pool, c.s.alice, PW)
        .await
        .unwrap();
    yapp_server::recovery::confirm_for(&c.pool, c.s.alice, codes.batch)
        .await
        .unwrap();
    let new_password = "a brand new long password";
    let asks: Vec<(&str, &str, Value)> = vec![
        (
            "POST",
            "/v1/account/password",
            json!({ "current_password": PW, "new_password": new_password }),
        ),
        (
            "POST",
            "/v1/account/recovery-codes",
            json!({ "password": PW }),
        ),
        (
            "POST",
            "/v1/account/recover",
            json!({ "username": "alice", "recovery_code": codes.shown[0],
                    "new_password": new_password }),
        ),
        (
            "POST",
            "/v1/accounts",
            json!({ "invite": invite, "username": "dana", "display_name": "Dana",
                    "password": new_password }),
        ),
        (
            "POST",
            "/v1/account/two-factor/setup",
            json!({ "password": PW }),
        ),
        ("POST", "/v1/account/export", json!({ "password": PW })),
        (
            "POST",
            "/v1/account/ai-tokens",
            json!({ "name": "notes", "workspace_id": c.s.ws_a, "scopes": ["messages:read"],
                    "expires_in_days": 30, "password": PW }),
        ),
        (
            "POST",
            "/v1/account/delete",
            json!({ "password": PW, "username": "alice", "delete_messages": false }),
        ),
    ];
    let held = full().await;
    let answers = futures_util::future::join_all(asks.iter().map(|(method, path, body)| {
        c.http
            .request(method.parse().unwrap(), c.url(path))
            .bearer_auth(&token)
            .header(
                "yapp-features",
                "account.v1,two_factor.v1,onboarding.v1,mcp.v1",
            )
            .json(body)
            .send()
    }))
    .await;
    drop(held);
    for ((_, path, _), r) in asks.iter().zip(answers) {
        let r = r.unwrap();
        let status = r.status();
        assert_eq!(
            status,
            StatusCode::TOO_MANY_REQUESTS,
            "{path}: {}",
            r.text().await.unwrap()
        );
    }
    // None of them did anything.
    assert_eq!(sign_in(&c, "alice", PW).await.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn waiting_for_a_slot_holds_no_lock_and_no_connection(pool: PgPool) {
    let _turn = turn().await;
    let one = yapp_server::testing::server_pool_of(&pool, 1);
    let c = Ctx::on_pool(one, Config::default()).await;
    let token = c.login("alice").await;
    let held = full().await;
    let _patience = Patience::begin();
    let change = tokio::spawn(
        c.http
            .post(c.url("/v1/account/password"))
            .bearer_auth(&token)
            .json(&json!({ "current_password": PW, "new_password": "a brand new long password" }))
            .send(),
    );
    let waits = async {
        while waiting::count() == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(NEVER, waits)
        .await
        .expect("the change asks for a slot");
    // The server's only connection is free for others, and so is the account's row.
    let others = c.get(&token, "/v1/account");
    let r = tokio::time::timeout(NEVER, others)
        .await
        .expect("answered while the change waits");
    assert_eq!(r.status(), StatusCode::OK, "without waiting for the change");
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR UPDATE NOWAIT")
        .bind(c.s.alice.as_uuid())
        .execute(&mut *tx)
        .await
        .expect("the row isn't locked");
    tx.rollback().await.unwrap();
    assert_eq!(waiting::count(), 1, "the change still waits");
    drop(held);
    let r = tokio::time::timeout(NEVER, change).await.unwrap();
    assert_eq!(r.unwrap().unwrap().status(), StatusCode::NO_CONTENT);
}
