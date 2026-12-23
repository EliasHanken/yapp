#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sqlx::PgPool;
use yapp_domain::{UserId, Username};
use yapp_protocol::http::UserDto;
use yapp_server::auth::{
    LoginLimiter, MAX_LABEL_CHARS, SessionMeta, SessionRow, authenticate, hash_password, revoke,
    session_label, verify_password,
};
use yapp_server::config::check_bind;
use yapp_server::error::AppError;
use yapp_server::testing::seed_basic_with_hash;

async fn seeded(pool: &PgPool) -> yapp_server::testing::Seeded {
    let hash = hash_password("correct horse").unwrap();
    seed_basic_with_hash(pool, &hash).await
}

fn name(s: &str) -> Username {
    Username::parse(s).unwrap()
}

/// Sign in with no two-step code (these accounts don't use it).
async fn login(
    pool: &PgPool,
    username: &Username,
    password: &str,
    meta: SessionMeta<'_>,
) -> Result<(String, SessionRow, UserDto), AppError> {
    let key = yapp_server::two_factor::Key::random().unwrap();
    let code = yapp_server::two_factor::SignInCode {
        key: &key,
        code: None,
    };
    yapp_server::auth::login(pool, username, password, code, meta).await
}

#[test]
fn password_hash_roundtrip_uses_argon2id() {
    let h = hash_password("pw-1").unwrap();
    assert!(h.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"), "{h}");
    assert!(verify_password("pw-1", &h));
    assert!(!verify_password("pw-2", &h));
    assert!(!verify_password("pw-1", "not a hash"));
}

#[sqlx::test(migrations = "./migrations")]
async fn login_succeeds_and_token_authenticates(pool: PgPool) {
    let s = seeded(&pool).await;
    let (token, session, user) = login(
        &pool,
        &name("Alice"),
        "correct horse",
        SessionMeta::default(),
    )
    .await
    .unwrap();
    assert!(token.starts_with("yapp_s_"));
    assert_eq!(token.len(), "yapp_s_".len() + 43); // 32 bytes base64url, no padding
    assert_eq!(user.id, s.alice);
    let authed = authenticate(&pool, &token).await.unwrap();
    assert_eq!(authed.user.id, s.alice);
    assert_eq!(authed.session_id, session.id);
}

#[sqlx::test(migrations = "./migrations")]
async fn wrong_password_and_unknown_user_same_error(pool: PgPool) {
    seeded(&pool).await;
    let a = login(&pool, &name("alice"), "wrong", SessionMeta::default())
        .await
        .unwrap_err();
    let b = login(
        &pool,
        &name("nobody"),
        "correct horse",
        SessionMeta::default(),
    )
    .await
    .unwrap_err();
    assert!(matches!(a, AppError::Unauthorized));
    assert!(matches!(b, AppError::Unauthorized));
    assert_eq!(a.to_string(), b.to_string());
}

#[sqlx::test(migrations = "./migrations")]
async fn expired_and_revoked_tokens_rejected(pool: PgPool) {
    seeded(&pool).await;
    let (t1, s1, _) = login(
        &pool,
        &name("alice"),
        "correct horse",
        SessionMeta::default(),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE sessions SET expires_at = now() - interval '1 second' WHERE id = $1")
        .bind(s1.id.as_uuid())
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        authenticate(&pool, &t1).await,
        Err(AppError::Unauthorized)
    ));

    let (t2, s2, _) = login(
        &pool,
        &name("alice"),
        "correct horse",
        SessionMeta::default(),
    )
    .await
    .unwrap();
    revoke(&pool, s2.id).await.unwrap();
    assert!(matches!(
        authenticate(&pool, &t2).await,
        Err(AppError::Unauthorized)
    ));
    assert!(matches!(
        authenticate(&pool, "yapp_s_garbage").await,
        Err(AppError::Unauthorized)
    ));
    assert!(matches!(
        authenticate(&pool, "").await,
        Err(AppError::Unauthorized)
    ));
}

#[sqlx::test(migrations = "./migrations")]
async fn token_is_not_stored_in_plaintext(pool: PgPool) {
    seeded(&pool).await;
    let (token, session, _) = login(
        &pool,
        &name("alice"),
        "correct horse",
        SessionMeta::default(),
    )
    .await
    .unwrap();
    let stored: Vec<u8> = sqlx::query_scalar("SELECT token_hash FROM sessions WHERE id = $1")
        .bind(session.id.as_uuid())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(stored.len(), 32);
    assert_ne!(stored, token.as_bytes());
    assert!(
        !stored
            .windows(8)
            .any(|w| token.as_bytes().windows(8).any(|t| t == w))
    );
}

#[test]
fn limiter_blocks_11th_attempt() {
    let l = LoginLimiter::new(10, Duration::from_secs(60));
    for _ in 0..10 {
        assert!(l.check("user:alice").is_ok());
    }
    let retry = l.check("user:alice").unwrap_err();
    assert!(retry.0 >= 1 && retry.0 <= 60);
    assert!(l.check("user:bob").is_ok(), "keys are independent");
}

