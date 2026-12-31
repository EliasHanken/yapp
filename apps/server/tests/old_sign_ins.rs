//! Sign-ins that ended are forgotten after 30 days, and so is where a recovery code was used
//! from.

use std::time::Duration;

use sqlx::PgPool;
use yapp_domain::{UserId, Username};
use yapp_server::auth::{SessionMeta, authenticate, create_session, login_standing};
use yapp_server::old_sign_ins::{BATCH, Forgotten, KEEP_DAYS, sweep};
use yapp_server::testing::seed_basic;

const NOTHING: Forgotten = Forgotten {
    sign_ins: 0,
    recovery_addresses: 0,
};

/// A sign-in of `user` called `label`: it began, was signed out (if it was) and expires at
/// these times, as Postgres intervals from now.
async fn sign_in(
    pool: &PgPool,
    user: UserId,
    label: &str,
    began: &str,
    signed_out: Option<&str>,
    expires: &str,
) {
    sqlx::query(
        "INSERT INTO sessions (id, user_id, token_hash, label, client_key, \
                               created_at, revoked_at, expires_at) \
         VALUES (gen_random_uuid(), $1, sha256(convert_to($2, 'UTF8')), $2, '192.0.2.7', \
                 now() + $3::interval, now() + $4::interval, now() + $5::interval)",
    )
    .bind(user.as_uuid())
    .bind(label)
    .bind(began)
    .bind(signed_out)
    .bind(expires)
    .execute(pool)
    .await
    .unwrap();
}

async fn labels(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar("SELECT label FROM sessions ORDER BY label")
        .fetch_all(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn a_sign_in_goes_30_days_after_it_ended_and_not_a_day_sooner(pool: PgPool) {
    let alice = seed_basic(&pool).await.alice;
    for (label, began, signed_out, expires) in [
        ("expired 30 days ago", "-37 days", None, "-30 days"),
        ("expired 29 days ago", "-36 days", None, "-29 days"),
        (
            "signed out 30 days ago",
            "-31 days",
            Some("-30 days"),
            "-24 days",
        ),
        (
            "signed out 29 days ago",
            "-30 days",
            Some("-29 days"),
            "-23 days",
        ),
        (
            "signed out a minute short",
            "-31 days",
            Some("-30 days +1 minute"),
            "-24 days",
        ),
        // Revoked long after it expired, as a password change does: over when it expired.
        (
            "expired, then revoked",
            "-40 days",
            Some("-1 day"),
            "-33 days",
        ),
        // However long ago it began.
        ("still signed in", "-90 days", None, "1 day"),
    ] {
        sign_in(&pool, alice, label, began, signed_out, expires).await;
    }
    let forgotten = sweep(&pool).await.unwrap();
    assert_eq!(
        forgotten,
        Forgotten {
            sign_ins: 3,
            ..NOTHING
        }
    );
    let kept = [
        "expired 29 days ago",
        "signed out 29 days ago",
        "signed out a minute short",
        "still signed in",
    ];
    assert_eq!(labels(&pool).await, kept);

    assert_eq!(
        sweep(&pool).await.unwrap(),
        NOTHING,
        "a second time does nothing"
    );
    assert_eq!(labels(&pool).await, kept);
}

#[sqlx::test(migrations = "./migrations")]
async fn forgetting_ends_no_sign_in_and_no_networks_trust(pool: PgPool) {
    let s = seed_basic(&pool).await;
    let (token, _) = create_session(&pool, s.alice, SessionMeta::default().label)
        .await
        .unwrap();
    // Signed in 29 days ago, and out at once: the longest a trusted address can have waited.
    sign_in(
        &pool,
        s.alice,
        "out",
        "-29 days",
        Some("-29 days"),
        "-22 days",
    )
    .await;
    sweep(&pool).await.unwrap();
    authenticate(&pool, &token).await.unwrap();
    let alice = Username::parse("alice").unwrap();
    let standing = login_standing(&pool, &alice, "192.0.2.7").await.unwrap();
    assert!(standing.trusted);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_used_recovery_code_loses_its_address_after_30_days_and_keeps_its_record(pool: PgPool) {
    let alice = seed_basic(&pool).await.alice;
    for (n, used) in [(1, Some("-30 days")), (2, Some("-29 days")), (3, None)] {
        sqlx::query(
            "INSERT INTO recovery_codes (id, user_id, batch, code_hash, used_at, used_from) \
             VALUES (gen_random_uuid(), $1, gen_random_uuid(), decode(lpad($2::text, 2, '0'), 'hex'), \
                     now() + $3::interval, CASE WHEN $3 IS NULL THEN NULL ELSE '192.0.2.7' END)",
        )
        .bind(alice.as_uuid())
        .bind(n)
        .bind(used)
        .execute(&pool)
        .await
        .unwrap();
    }
    // Somebody holds it.
    let mut held = pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM recovery_codes FOR UPDATE")
        .execute(&mut *held)
        .await
        .unwrap();
    let forgotten = tokio::time::timeout(Duration::from_secs(20), sweep(&pool))
        .await
        .expect("it waited for a held row")
        .unwrap();
    assert_eq!(forgotten, NOTHING);
    held.rollback().await.unwrap();

    let forgotten = sweep(&pool).await.unwrap();
    assert_eq!(
        forgotten,
        Forgotten {
            recovery_addresses: 1,
            ..NOTHING
        }
    );
    let codes: Vec<(bool, Option<String>)> = sqlx::query_as(
        "SELECT used_at IS NOT NULL, used_from FROM recovery_codes ORDER BY code_hash",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let address = Some("192.0.2.7".to_owned());
    assert_eq!(codes, [(true, None), (true, address), (false, None)]);
    assert_eq!(sweep(&pool).await.unwrap(), NOTHING);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_long_backlog_goes_in_batches_and_waits_for_nobody(pool: PgPool) {
    let alice = seed_basic(&pool).await.alice;
    let backlog = i64::from(BATCH) * 2 + 1;
    sqlx::query(
        "INSERT INTO sessions (id, user_id, token_hash, expires_at) \
         SELECT gen_random_uuid(), $1, sha256(int8send(n)), now() - make_interval(days => $2) \
         FROM generate_series(1, $3) n",
    )
    .bind(alice.as_uuid())
    .bind(KEEP_DAYS)
    .bind(backlog)
    .execute(&pool)
    .await
    .unwrap();
    // Writes down how many rows each statement deletes.
    for sql in [
        "CREATE TABLE deleted_at_once (n int8)",
        "CREATE FUNCTION write_down() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN INSERT INTO deleted_at_once SELECT count(*) FROM gone; RETURN NULL; END $$",
        "CREATE TRIGGER write_down AFTER DELETE ON sessions REFERENCING OLD TABLE AS gone \
         FOR EACH STATEMENT EXECUTE FUNCTION write_down()",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
    // Somebody holds one of them.
    let mut held = pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM sessions LIMIT 1 FOR UPDATE")
        .execute(&mut *held)
        .await
        .unwrap();
    let forgotten = tokio::time::timeout(Duration::from_secs(20), sweep(&pool))
        .await
        .expect("it waited for a held row")
        .unwrap();
    assert_eq!(forgotten.sign_ins, u64::from(BATCH) * 2);
    let most: i64 = sqlx::query_scalar("SELECT max(n) FROM deleted_at_once")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(most, i64::from(BATCH));

    held.rollback().await.unwrap();
    assert_eq!(
        sweep(&pool).await.unwrap().sign_ins,
        1,
        "the held one goes next time"
    );
}
