//! The most accounts a server takes (`--max-accounts`, #1247): a full one refuses a new
//! account before anything is made, and everybody who has one gets in as before.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::{Ctx, error_code};
use yapp_domain::Username;
use yapp_protocol::http::{ErrorBody, ErrorCode};
use yapp_server::app::Config;
use yapp_server::invites::{self, IssuedAs, NewInvite};
use yapp_server::seed;

/// The server starts with three people: alice, bob and carol.
const SEEDED: u32 = 3;

fn at_most(most_accounts: u32) -> Config {
    Config {
        most_accounts,
        ..Config::default()
    }
}

impl Ctx {
    /// An invite of the operator's into workspace A, for `uses` accounts.
    async fn code(&self, uses: u32) -> String {
        let new = NewInvite {
            workspace: Some(self.s.ws_a),
            creates_accounts: true,
            issued_as: IssuedAs::Instance,
            landing: None,
            max_uses: Some(uses),
            expires_in_hours: None,
        };
        invites::create(&self.pool, None, &new).await.unwrap().0
    }

    async fn sign_up_as(&self, code: &str, username: &str) -> reqwest::Response {
        self.http
            .post(self.url("/v1/accounts"))
            .json(&json!({
                "invite": code,
                "username": username,
                "display_name": username,
                "password": "a long password of theirs",
            }))
            .send()
            .await
            .unwrap()
    }

    /// People with an account, and how often invites were used.
    async fn people_and_uses(&self) -> (i64, i64) {
        sqlx::query_as(
            "SELECT (SELECT count(*) FROM users WHERE kind = 'person'), \
             (SELECT coalesce(sum(uses), 0) FROM invites)",
        )
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_full_server_makes_no_account_and_the_invite_stays_good(pool: PgPool) {
    let c = Ctx::with_config(pool, at_most(SEEDED + 1)).await;
    let code = c.code(5).await;
    assert_eq!(c.sign_up_as(&code, "dana").await.status(), StatusCode::OK);

    let r = c.sign_up_as(&code, "erin").await;
    assert_eq!(r.status(), StatusCode::CONFLICT);
    let said: ErrorBody = r.json().await.unwrap();
    // Apps in use today show the message of this code as it stands.
    assert_eq!(said.error.code, ErrorCode::Conflict);
    assert_eq!(
        said.error.message,
        "this server is full and takes no new accounts right now. Your invite isn't used up. \
         Ask whoever runs the server to make room, then try again"
    );
    assert_eq!(c.people_and_uses().await, (4, 1), "nothing was made");

    // Who has no working invite isn't told that the server is full.
    let r = c.sign_up_as("yapp_i_made-up", "erin").await;
    assert_eq!(error_code(r).await, "invalid_invite");

    let c = c.restarted_as(at_most(SEEDED + 2)).await;
    assert_eq!(c.sign_up_as(&code, "erin").await.status(), StatusCode::OK);
}

/// Both are on their way at once: nobody can be written down until both wait, so that each has
/// looked for a place before the other took one.
#[sqlx::test(migrations = "./migrations")]
async fn of_two_people_at_once_one_gets_the_last_place(pool: PgPool) {
    let c = Ctx::with_config(pool, at_most(SEEDED + 1)).await;
    // An invite each: one between them would already have them wait for each other.
    let (one, two) = (c.code(1).await, c.code(1).await);
    let mut held = c.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE users IN SHARE MODE")
        .execute(&mut *held)
        .await
        .unwrap();
    let let_go = async {
        c.so_many_wait(2).await;
        held.commit().await.unwrap();
    };
    let (a, b, ()) = tokio::join!(
        c.sign_up_as(&one, "dana"),
        c.sign_up_as(&two, "erin"),
        let_go
    );
    let mut got = [a.status(), b.status()];
    got.sort();
    assert_eq!(got, [StatusCode::OK, StatusCode::CONFLICT]);
    assert_eq!(c.people_and_uses().await, (4, 1), "one account, one use");
}

#[sqlx::test(migrations = "./migrations")]
async fn whoever_has_an_account_gets_in_however_low_the_number_is(pool: PgPool) {
    let c = Ctx::with_config(pool, at_most(1)).await;
    let code = c.code(5).await;
    assert_eq!(
        c.sign_up_as(&code, "dana").await.status(),
        StatusCode::CONFLICT
    );
    c.login("alice").await;
    c.login("bob").await;
    // Into a community too, by the same invite.
    let carol = c.login("carol").await;
    let r = c
        .post_json(&carol, "/v1/invites/join", &json!({ "code": code }))
        .await;
    assert_eq!(r.status(), StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn bots_and_deleted_accounts_take_no_place(pool: PgPool) {
    let c = Ctx::with_config(pool, at_most(SEEDED)).await;
    // Agents are kept as bots too.
    sqlx::query(
        "INSERT INTO users (id, username, display_name, password_hash, kind) \
         SELECT gen_random_uuid(), 'bot-' || n, 'Bot', '!', 'bot' FROM generate_series(1, 5) n",
    )
    .execute(&c.pool)
    .await
    .unwrap();
    let code = c.code(5).await;
    let full = c.sign_up_as(&code, "dana").await;
    assert_eq!(full.status(), StatusCode::CONFLICT, "three people");

    // What's left of an account once it's emptied.
    sqlx::query("UPDATE users SET deleted_at = now() WHERE id = $1")
        .bind(c.s.carol.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    assert_eq!(c.sign_up_as(&code, "dana").await.status(), StatusCode::OK);
    let full = c.sign_up_as(&code, "erin").await;
    assert_eq!(full.status(), StatusCode::CONFLICT, "her place is taken");
}

#[sqlx::test(migrations = "./migrations")]
async fn nought_is_no_limit(pool: PgPool) {
    let c = Ctx::with_config(pool, at_most(0)).await;
    let code = c.code(1).await;
    assert_eq!(c.sign_up_as(&code, "dana").await.status(), StatusCode::OK);
}

/// `yapp-server admin create-user`, which makes a server's first admin too.
#[sqlx::test(migrations = "./migrations")]
async fn the_operators_own_command_works_on_a_full_server(pool: PgPool) {
    let c = Ctx::with_config(pool, at_most(SEEDED)).await;
    let name = Username::parse("dana").unwrap();
    seed::create_user(&c.pool, &name, support::PW)
        .await
        .unwrap();
    c.login("dana").await;
}
