#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sqlx::PgPool;
use yapp_domain::Username;
use yapp_server::auth::{
    LoginLimiter, MAX_LABEL_CHARS, authenticate, hash_password, login, revoke, session_label,
    verify_password,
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
    let (token, session, user) = login(&pool, &name("Alice"), "correct horse", None)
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
    let a = login(&pool, &name("alice"), "wrong", None)
        .await
        .unwrap_err();
    let b = login(&pool, &name("nobody"), "correct horse", None)
        .await
        .unwrap_err();
    assert!(matches!(a, AppError::Unauthorized));
    assert!(matches!(b, AppError::Unauthorized));
    assert_eq!(a.to_string(), b.to_string());
}

#[sqlx::test(migrations = "./migrations")]
async fn expired_and_revoked_tokens_rejected(pool: PgPool) {
    seeded(&pool).await;
    let (t1, s1, _) = login(&pool, &name("alice"), "correct horse", None)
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

    let (t2, s2, _) = login(&pool, &name("alice"), "correct horse", None)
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
    let (token, session, _) = login(&pool, &name("alice"), "correct horse", None)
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
    assert!(check_bind("0.0.0.0:7171".parse().unwrap(), false).is_err());
    assert!(check_bind("192.168.1.5:7171".parse().unwrap(), false).is_err());
    assert!(check_bind("127.0.0.1:7171".parse().unwrap(), false).is_ok());
    assert!(check_bind("[::1]:7171".parse().unwrap(), false).is_ok());
    assert!(check_bind("0.0.0.0:7171".parse().unwrap(), true).is_ok());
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
    let (token, _, _) = login(&pool, &name("alice"), "correct horse", None)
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
        login(&pool, &name("bob"), "password-bob-dev", None)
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
    let ws = yapp_server::messaging::list_workspaces(&pool, s.user.id)
        .await
        .unwrap();
    let mut names: Vec<_> = ws[0].channels.iter().map(|c| c.name.clone()).collect();
    names.sort();
    assert_eq!(names, vec!["c003", "hot"]);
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
    change_password(&pool, s.alice, keep.id, "correct horse", &new)
        .await
        .unwrap();
    let late = create_session_if_password_unchanged(&pool, s.alice, None, &verified).await;
    assert!(matches!(late, Err(AppError::Unauthorized)), "{late:?}");
}

#[test]
fn failed_logins_add_a_growing_capped_delay_until_a_success() {
    use std::time::Instant;
    use yapp_server::auth::LoginBackoff;
    let b = LoginBackoff::new(3, Duration::from_secs(8));
    let t0 = Instant::now();
    let at = |s: u64| t0 + Duration::from_secs(s);
    let ip = "203.0.113.9";
    for _ in 0..3 {
        assert!(
            b.check("alice", ip, t0).is_ok(),
            "the first failures are free"
        );
        b.failed("alice", t0);
    }
    // 3 failures: wait 1 s; then 2, 4, and capped at 8.
    assert_eq!(b.check("alice", ip, t0).unwrap_err().0, 1);
    assert!(b.check("alice", ip, at(1)).is_ok());
    b.failed("alice", at(1));
    assert_eq!(b.check("alice", ip, at(1)).unwrap_err().0, 2);
    b.failed("alice", at(3));
    b.failed("alice", at(7));
    b.failed("alice", at(15));
    assert_eq!(b.check("alice", ip, at(15)).unwrap_err().0, 8, "capped");
    assert!(b.check("bob", ip, at(15)).is_ok(), "per account");
    b.succeeded("alice", ip, at(15));
    assert!(b.check("alice", ip, at(15)).is_ok(), "a success resets it");
}

#[test]
fn guessing_from_elsewhere_never_delays_the_owner_on_a_network_they_signed_in_from() {
    use std::time::Instant;
    use yapp_server::auth::LoginBackoff;
    let b = LoginBackoff::new(3, Duration::from_secs(300));
    let t0 = Instant::now();
    b.succeeded("alice", "home", t0);
    for _ in 0..10 {
        b.failed("alice", t0); // an attacker guessing from elsewhere
    }
    assert!(b.check("alice", "attacker", t0).is_err());
    assert!(
        b.check("alice", "home", t0).is_ok(),
        "the owner is not locked out"
    );
    assert!(
        b.check("alice", "cafe", t0).is_err(),
        "only networks that signed in before"
    );
}