#[test]
fn nonloopback_bind_refused_without_flag() {
    let bind = |a: &str, tls, insecure| check_bind(a.parse().unwrap(), tls, insecure);
    assert!(bind("0.0.0.0:7171", false, false).is_err());
    assert!(bind("192.168.1.5:7171", false, false).is_err());
    assert!(bind("127.0.0.1:7171", false, false).is_ok());
    assert!(bind("[::1]:7171", false, false).is_ok());
    assert!(bind("0.0.0.0:443", true, false).is_ok(), "with TLS");
    assert!(
        bind("0.0.0.0:7171", false, true).is_ok(),
        "insecure, on purpose"
    );
}

#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);
impl Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn logs_never_contain_token(pool: PgPool) {
    seeded(&pool).await;
    let buf = Buf::default();
    let writer = buf.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let (token, _, _) = login(
        &pool,
        &name("alice"),
        "correct horse",
        SessionMeta::default(),
    )
    .await
    .unwrap();
    authenticate(&pool, &token).await.unwrap();
    let _ = authenticate(&pool, "yapp_s_bad").await;
    let logs = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
    assert!(!logs.contains(&token));
    assert!(!logs.contains("correct horse"));
    assert!(!logs.contains("yapp_s_bad"));
}

#[sqlx::test(migrations = "./migrations")]
async fn seed_demo_is_idempotent_and_passwords_work(pool: PgPool) {
    use yapp_server::seed::{SeedOutcome, seed_demo};
    assert_eq!(seed_demo(&pool).await.unwrap(), SeedOutcome::Seeded);
    assert_eq!(seed_demo(&pool).await.unwrap(), SeedOutcome::AlreadySeeded);
    assert!(
        login(
            &pool,
            &name("bob"),
            "password-bob-dev",
            SessionMeta::default()
        )
        .await
        .is_ok()
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn seed_load_emits_working_private_tokens(pool: PgPool) {
    use yapp_server::seed::seed_load;
    let dir = std::env::temp_dir().join(format!("yapp-seed-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("tokens");
    seed_load(&pool, 20, &path).await.unwrap();
    let tokens = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<_> = tokens.lines().collect();
    assert_eq!(lines.len(), 20);
    let s = authenticate(&pool, lines[3]).await.unwrap();
    assert_eq!(s.user.username, "load00003");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    // user 3 reads c003 and hot only.
    let ws = yapp_server::messaging::list_workspaces(&pool, s.user.id, Default::default())
        .await
        .unwrap();
    let mut names: Vec<_> = ws[0].channels.iter().map(|c| c.name.clone()).collect();
    names.sort();
    assert_eq!(names, vec!["c003", "hot"]);
    // load00000 is friends with everyone else (the presence_friends scenario).
    let friends_of_first: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM friendships f JOIN users u ON u.id IN (f.user_lo, f.user_hi) \
         WHERE u.username = 'load00000'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(friends_of_first, 19);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn session_labels_come_from_the_user_agent_cleaned_and_bounded() {
    assert_eq!(session_label(None), None);
    assert_eq!(session_label(Some("  \t ")), None);
    assert_eq!(
        session_label(Some(" YAPP desktop\n(macos) ")).as_deref(),
        Some("YAPP desktop(macos)")
    );
    let long = "x".repeat(MAX_LABEL_CHARS + 20);
    assert_eq!(
        session_label(Some(&long)).unwrap().chars().count(),
        MAX_LABEL_CHARS
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_login_verified_against_a_since_changed_password_gets_no_session(pool: PgPool) {
    use yapp_domain::NewPassword;
    use yapp_server::auth::{change_password, create_session_if_password_unchanged};
    let s = seeded(&pool).await;
    // A login has verified the old password and holds its hash...
    let (verified,): (String,) = sqlx::query_as("SELECT password_hash FROM users WHERE id = $1")
        .bind(s.alice.as_uuid())
        .fetch_one(&pool)
        .await
        .unwrap();
    // ...when a password change commits (from some other session).
    let (_, keep) = yapp_server::auth::create_session(&pool, s.alice, None)
        .await
        .unwrap();
    let new = NewPassword::parse("a brand new password").unwrap();
    change_password(&pool, s.alice, keep.id, &[], "correct horse", &new)
        .await
        .unwrap();
    let key = yapp_server::two_factor::Key::random().unwrap();
    let code = yapp_server::two_factor::SignInCode {
        key: &key,
        code: None,
    };
    let late = create_session_if_password_unchanged(
        &pool,
        s.alice,
        SessionMeta::default(),
        &verified,
        code,
    )
    .await;
    assert!(matches!(late, Err(AppError::Unauthorized)), "{late:?}");
}

#[test]
fn login_attempts_add_a_growing_capped_delay_until_a_success() {
    use std::time::Instant;
    use yapp_server::auth::{LoginBackoff, LoginSubject::Account};
    let b = LoginBackoff::new(3, Duration::from_secs(8));
    let alice = Account(UserId::new());
    let t0 = Instant::now();
    let at = |s: u64| t0 + Duration::from_secs(s);
    for _ in 0..3 {
        assert!(b.attempt(alice, t0).is_ok(), "the first attempts are free");
    }
    // Then 1 s after the last attempt, 2, 4, and capped at 8.
    assert_eq!(b.attempt(alice, t0).unwrap_err().0, 1);
    assert!(b.attempt(alice, at(1)).is_ok());
    // An attempt counts when it starts: a second one at the same moment must wait,
    // so parallel requests cannot all slip through one opening.
    assert_eq!(b.attempt(alice, at(1)).unwrap_err().0, 2);
    assert!(b.attempt(alice, at(3)).is_ok());
    assert!(b.attempt(alice, at(7)).is_ok());
    assert_eq!(b.attempt(alice, at(7)).unwrap_err().0, 8, "capped");
    assert!(
        b.attempt(Account(UserId::new()), at(7)).is_ok(),
        "per account"
    );
    b.succeeded(alice);
    assert!(b.attempt(alice, at(7)).is_ok(), "a success resets it");
    assert!(
        b.attempt(alice, at(7) + Duration::from_secs(3600)).is_ok(),
        "and so does an hour without attempts"
    );
}

#[test]
fn guessing_made_up_names_never_delays_a_real_account() {
    use std::time::Instant;
    use yapp_server::auth::{LoginBackoff, LoginSubject};
    let b = LoginBackoff::with_slots(2, Duration::from_secs(60), 16);
    let t0 = Instant::now();
    // Far more names than slots, each pushed past its free attempts: every slot waits.
    for i in 0..1_000 {
        for _ in 0..3 {
            let _ = b.attempt(LoginSubject::Unknown(&format!("made-up-{i}")), t0);
        }
    }
    let alice = LoginSubject::Account(UserId::new());
    assert!(b.attempt(alice, t0).is_ok() && b.attempt(alice, t0).is_ok());
    assert_eq!(b.slots(), 16, "made-up names never grow memory");
}

#[test]
fn made_up_names_are_delayed_like_real_ones_whatever_their_spelling() {
    use std::time::Instant;
    use yapp_server::auth::{LoginBackoff, LoginSubject::Unknown};
    let b = LoginBackoff::new(2, Duration::from_secs(60));
    let t0 = Instant::now();
    b.attempt(Unknown("ghost"), t0).unwrap();
    b.attempt(Unknown("ghost"), t0).unwrap();
    assert_eq!(
        b.attempt(Unknown("GHOST"), t0).unwrap_err().0,
        1,
        "same as an account"
    );
    for i in 0..10_000 {
        let _ = b.attempt(Unknown(&format!("made-up-{i}")), t0);
    }
    assert!(
        b.attempt(Unknown("ghost"), t0).is_err(),
        "a flood never lifts a delay"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn signing_out_a_device_or_changing_the_password_ends_that_networks_trust(pool: PgPool) {
    use yapp_domain::NewPassword;
    use yapp_server::auth::{change_password, login_standing, revoke_own};
    let s = seeded(&pool).await;
    let alice = name("alice");
    let from = |client: &'static str| SessionMeta {
        label: None,
        client: Some(client),
    };
    for net in ["laptop-net", "phone-net"] {
        login(&pool, &alice, "correct horse", from(net))
            .await
            .unwrap();
    }
    let (_, phone, _) = login(&pool, &alice, "correct horse", from("phone-net"))
        .await
        .unwrap();
    let (_, desk, _) = login(&pool, &alice, "correct horse", from("desk-net"))
        .await
        .unwrap();
    let trusted = |client: &'static str| {
        let pool = pool.clone();
        let alice = alice.clone();
        async move { login_standing(&pool, &alice, client).await.unwrap().trusted }
    };
    assert!(trusted("laptop-net").await && trusted("phone-net").await);

    // The phone network has two sessions; signing out one keeps the other's trust.
    revoke_own(&pool, s.alice, phone.id).await.unwrap();
    assert!(trusted("phone-net").await);

    let new = NewPassword::parse("a brand new password").unwrap();
    change_password(&pool, s.alice, desk.id, &[], "correct horse", &new)
        .await
        .unwrap();
    assert!(
        !trusted("laptop-net").await,
        "sessions ended by a password change lose trust"
    );
    assert!(!trusted("phone-net").await);
    assert!(
        trusted("desk-net").await,
        "the one that changed it keeps it"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_device_signed_out_remotely_is_no_longer_trusted(pool: PgPool) {
    use yapp_server::auth::{login_standing, revoke_own};
    let s = seeded(&pool).await;
    let alice = name("alice");
    let meta = SessionMeta {
        label: None,
        client: Some("stolen-net"),
    };
    let (_, stolen, _) = login(&pool, &alice, "correct horse", meta).await.unwrap();
    revoke_own(&pool, s.alice, stolen.id).await.unwrap();
    assert!(
        !login_standing(&pool, &alice, "stolen-net")
            .await
            .unwrap()
            .trusted
    );
}
