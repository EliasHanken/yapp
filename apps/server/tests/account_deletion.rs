//! Deleting your account (`account.v1`, beta slice 7). It needs your password and
//! your username typed; it signs every device out at once and waits 7 days, and signing
//! in before then cancels it. Then the account is emptied: it signs in nowhere, its
//! messages stay under "Deleted account" (or go, if asked), and its username is held so
//! nobody can take it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/apps.rs"]
mod app_support;
#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Ctx, PW, error_code};
use yapp_domain::UserId;
use yapp_protocol::account::DeleteAccountResponse;
use yapp_protocol::http::{HistoryResponse, LoginResponse, MessageDto};
use yapp_server::app::Config;

const ACCOUNT: &str = "account.v1";

fn quick() -> Config {
    Config {
        account_every: Duration::from_millis(50),
        ..Config::default()
    }
}

impl Ctx {
    async fn delete_account(&self, token: &str, body: Value) -> reqwest::Response {
        self.http
            .post(self.url("/v1/account/delete"))
            .bearer_auth(token)
            .header("yapp-features", ACCOUNT)
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    async fn sign_in(&self, username: &str, password: &str) -> reqwest::Response {
        self.http
            .post(self.url("/v1/sessions"))
            .header("yapp-features", ACCOUNT)
            .json(&json!({"username": username, "password": password}))
            .send()
            .await
            .unwrap()
    }

    async fn say(&self, token: &str, body: &str) -> MessageDto {
        let r = self
            .post(
                token,
                self.s.a_general,
                json!({"body": body, "client_message_id": uuid::Uuid::now_v7()}),
            )
            .await;
        assert_eq!(r.status(), StatusCode::CREATED);
        r.json().await.unwrap()
    }

    async fn general(&self, token: &str) -> Vec<MessageDto> {
        let r = self
            .get(
                token,
                &format!("/v1/channels/{}/messages", self.s.a_general),
            )
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<HistoryResponse>().await.unwrap().messages
    }

    /// As if `user` had asked `days` ago.
    async fn asked_days_ago(&self, user: UserId, days: i32) {
        sqlx::query(
            "UPDATE account_deletions SET requested_at = now() - make_interval(days => $2) \
             WHERE user_id = $1",
        )
        .bind(user.as_uuid())
        .bind(days)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn deleted(&self, user: UserId) -> bool {
        sqlx::query_scalar("SELECT deleted_at IS NOT NULL FROM users WHERE id = $1")
            .bind(user.as_uuid())
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn count(&self, sql: &'static str, user: UserId) -> i64 {
        sqlx::query_scalar(sql)
            .bind(user.as_uuid())
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

fn delete_bob() -> Value {
    json!({"password": PW, "username": "Bob"})
}

/// Wait for `check` to hold.
async fn eventually(check: impl AsyncFnMut() -> bool) {
    assert!(support::comes_true(check).await, "not in time");
}

#[sqlx::test(migrations = "./migrations")]
async fn deleting_needs_your_password(pool: sqlx::PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let bob = c.login("bob").await;
    let wrong = json!({"password": "not-it", "username": "bob"});
    let r = c.delete_account(&bob, wrong).await;
    assert_eq!(error_code(r).await, "wrong_password");
    // The username typed must be yours.
    let r = c
        .delete_account(&bob, json!({"password": PW, "username": "alice"}))
        .await;
    assert_eq!(error_code(r).await, "invalid_request");
    // An app without the feature isn't answered there.
    let r = c
        .http
        .post(c.url("/v1/account/delete"))
        .bearer_auth(&bob)
        .json(&delete_bob())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    let asked = c
        .count(
            "SELECT count(*) FROM account_deletions WHERE user_id = $1",
            c.s.bob,
        )
        .await;
    assert_eq!(asked, 0, "nothing asked");
    // Guessing is limited, like changing the password.
    let mut limited = false;
    for _ in 0..20 {
        let r = c
            .delete_account(&bob, json!({"password": "guess", "username": "bob"}))
            .await;
        if r.status() == StatusCode::TOO_MANY_REQUESTS {
            limited = true;
            break;
        }
    }
    assert!(limited, "guesses are limited");
}

#[sqlx::test(migrations = "./migrations")]
async fn deletion_waits_seven_days_and_sign_in_cancels_it(pool: sqlx::PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let bob = c.login("bob").await;
    let other_device = c.login("bob").await;
    let r = c.delete_account(&bob, delete_bob()).await;
    assert_eq!(r.status(), StatusCode::OK);
    let answer: DeleteAccountResponse = r.json().await.unwrap();
    let in_7_days = time::OffsetDateTime::now_utc() + time::Duration::days(7);
    assert!((answer.delete_at - in_7_days).abs() < time::Duration::minutes(1));
    // Every device is signed out at once, this one too.
    for token in [&bob, &other_device] {
        let r = c.get(token, "/v1/account").await;
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    }
    // Waiting: not deleted yet.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!c.deleted(c.s.bob).await);

    // Signing in cancels it, and says so.
    let r = c.sign_in("bob", PW).await;
    assert_eq!(r.status(), StatusCode::OK);
    let signed_in: LoginResponse = r.json().await.unwrap();
    assert!(signed_in.deletion_cancelled);
    c.asked_days_ago(c.s.bob, 8).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!c.deleted(c.s.bob).await, "cancelled for good");
    let r = c.sign_in("bob", PW).await;
    let again: LoginResponse = r.json().await.unwrap();
    assert!(!again.deletion_cancelled, "nothing to cancel");

    // So does signing in with a recovery code.
    let codes = yapp_server::recovery::renew(&c.pool, c.s.bob, PW)
        .await
        .unwrap();
    yapp_server::recovery::confirm_for(&c.pool, c.s.bob, codes.batch)
        .await
        .unwrap();
    let r = c.delete_account(&again.token, delete_bob()).await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = c
        .http
        .post(c.url("/v1/account/recover"))
        .header("yapp-features", ACCOUNT)
        .json(&json!({
            "username": "bob",
            "recovery_code": codes.shown[0],
            "new_password": "a-new-pw-123",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let recovered: LoginResponse = r.json().await.unwrap();
    assert!(recovered.deletion_cancelled);

    // Asked and left alone for 7 days: deleted.
    let r = c
        .delete_account(
            &recovered.token,
            json!({"password": "a-new-pw-123", "username": "bob"}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    c.asked_days_ago(c.s.bob, 6).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!c.deleted(c.s.bob).await, "6 days isn't 7");
    c.asked_days_ago(c.s.bob, 7).await;
    eventually(async || c.deleted(c.s.bob).await).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn after_deletion_messages_show_deleted_account(pool: sqlx::PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let said = c.say(&bob, "see you all").await;
    let r = c
        .http
        .patch(c.url("/v1/account/profile"))
        .bearer_auth(&bob)
        .json(&json!({
            "status_text": "Leaving",
            "local_time": true,
            "utc_offset_minutes": 60,
            "colour": "amber",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let r = c
        .http
        .put(c.url("/v1/account/dm-settings"))
        .bearer_auth(&bob)
        .header("yapp-features", "dm_requests.v1")
        .json(&json!({ "from": "existing" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let r = c
        .http
        .put(c.url("/v1/account/direct-settings"))
        .bearer_auth(&bob)
        .header("yapp-features", "calls.direct.v1")
        .json(&json!({ "connections": "never" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    // Nobody talks to him aside.
    let r = c
        .http
        .put(c.url("/v1/account/aside-settings"))
        .bearer_auth(&bob)
        .header("yapp-features", "voice.aside.v1")
        .json(&json!({ "reachable": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    c.delete_account(&bob, delete_bob()).await;
    c.asked_days_ago(c.s.bob, 7).await;
    eventually(async || c.deleted(c.s.bob).await).await;

    let kept = c.general(&alice).await;
    let kept = kept.iter().find(|m| m.id == said.id).unwrap();
    assert_eq!(kept.body, "see you all", "kept, as decision 19 says");
    assert_eq!(kept.author.display_name, "Deleted account");
    assert!(kept.author.username.starts_with("deleted-"));
    assert!(kept.author.avatar.is_none());
    // Gone from the workspace, and nothing personal kept.
    for (what, sql) in [
        (
            "memberships",
            "SELECT count(*) FROM memberships WHERE user_id = $1",
        ),
        (
            "sessions",
            "SELECT count(*) FROM sessions WHERE user_id = $1",
        ),
        (
            "read states",
            "SELECT count(*) FROM read_states WHERE user_id = $1",
        ),
        (
            "bio",
            "SELECT count(*) FROM users WHERE id = $1 AND bio <> ''",
        ),
        (
            "profile extras",
            "SELECT count(*) FROM users WHERE id = $1 AND (status_text IS NOT NULL \
             OR status_clear_at IS NOT NULL OR local_time OR utc_offset_minutes IS NOT NULL \
             OR colour IS NOT NULL)",
        ),
        (
            "who can message them",
            "SELECT count(*) FROM users WHERE id = $1 AND dm_from <> 'workspaces'",
        ),
        (
            "who can send them friend requests",
            "SELECT count(*) FROM users WHERE id = $1 AND friend_requests_from <> 'everyone'",
        ),
        (
            "who their calls connect to directly",
            "SELECT count(*) FROM users WHERE id = $1 AND direct_connections IS NOT NULL",
        ),
        (
            "whether others may talk to them aside",
            "SELECT count(*) FROM users WHERE id = $1 AND NOT aside_reachable",
        ),
    ] {
        assert_eq!(c.count(sql, c.s.bob).await, 0, "{what}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn deleting_my_messages_removes_them_in_the_background(pool: sqlx::PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let one = c.say(&bob, "first").await;
    let two = c.say(&bob, "second").await;
    let hers = c.say(&alice, "and mine stays").await;
    let r = c
        .delete_account(
            &bob,
            json!({"password": PW, "username": "bob", "delete_messages": true}),
        )
        .await;
    assert_eq!(r.status(), StatusCode::OK);
    c.asked_days_ago(c.s.bob, 7).await;
    eventually(async || {
        let now = c.general(&alice).await;
        [one.id, two.id].iter().all(|id| {
            now.iter()
                .any(|m| m.id == *id && m.deleted && m.body.is_empty())
        })
    })
    .await;
    let now = c.general(&alice).await;
    let kept = now.iter().find(|m| m.id == hers.id).unwrap();
    assert!(!kept.deleted);
    eventually(async || {
        c.count(
            "SELECT count(*) FROM account_deletions WHERE user_id = $1",
            c.s.bob,
        )
        .await
            == 0
    })
    .await;
}

#[sqlx::test(migrations = "./migrations")]
async fn an_owner_cannot_delete_without_handing_over(pool: sqlx::PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    // Alice owns Workspace A.
    let r = c
        .delete_account(&alice, json!({"password": PW, "username": "alice"}))
        .await;
    assert_eq!(error_code(r).await, "invalid_request");
    // Bob registered an app.
    sqlx::query(
        "INSERT INTO apps (id, manifest_id, developer_id, webhook_secret) \
         VALUES (gen_random_uuid(), 'com.example.bob', $1, 'x')",
    )
    .bind(c.s.bob.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    let r = c.delete_account(&bob, delete_bob()).await;
    assert_eq!(error_code(r).await, "invalid_request");
    sqlx::query("DELETE FROM apps")
        .execute(&c.pool)
        .await
        .unwrap();
    // The server's only admin.
    let admin = "UPDATE users SET instance_admin = true WHERE id = $1";
    sqlx::query(admin)
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let r = c.delete_account(&bob, delete_bob()).await;
    assert_eq!(error_code(r).await, "invalid_request");
    // With another admin, he may go. Nothing was asked before.
    sqlx::query(admin)
        .bind(c.s.carol.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let r = c.delete_account(&bob, delete_bob()).await;
    assert_eq!(r.status(), StatusCode::OK);
}

/// The server's two admins ask at the same moment: one goes, and the other hears that they're the
/// only one left.
#[sqlx::test(migrations = "./migrations")]
async fn of_two_admins_leaving_at_once_one_stays(pool: sqlx::PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (bob, bobs) = (c.s.bob, c.login("bob").await);
    let (carol, carols) = (c.s.carol, c.login("carol").await);
    let both = vec![bob.as_uuid(), carol.as_uuid()];
    let admins = "UPDATE users SET instance_admin = id = ANY($1)";
    let admins = sqlx::query(admins).bind(&both).execute(&c.pool);
    admins.await.unwrap();
    // Neither owns a workspace, which would keep them here too.
    let owns = "UPDATE memberships SET role = 'member' WHERE user_id = ANY($1)";
    let owns = sqlx::query(owns).bind(&both).execute(&c.pool);
    owns.await.unwrap();
    let carols_words = json!({ "password": PW, "username": "carol" });
    for first in [bob, carol] {
        let mut held = c.pool.begin().await.unwrap();
        sqlx::query("SELECT 1 FROM users WHERE id = ANY($1) FOR UPDATE")
            .bind(&both)
            .execute(&mut *held)
            .await
            .unwrap();
        let asks = async |who| match who == bob {
            true => c.delete_account(&bobs, delete_bob()).await,
            false => c.delete_account(&carols, carols_words.clone()).await,
        };
        let second = if first == bob { carol } else { bob };
        let (one, other) = c
            .one_behind_the_other(held, asks(first), asks(second))
            .await;
        let (goes, stays) = match one.status() {
            StatusCode::OK => (one, other),
            _ => (other, one),
        };
        assert_eq!(goes.status(), StatusCode::OK);
        assert_eq!(stays.status(), StatusCode::BAD_REQUEST);
        let why = stays.text().await.unwrap();
        assert!(why.contains("only admin"), "{why}");
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM account_deletions")
            .fetch_one(&c.pool)
            .await
            .unwrap();
        assert_eq!(left, 1);
        // Whoever went changes their mind.
        for undo in [
            "DELETE FROM account_deletions",
            "UPDATE sessions SET revoked_at = NULL",
        ] {
            sqlx::query(undo).execute(&c.pool).await.unwrap();
        }
    }
}

/// Whoever has `held` gets the row of `person` as well: nobody waiting for them has it.
async fn gets_the_row_too(held: &mut sqlx::PgTransaction<'static>, person: UserId) {
    // Before the database ends one of two that wait for each other, which it does after a second.
    sqlx::query("SET LOCAL lock_timeout = '500ms'")
        .execute(&mut **held)
        .await
        .unwrap();
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR UPDATE")
        .bind(person.as_uuid())
        .execute(&mut **held)
        .await
        .expect("the one who waits has it");
}

/// Emptying an account holds what was asked and then takes the account. Asking again waits for
/// it with empty hands, or each would wait for the other.
#[sqlx::test(migrations = "./migrations")]
async fn asking_again_waits_for_the_emptying_with_empty_hands(pool: sqlx::PgPool) {
    let c = Ctx::with_config(pool, Config::default()).await;
    let bob = c.login("bob").await;
    let r = c.delete_account(&bob, delete_bob()).await;
    assert_eq!(r.status(), StatusCode::OK);
    sqlx::query("UPDATE sessions SET revoked_at = NULL")
        .execute(&c.pool)
        .await
        .unwrap();
    let asked = "SELECT 1 FROM account_deletions WHERE user_id = ANY($1) FOR UPDATE";
    let mut held = c.hold(asked, &[c.s.bob.as_uuid()]).await;
    let emptying = async {
        c.someone_waits().await;
        gets_the_row_too(&mut held, c.s.bob).await;
        held.commit().await.unwrap();
    };
    let (again, ()) = tokio::join!(c.delete_account(&bob, delete_bob()), emptying);
    assert_eq!(again.status(), StatusCode::OK);
}

/// Workspaces and their rooms come before people, everywhere: emptying an account waits for a
/// workspace without the server's admins in hand.
#[sqlx::test(migrations = "./migrations")]
async fn emptying_waits_for_a_workspace_without_the_admins(pool: sqlx::PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    sqlx::query("UPDATE users SET instance_admin = true WHERE id = $1")
        .bind(c.s.alice.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let bob = c.login("bob").await;
    c.delete_account(&bob, delete_bob()).await;
    let theirs = "SELECT 1 FROM workspaces WHERE id = ANY($1) FOR UPDATE";
    let mut held = c.hold(theirs, &[c.s.ws_a.as_uuid()]).await;
    c.asked_days_ago(c.s.bob, 7).await;
    let waits = "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE wait_event_type = 'Lock' \
                 AND datname = current_database() AND query LIKE '%FOR KEY SHARE OF w%')";
    let waits = async || sqlx::query_scalar(waits).fetch_one(&c.pool).await.unwrap();
    eventually(waits).await;
    gets_the_row_too(&mut held, c.s.alice).await;
    held.commit().await.unwrap();
    eventually(async || c.deleted(c.s.bob).await).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_deleted_username_cannot_be_taken_for_a_while(pool: sqlx::PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let bob = c.login("bob").await;
    c.delete_account(&bob, delete_bob()).await;
    c.asked_days_ago(c.s.bob, 7).await;
    eventually(async || c.deleted(c.s.bob).await).await;

    sqlx::query("UPDATE users SET instance_admin = true WHERE id = $1")
        .bind(c.s.alice.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let alice = c.login("alice").await;
    let invite = |token: String| {
        let c = &c;
        async move {
            let r = c
                .http
                .post(c.url("/v1/invites"))
                .bearer_auth(token)
                .json(&json!({}))
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::OK);
            r.json::<Value>().await.unwrap()["code"]
                .as_str()
                .unwrap()
                .to_owned()
        }
    };
    let register = |code: String| {
        let c = &c;
        async move {
            c.http
                .post(c.url("/v1/accounts"))
                .json(&json!({
                    "invite": code,
                    "username": "BOB",
                    "display_name": "Not Bob",
                    "password": "pw-new-person-1",
                }))
                .send()
                .await
                .unwrap()
        }
    };
    let r = register(invite(alice.clone()).await).await;
    assert_eq!(error_code(r).await, "username_taken");
    // Once the hold is over, it's free.
    sqlx::query("UPDATE held_usernames SET held_until = now() - interval '1 second'")
        .execute(&c.pool)
        .await
        .unwrap();
    let r = register(invite(alice).await).await;
    assert_eq!(r.status(), StatusCode::OK);
}

/// A tombstone's name is `deleted-` and part of the account's id, which others can see.
/// Nobody may sign up as one: taken early, it would block that account's deletion; taken
/// later, it would pose as someone who left.
#[sqlx::test(migrations = "./migrations")]
async fn nobody_signs_up_as_a_deleted_account(pool: sqlx::PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    sqlx::query("UPDATE users SET instance_admin = true WHERE id = $1")
        .bind(c.s.alice.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let alice = c.login("alice").await;
    for username in ["deleted-0123456789abcdef01234567", "Deleted-Someone"] {
        let r = c
            .http
            .post(c.url("/v1/invites"))
            .bearer_auth(&alice)
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        let code = r.json::<Value>().await.unwrap()["code"]
            .as_str()
            .unwrap()
            .to_owned();
        let r = c
            .http
            .post(c.url("/v1/accounts"))
            .json(&json!({
                "invite": code,
                "username": username,
                "display_name": "Someone",
                "password": "pw-new-person-1",
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(error_code(r).await, "username_taken", "{username}");
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn a_deleted_account_signs_in_nowhere(pool: sqlx::PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let bob = c.login("bob").await;
    let codes = yapp_server::recovery::renew(&c.pool, c.s.bob, PW)
        .await
        .unwrap();
    yapp_server::recovery::confirm_for(&c.pool, c.s.bob, codes.batch)
        .await
        .unwrap();
    c.delete_account(&bob, delete_bob()).await;
    c.asked_days_ago(c.s.bob, 7).await;
    eventually(async || c.deleted(c.s.bob).await).await;

    let r = c.sign_in("bob", PW).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    let r = c
        .http
        .post(c.url("/v1/account/recover"))
        .json(&json!({
            "username": "bob",
            "recovery_code": codes.shown[1],
            "new_password": "a-new-pw-123",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(error_code(r).await, "invalid_recovery");
    let left = c
        .count(
            "SELECT count(*) FROM recovery_codes WHERE user_id = $1",
            c.s.bob,
        )
        .await;
    assert_eq!(left, 0);
}

/// Every column that points at `users`, and whether an emptied account's rows there stay
/// (they record what others see or what moderators need) or must be gone. A new table
/// that points at `users` is listed here, so a deletion never forgets it.
const KEPT: &[(&str, &str)] = &[
    ("messages", "author_id"),
    ("message_reactions", "user_id"),
    ("poll_votes", "user_id"),
    ("pins", "pinned_by"),
    ("audit_log", "actor_id"),
    ("audit_log", "target_user_id"),
    ("reports", "reporter_id"),
    ("reports", "target_user_id"),
    ("reports", "handled_by"),
    ("report_snapshots", "author_id"),
    ("workspace_bans", "user_id"),
    ("workspace_bans", "banned_by"),
    ("custom_emoji", "created_by"),
    ("sounds", "created_by"),
    ("stickers", "created_by"),
    ("look_pictures", "sent_by"),
    ("workspace_looks", "changed_by"),
    ("invites", "created_by"),
    // That somebody answered stays on the card, as their messages do.
    ("app_asks", "answered_by"),
    ("app_installations", "installed_by"),
    ("app_installations", "token_holder"),
    ("bot_tokens", "made_by"),
    ("apps", "developer_id"),
    ("app_installations", "bot_id"),
    ("official_bots", "bot_id"),
    // A direct conversation keeps both its people, so the other keeps it.
    ("channel_members", "user_id"),
    ("account_deletions", "user_id"),
    // Keeping the peace (slice 5b): who acted, as with `workspace_bans.banned_by`.
    ("member_timeouts", "by_user"),
    ("voice_mutes", "by_user"),
    ("channel_bans", "banned_by"),
    // Who gave a role: the holder keeps it. The account's own go with its membership.
    ("member_roles", "given_by"),
    ("word_filters", "created_by"),
    ("workspace_lockdowns", "started_by"),
    // Incoming webhooks: who made one, as with `invites.created_by`; its bot is no person.
    ("webhooks", "created_by"),
    ("webhooks", "secrets_holder"),
    ("webhooks", "bot_id"),
    // An agent's bot is no person either. Who stopped one is as with `member_timeouts.by_user`.
    ("agents", "bot_id"),
    ("agents", "stopped_by"),
    // Only ever an agent's bot: the version from before it changed a page.
    ("workspace_doc_versions", "before_agent"),
    // Docs belong to the server: who changed one last, and whose an edit was, as with
    // `messages.author_id`. The edits go after a week.
    ("workspace_doc_versions", "changed_by"),
    ("workspace_doc_texts", "changed_by"),
    ("workspace_doc_edits", "user_id"),
    ("workspace_docs", "deleted_by"),
    ("workspace_docs", "made_by"),
    // What they said about a doc, and that they closed a thread.
    ("doc_comments", "author_id"),
    ("doc_comments", "done_by"),
    ("doc_mentions", "by_id"),
];

const EMPTIED: &[(&str, &str)] = &[
    ("game_players", "user_id"),
    ("sessions", "user_id"),
    ("memberships", "user_id"),
    ("read_states", "user_id"),
    ("attachments", "uploader_id"),
    ("profile_images", "user_id"),
    ("user_blocks", "blocker_id"),
    ("user_blocks", "blocked_id"),
    ("stickers", "owner_id"),
    ("saved_messages", "user_id"),
    ("channel_mutes", "user_id"),
    ("app_interactions", "user_id"),
    ("scheduled_messages", "author_id"),
    ("thread_follows", "user_id"),
    ("recovery_codes", "user_id"),
    ("message_reminders", "user_id"),
    // Where others mentioned them in docs.
    ("doc_mentions", "user_id"),
    // Whom they named in docs that wasn't told yet: with their blocks gone, nobody is.
    ("doc_names", "user_id"),
    ("doc_names", "by_id"),
    // Keeping the peace (slice 5b): their unposted held messages, a time-out on them,
    // and slow mode's note of when they last posted.
    ("held_messages", "author_id"),
    ("member_timeouts", "user_id"),
    ("voice_mutes", "user_id"),
    ("channel_bans", "user_id"),
    ("calls_kept", "caller_id"),
    ("slow_mode_posts", "user_id"),
    ("account_exports", "user_id"),
    // Two-step sign-in's sealed secret, and passkeys.
    ("two_factor", "user_id"),
    ("passkeys", "user_id"),
    // What they did with their apps that counts against a limit (Connect slice 1).
    ("app_developer_actions", "developer_id"),
    // Personal AI tokens (Connect slice 6): revoked when deletion is asked for, gone
    // with the account.
    ("access_tokens", "user_id"),
    // Their agents go with them, and with those where they were let in.
    ("agents", "owner_id"),
    ("agent_places", "let_in_by"),
    // Friends: friendships and friend requests, both ways.
    ("friendships", "user_lo"),
    ("friendships", "user_hi"),
    ("friend_requests", "from_id"),
    ("friend_requests", "to_id"),
    // A temporary voice room goes on for whoever is in it, as nobody's.
    ("temporary_rooms", "made_by"),
    // A panel stays for the channel, whoever added it.
    ("app_panels", "added_by"),
    ("bot_voice_rooms", "allowed_by"),
    ("agent_tab_channels", "allowed_by"),
    // That they were among those who wrote a doc's version. The version stays.
    ("workspace_doc_authors", "user_id"),
    // Who added a picture to a page, which only their export asks. The picture stays.
    ("workspace_doc_pictures", "added_by"),
];

/// A temporary room that ends while someone who was in it is being deleted ends first,
/// whatever was theirs in it, and the deletion goes on.
#[sqlx::test(migrations = "./migrations")]
async fn a_room_ending_meanwhile_doesnt_hold_up_the_deletion(pool: sqlx::PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let bob = c.login("bob").await;
    c.delete_account(&bob, delete_bob()).await;
    for seed in [
        "INSERT INTO channel_members (channel_id, user_id) VALUES ($2, $1)",
        "INSERT INTO temporary_rooms (channel_id, workspace_id, made_by) \
         SELECT id, workspace_id, $1 FROM channels WHERE id = $2",
    ] {
        sqlx::query(seed)
            .bind(c.s.bob.as_uuid())
            .bind(c.s.a_general.as_uuid())
            .execute(&c.pool)
            .await
            .unwrap();
    }
    let mut ending = c.pool.begin().await.unwrap();
    // Well before the database would break a deadlock by itself.
    sqlx::query("SET LOCAL lock_timeout = '300ms'")
        .execute(&mut *ending)
        .await
        .unwrap();
    sqlx::query("SELECT 1 FROM channels WHERE id = $1 FOR UPDATE")
        .bind(c.s.a_general.as_uuid())
        .execute(&mut *ending)
        .await
        .unwrap();
    c.asked_days_ago(c.s.bob, 7).await;
    c.someone_waits().await;
    sqlx::query("DELETE FROM channels WHERE id = $1")
        .bind(c.s.a_general.as_uuid())
        .execute(&mut *ending)
        .await
        .expect("ending waits for nobody who waits for it");
    assert!(!c.deleted(c.s.bob).await);
    ending.commit().await.unwrap();
    eventually(async || c.deleted(c.s.bob).await).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn an_emptied_account_leaves_nothing_personal_in_any_table(pool: sqlx::PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let bob = c.login("bob").await;
    let said = c.say(&bob, "remind me later").await;
    // A reminder of his own, as Remind me keeps them.
    sqlx::query(
        "INSERT INTO message_reminders (user_id, message_id, remind_at) \
         VALUES ($1, $2, now() + interval '1 day')",
    )
    .bind(c.s.bob.as_uuid())
    .bind(said.id.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    for seed in [
        "INSERT INTO held_messages (id, channel_id, author_id, client_message_id, body, matched) \
         VALUES (gen_random_uuid(), $2, $1, gen_random_uuid(), 'held words', 'held')",
        "INSERT INTO member_timeouts (workspace_id, user_id, until) \
         VALUES ($3, $1, now() + interval '1 day')",
        "INSERT INTO voice_mutes (workspace_id, user_id, until) \
         SELECT $3, $1, now() + interval '1 day' WHERE $2::uuid IS NOT NULL",
        "INSERT INTO channel_bans (channel_id, user_id) \
         SELECT $2, $1 WHERE $3::uuid IS NOT NULL",
        "INSERT INTO slow_mode_posts (channel_id, user_id, posted_at) VALUES ($2, $1, now())",
        "INSERT INTO temporary_rooms (channel_id, workspace_id, made_by) VALUES ($2, $3, $1)",
        "INSERT INTO app_developer_actions (developer_id, action) \
         SELECT $1, 'register' WHERE $2::uuid IS NOT NULL AND $3::uuid IS NOT NULL",
        "WITH doc AS (INSERT INTO workspace_docs (id, workspace_id) \
         SELECT gen_random_uuid(), $3 WHERE $2::uuid IS NOT NULL RETURNING id) \
         INSERT INTO doc_mentions (id, doc_id, user_id, line) \
         SELECT gen_random_uuid(), id, $1, '@bob' FROM doc",
        "WITH doc AS (INSERT INTO workspace_docs (id, workspace_id) \
         SELECT gen_random_uuid(), $3 WHERE $2::uuid IS NOT NULL RETURNING id) \
         INSERT INTO doc_names (doc_id, user_id, by_id, at_char, as_of) \
         SELECT id, $1, $1, 3, 0 FROM doc",
        "WITH doc AS (INSERT INTO workspace_docs (id, workspace_id) \
         SELECT gen_random_uuid(), $3 WHERE $2::uuid IS NOT NULL RETURNING id), \
         picture AS (INSERT INTO workspace_doc_pictures \
         (id, doc_id, size, content_type, width, height, added_by) \
         SELECT gen_random_uuid(), id, 1, 'image/png', 1, 1, $1 FROM doc) \
         INSERT INTO workspace_doc_authors (doc_id, version, user_id) SELECT id, 1, $1 FROM doc",
        "INSERT INTO inbox_items (user_id, message_id, kind) \
         SELECT $1, id, 'mention' FROM messages WHERE channel_id = $2 AND $3::uuid IS NOT NULL",
        "INSERT INTO calls_kept (channel_id, caller_id, started_at, stopped_at) \
         SELECT $2, $1, now(), now() WHERE $3::uuid IS NOT NULL",
    ] {
        sqlx::query(seed)
            .bind(c.s.bob.as_uuid())
            .bind(c.s.a_general.as_uuid())
            .bind(c.s.ws_a.as_uuid())
            .execute(&c.pool)
            .await
            .unwrap();
    }
    // Two-step sign-in, on.
    sqlx::query(
        "INSERT INTO two_factor (user_id, secret_ct, nonce, enabled_at) \
         VALUES ($1, '\\x00', decode(repeat('00', 24), 'hex'), now())",
    )
    .bind(c.s.bob.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    // A passkey.
    sqlx::query(
        "INSERT INTO passkeys (id, user_id, credential_id, credential, domain, name) \
         VALUES (gen_random_uuid(), $1, '\\x01', '{}', 'example.org', 'My phone')",
    )
    .bind(c.s.bob.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE users SET passkey_handle = gen_random_uuid() WHERE id = $1")
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    // A personal AI token, and a call its AI tool made (Recent use goes with it).
    let ai_token = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO access_tokens (id, user_id, workspace_id, name, scopes, token_hash, \
         expires_at) VALUES ($1, $2, $3, 'AI', '{channels:read}', '\\x01', \
         now() + interval '30 days')",
    )
    .bind(ai_token)
    .bind(c.s.bob.as_uuid())
    .bind(c.s.ws_a.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO access_token_calls (id, token_id, tool, result_count, search) \
         VALUES ($1, $2, 'search_messages', 1, 'secret plans')",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(ai_token)
    .execute(&c.pool)
    .await
    .unwrap();
    // A panel he added, of an app of Alice's.
    let alice = c.login("alice").await;
    let panel = "[[widgets]]\nid = \"scores\"\nslot = \"channel.panel\"\ntitle = \"Scores\"\n";
    let app = (c.bot_app(&alice, "com.example.game", &["widgets"], panel)).await;
    // A game's program knows him by a number, and has heard of it.
    sqlx::query("INSERT INTO game_players (installation_id, user_id, told) VALUES ($1, $2, true)")
        .bind(app.installation.id.as_uuid())
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO app_panels (installation_id, panel_id, channel_id, added_by) \
         VALUES ($1, 'scores', $2, $3)",
    )
    .bind(app.installation.id.as_uuid())
    .bind(c.s.a_general.as_uuid())
    .bind(c.s.bob.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO bot_voice_rooms (installation_id, channel_id, allowed_by) VALUES ($1, $2, $3)",
    )
    .bind(app.installation.id.as_uuid())
    .bind(c.s.a_general.as_uuid())
    .bind(c.s.bob.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    // An agent of his, let into a doc.
    let agent = c.bot_app(&alice, "com.example.agent", &["messages:read"], "");
    let agent = agent.await.installation.id.as_uuid();
    for seed in [
        "UPDATE apps SET made = true, agent = true \
         WHERE id = (SELECT app_id FROM app_installations WHERE id = $1) AND $2::uuid IS NOT NULL",
        "INSERT INTO agents (installation_id, bot_id, owner_id) \
         SELECT id, bot_id, $2 FROM app_installations WHERE id = $1",
        "INSERT INTO agent_places (bot_id, doc_id, may, let_in_by) \
         SELECT g.bot_id, (SELECT id FROM workspace_docs LIMIT 1), 'read', $2 \
         FROM agents g WHERE g.installation_id = $1",
    ] {
        let seed = sqlx::query(seed).bind(agent).bind(c.s.bob.as_uuid());
        assert_eq!(seed.execute(&c.pool).await.unwrap().rows_affected(), 1);
    }
    // And he let somebody else's make tabs in a channel.
    let hers = c.bot_app(&alice, "com.example.hers", &["messages:read"], "");
    let hers = hers.await.installation.id.as_uuid();
    for (seed, who) in [
        (
            "INSERT INTO agents (installation_id, bot_id, owner_id) \
             SELECT id, bot_id, $2 FROM app_installations WHERE id = $1",
            c.s.alice,
        ),
        (
            "INSERT INTO agent_tab_channels (installation_id, channel_id, allowed_by) \
             SELECT $1, id, $2 FROM channels WHERE name = 'general' LIMIT 1",
            c.s.bob,
        ),
    ] {
        let seed = sqlx::query(seed).bind(hers).bind(who.as_uuid());
        assert_eq!(seed.execute(&c.pool).await.unwrap().rows_affected(), 1);
    }
    // And an export waiting to be downloaded.
    sqlx::query(
        "INSERT INTO account_exports (id, user_id, state, size, ready_at, expires_at) \
         VALUES ($1, $2, 'ready', 0, now(), now() + interval '7 days')",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(c.s.bob.as_uuid())
    .execute(&c.pool)
    .await
    .unwrap();
    c.delete_account(&bob, delete_bob()).await;
    c.asked_days_ago(c.s.bob, 7).await;
    eventually(async || c.deleted(c.s.bob).await).await;

    let room: String = sqlx::query_scalar("SELECT name FROM channels WHERE id = $1")
        .bind(c.s.a_general.as_uuid())
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(room, "room", "a room isn't named after them any more");

    let pointing: Vec<(String, String)> = sqlx::query_as(
        "SELECT cl.relname::text, a.attname::text FROM pg_constraint k \
         JOIN pg_class cl ON cl.oid = k.conrelid \
         JOIN pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = k.conkey[1] \
         WHERE k.contype = 'f' AND k.confrelid = 'users'::regclass ORDER BY 1, 2",
    )
    .fetch_all(&c.pool)
    .await
    .unwrap();
    let undecided: Vec<String> = pointing
        .iter()
        .filter(|(t, c)| {
            let pair = (t.as_str(), c.as_str());
            !KEPT.contains(&pair) && !EMPTIED.contains(&pair)
        })
        .map(|(t, c)| format!("{t}.{c}"))
        .collect();
    let stale: Vec<_> = KEPT
        .iter()
        .chain(EMPTIED)
        .filter(|(t, c)| !pointing.iter().any(|(pt, pc)| pt == t && pc == c))
        .collect();
    assert!(
        stale.is_empty(),
        "listed but not pointing at users: {stale:?}"
    );
    assert!(
        undecided.is_empty(),
        "these point at users: decide whether deletion empties them: {undecided:?}"
    );
    for (table, column) in &pointing {
        if !EMPTIED.contains(&(table.as_str(), column.as_str())) {
            continue;
        }
        // Safe: both names were just found in EMPTIED, a list of literals.
        let left: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT count(*) FROM {table} WHERE {column} = $1"
        )))
        .bind(c.s.bob.as_uuid())
        .fetch_one(&c.pool)
        .await
        .unwrap();
        assert_eq!(
            left, 0,
            "{table}.{column} still holds the deleted account's rows"
        );
    }
    let panels: i64 = sqlx::query_scalar("SELECT count(*) FROM app_panels")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(panels, 1, "a panel stays for the channel");
    let tabs: i64 = sqlx::query_scalar("SELECT count(*) FROM agent_tab_channels")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(tabs, 1, "the channel's yes stays, without who gave it");
    let handle: Option<uuid::Uuid> =
        sqlx::query_scalar("SELECT passkey_handle FROM users WHERE id = $1")
            .bind(c.s.bob.as_uuid())
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(handle, None, "what their devices know them by goes too");
    // Activity names its owner without a foreign key, so it isn't among those above.
    let items: i64 = sqlx::query_scalar("SELECT count(*) FROM inbox_items")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(items, 0, "what needed them goes with the account");
    // Recent use points at the token, not the account: it went with the token.
    let calls: i64 = sqlx::query_scalar("SELECT count(*) FROM access_token_calls")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(calls, 0, "AI tool calls go with the account's tokens");
}

#[sqlx::test(migrations = "./migrations")]
async fn what_you_wrote_to_a_bot_with_your_answer_goes_with_you(pool: sqlx::PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let asks = c.say(&alice, "Asks for a yes").await;
    c.answered_ask(asks.id, c.s.bob).await;
    let r = c.delete_account(&bob, delete_bob()).await;
    assert!(r.status().is_success());
    c.asked_days_ago(c.s.bob, 8).await;
    eventually(async || c.deleted(c.s.bob).await).await;
    let left = "SELECT count(*) FROM app_asks WHERE answered_by = $1 AND answer = 'no' \
                AND answer_says IS NULL";
    // That it was answered stays, under "Deleted account".
    assert_eq!(c.count(left, c.s.bob).await, 1);
}

/// Uninstalling a bot holds its installation and then wants its asks: emptying an account, which
/// needs both, takes them in that order too.
#[sqlx::test(migrations = "./migrations")]
async fn emptying_waits_for_an_app_without_an_ask_in_hand(pool: sqlx::PgPool) {
    let c = Ctx::with_config(pool, quick()).await;
    let (alice, bob) = (c.login("alice").await, c.login("bob").await);
    let app = c
        .bot_app(&alice, "com.example.game", &["messages:read"], "")
        .await;
    sqlx::query("INSERT INTO game_players (installation_id, user_id, told) VALUES ($1, $2, true)")
        .bind(app.installation.id.as_uuid())
        .bind(c.s.bob.as_uuid())
        .execute(&c.pool)
        .await
        .unwrap();
    let asks = c.say(&alice, "Asks for a yes").await;
    c.answered_ask(asks.id, c.s.bob).await;
    let r = c.delete_account(&bob, delete_bob()).await;
    assert!(r.status().is_success());
    let theirs = "SELECT 1 FROM app_installations WHERE id = ANY($1) FOR UPDATE";
    let mut held = c.hold(theirs, &[app.installation.id.as_uuid()]).await;
    c.asked_days_ago(c.s.bob, 8).await;
    c.someone_waits().await;
    sqlx::query("SELECT 1 FROM app_asks WHERE answered_by = $1 FOR UPDATE NOWAIT")
        .bind(c.s.bob.as_uuid())
        .execute(&mut *held)
        .await
        .expect("the one who waits has the ask");
    held.commit().await.unwrap();
    eventually(async || c.deleted(c.s.bob).await).await;
}
