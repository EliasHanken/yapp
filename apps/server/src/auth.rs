//! Accounts and sessions (ADR-0006): Argon2id passwords, opaque random session tokens
//! stored only as SHA-256 hashes. Tokens and passwords are never logged.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use argon2::{Algorithm, Argon2, Params, PasswordHasher, PasswordVerifier, Version};
use base64::Engine as _;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{NewPassword, SessionId, UserId, Username};
use yapp_protocol::http::{SessionDto, UserDto};

use crate::error::AppError;

/// Prefix of every session token, so leaked tokens are recognizable by scanners.
pub const TOKEN_PREFIX: &str = "yapp_s_";
/// Session lifetime in M0.
pub const SESSION_TTL: time::Duration = time::Duration::days(7);

fn argon2() -> Argon2<'static> {
    // OWASP minimum, set explicitly (ADR-0006).
    #[allow(clippy::expect_used)]
    let params = Params::new(19_456, 2, 1, None).expect("valid argon2 params");
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

/// Hash a password as an Argon2id PHC string with a random salt.
pub fn hash_password(password: &str) -> anyhow::Result<String> {
    let hash = argon2()
        .hash_password(password.as_bytes())
        .map_err(|e| anyhow::anyhow!("argon2 hash failed: {e}"))?;
    Ok(hash.to_string())
}

/// Verify a password against a PHC string. False on mismatch or malformed hash.
pub fn verify_password(password: &str, phc: &str) -> bool {
    argon2().verify_password(password.as_bytes(), phc).is_ok()
}

/// A hash of a random password, used to equalize timing for unknown usernames.
fn dummy_hash() -> &'static str {
    static DUMMY: OnceLock<String> = OnceLock::new();
    DUMMY.get_or_init(|| {
        let mut pw = [0u8; 16];
        let _ = getrandom::fill(&mut pw);
        hash_password(&hex(&pw)).unwrap_or_default()
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A stored session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRow {
    pub id: SessionId,
    pub user_id: UserId,
    pub expires_at: OffsetDateTime,
}

/// The result of authenticating a token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthedSession {
    pub session_id: SessionId,
    pub user: UserDto,
    pub expires_at: OffsetDateTime,
}

/// What the server stores of a secret token (sessions, invites).
pub(crate) fn token_hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

/// A new secret token: `prefix` and 256 random bits, base64url.
pub(crate) fn random_token(prefix: &str) -> anyhow::Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("os rng failed: {e}"))?;
    Ok(format!(
        "{prefix}{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    ))
}

/// Verify credentials and create a session. Unknown users and wrong passwords produce
/// the same error and comparable timing.
pub async fn login(
    pool: &PgPool,
    username: &Username,
    password: &str,
    label: Option<&str>,
) -> Result<(String, SessionRow, UserDto), AppError> {
    let row: Option<(Uuid, String, String, String)> = sqlx::query_as(
        "SELECT id, username, display_name, password_hash FROM users WHERE lower(username) = $1",
    )
    .bind(username.as_str())
    .fetch_optional(pool)
    .await?;

    let (phc, found) = match &row {
        Some((_, _, _, h)) => (h.clone(), true),
        None => (dummy_hash().to_owned(), false),
    };
    let password = password.to_owned();
    let verified_hash = phc.clone();
    let ok = tokio::task::spawn_blocking(move || verify_password(&password, &phc))
        .await
        .context("password verification task")?;
    let Some((id, uname, display_name, _)) = row.filter(|_| ok && found) else {
        return Err(AppError::Unauthorized);
    };

    let user = UserDto {
        id: UserId::from_uuid(id),
        username: uname,
        display_name,
    };
    let session =
        create_session_if_password_unchanged(pool, user.id, label, &verified_hash).await?;
    Ok((session.0, session.1, user))
}

/// Create a session for `user` and return its token. Also used by dev seeding.
pub async fn create_session(
    pool: &PgPool,
    user: UserId,
    label: Option<&str>,
) -> Result<(String, SessionRow), AppError> {
    insert_session(pool, user, label).await
}

/// Create a login's session only if the user's password hash is still the one the login
/// verified. The share lock orders this against [`change_password`]'s update lock: a
/// change that commits first makes the hash differ (no session); a login that locks first
/// makes the change wait, and then the change revokes this session with the others.
pub async fn create_session_if_password_unchanged(
    pool: &PgPool,
    user: UserId,
    label: Option<&str>,
    verified_hash: &str,
) -> Result<(String, SessionRow), AppError> {
    let mut tx = pool.begin().await?;
    let current: Option<(String,)> =
        sqlx::query_as("SELECT password_hash FROM users WHERE id = $1 FOR SHARE")
            .bind(user.as_uuid())
            .fetch_optional(&mut *tx)
            .await?;
    if current.is_none_or(|(hash,)| hash != verified_hash) {
        return Err(AppError::Unauthorized);
    }
    let session = insert_session(&mut *tx, user, label).await?;
    tx.commit().await?;
    Ok(session)
}

pub(crate) async fn insert_session<'e>(
    db: impl sqlx::PgExecutor<'e>,
    user: UserId,
    label: Option<&str>,
) -> Result<(String, SessionRow), AppError> {
    let token = random_token(TOKEN_PREFIX)?;
    let id = SessionId::new();
    let expires_at = OffsetDateTime::now_utc() + SESSION_TTL;
    sqlx::query(
        "INSERT INTO sessions (id, user_id, token_hash, expires_at, label) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(id.as_uuid())
    .bind(user.as_uuid())
    .bind(token_hash(&token))
    .bind(expires_at)
    .bind(label)
    .execute(db)
    .await?;
    Ok((
        token,
        SessionRow {
            id,
            user_id: user,
            expires_at,
        },
    ))
}

/// Resolve a bearer token to a live session.
pub async fn authenticate(pool: &PgPool, token: &str) -> Result<AuthedSession, AppError> {
    if !token.starts_with(TOKEN_PREFIX) {
        return Err(AppError::Unauthorized);
    }
    let row: Option<(Uuid, OffsetDateTime, Uuid, String, String)> = sqlx::query_as(
        "SELECT s.id, s.expires_at, u.id, u.username, u.display_name \
         FROM sessions s JOIN users u ON u.id = s.user_id \
         WHERE s.token_hash = $1 AND s.revoked_at IS NULL AND s.expires_at > now()",
    )
    .bind(token_hash(token))
    .fetch_optional(pool)
    .await?;
    let (sid, expires_at, uid, username, display_name) = row.ok_or(AppError::Unauthorized)?;
    Ok(AuthedSession {
        session_id: SessionId::from_uuid(sid),
        user: UserDto {
            id: UserId::from_uuid(uid),
            username,
            display_name,
        },
        expires_at,
    })
}

/// Revoke a session. Idempotent.
pub async fn revoke(pool: &PgPool, session: SessionId) -> Result<(), AppError> {
    sqlx::query("UPDATE sessions SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL")
        .bind(session.as_uuid())
        .execute(pool)
        .await?;
    Ok(())
}

/// Longest session label kept, in characters.
pub const MAX_LABEL_CHARS: usize = 80;

/// A session label from a client's User-Agent: control characters dropped, trimmed,
/// at most [`MAX_LABEL_CHARS`]; `None` if nothing printable is left.
pub fn session_label(user_agent: Option<&str>) -> Option<String> {
    let label: String = user_agent?
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_LABEL_CHARS)
        .collect();
    let label = label.trim();
    (!label.is_empty()).then(|| label.to_owned())
}

/// The user's live (not revoked, not expired) sessions, newest first; `current` marks
/// the caller's own.
pub async fn list_sessions(
    pool: &PgPool,
    user: UserId,
    current: SessionId,
) -> Result<Vec<SessionDto>, AppError> {
    let rows: Vec<(Uuid, Option<String>, OffsetDateTime, OffsetDateTime)> = sqlx::query_as(
        "SELECT id, label, created_at, expires_at FROM sessions \
         WHERE user_id = $1 AND revoked_at IS NULL AND expires_at > now() \
         ORDER BY created_at DESC",
    )
    .bind(user.as_uuid())
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, label, created_at, expires_at)| SessionDto {
            id: SessionId::from_uuid(id),
            label,
            created_at,
            expires_at,
            current: id == current.as_uuid(),
        })
        .collect())
}

/// Revoke one of `user`'s own live sessions. Someone else's session, or one already
/// gone, is `NotFound`, so ids cannot be probed.
pub async fn revoke_own(pool: &PgPool, user: UserId, session: SessionId) -> Result<(), AppError> {
    let done = sqlx::query(
        "UPDATE sessions SET revoked_at = now() \
         WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL AND expires_at > now()",
    )
    .bind(session.as_uuid())
    .bind(user.as_uuid())
    .execute(pool)
    .await?;
    if done.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }
    Ok(())
}

/// Change `user`'s password after verifying the current one, and revoke every other
/// session of theirs. Returns the revoked session ids, so their connections can be
/// closed.
pub async fn change_password(
    pool: &PgPool,
    user: UserId,
    keep: SessionId,
    current: &str,
    new: &NewPassword,
) -> Result<Vec<SessionId>, AppError> {
    let mut tx = pool.begin().await?;
    let (phc,): (String,) =
        sqlx::query_as("SELECT password_hash FROM users WHERE id = $1 FOR UPDATE")
            .bind(user.as_uuid())
            .fetch_one(&mut *tx)
            .await?;
    let current = current.to_owned();
    let new = new.as_str().to_owned();
    let new_hash = tokio::task::spawn_blocking(move || {
        verify_password(&current, &phc).then(|| hash_password(&new))
    })
    .await
    .context("password task")?
    .ok_or(AppError::WrongPassword)??;
    sqlx::query("UPDATE users SET password_hash = $1 WHERE id = $2")
        .bind(new_hash)
        .bind(user.as_uuid())
        .execute(&mut *tx)
        .await?;
    let revoked: Vec<(Uuid,)> = sqlx::query_as(
        "UPDATE sessions SET revoked_at = now() \
         WHERE user_id = $1 AND id <> $2 AND revoked_at IS NULL RETURNING id",
    )
    .bind(user.as_uuid())
    .bind(keep.as_uuid())
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(revoked
        .into_iter()
        .map(|(id,)| SessionId::from_uuid(id))
        .collect())
}

/// Seconds until the caller may retry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryAfter(pub u64);

/// A delay per account that grows with consecutive failed logins (threat model T4).
/// The first `free` failures cost nothing; after that each attempt must wait 2^k seconds
/// after the last failure (1, 2, 4, …), capped at `max`. A success resets it, and so does
/// an hour without failures. It slows password guessing against one account from many
/// addresses.
///
/// So that guessing cannot lock the owner out, the delay never applies to a client (an
/// IPv4 address or IPv6 /64) that has signed in to the account in the last 30 days. The
/// state is in memory: one server process (M1), forgotten on restart.
#[derive(Debug)]
pub struct LoginBackoff {
    free: u32,
    max: Duration,
    failures: Mutex<HashMap<String, (u32, Instant)>>,
    /// (account, client) pairs that signed in successfully, and when.
    trusted: Mutex<HashMap<(String, String), Instant>>,
}

const BACKOFF_FORGET_AFTER: Duration = Duration::from_secs(3600);
const TRUST_FOR: Duration = Duration::from_secs(30 * 24 * 3600);
const MAX_TRACKED: usize = 100_000;

impl LoginBackoff {
    pub fn new(free: u32, max: Duration) -> Self {
        Self {
            free,
            max,
            failures: Mutex::new(HashMap::new()),
            trusted: Mutex::new(HashMap::new()),
        }
    }

    fn is_trusted(&self, account: &str, client: &str, now: Instant) -> bool {
        let trusted = self.trusted.lock().unwrap_or_else(|p| p.into_inner());
        trusted
            .get(&(account.to_owned(), client.to_owned()))
            .is_some_and(|at| now.duration_since(*at) < TRUST_FOR)
    }

    fn delay(&self, failures: u32) -> Duration {
        if failures < self.free {
            return Duration::ZERO;
        }
        let exp = (failures - self.free).min(20);
        Duration::from_secs(1u64 << exp).min(self.max)
    }

    /// May `client` try to log in to `account` at `now`?
    pub fn check(&self, account: &str, client: &str, now: Instant) -> Result<(), RetryAfter> {
        if self.is_trusted(account, client, now) {
            return Ok(());
        }
        let failures = self.failures.lock().unwrap_or_else(|p| p.into_inner());
        let Some(&(count, last)) = failures.get(account) else {
            return Ok(());
        };
        let ready = last + self.delay(count);
        if now >= ready {
            return Ok(());
        }
        let wait = ready - now;
        Err(RetryAfter(wait.as_secs_f64().ceil().max(1.0) as u64))
    }

    pub fn failed(&self, account: &str, now: Instant) {
        let mut failures = self.failures.lock().unwrap_or_else(|p| p.into_inner());
        if failures.len() > MAX_TRACKED {
            failures.retain(|_, (_, last)| now.duration_since(*last) < BACKOFF_FORGET_AFTER);
        }
        let entry = failures.entry(account.to_owned()).or_insert((0, now));
        if now.duration_since(entry.1) >= BACKOFF_FORGET_AFTER {
            entry.0 = 0;
        }
        *entry = (entry.0 + 1, now);
    }

    /// `client` signed in to `account`: clear its failures and trust that client.
    pub fn succeeded(&self, account: &str, client: &str, now: Instant) {
        self.failures
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(account);
        let mut trusted = self.trusted.lock().unwrap_or_else(|p| p.into_inner());
        if trusted.len() >= MAX_TRACKED {
            trusted.retain(|_, at| now.duration_since(*at) < TRUST_FOR);
        }
        if trusted.len() < MAX_TRACKED {
            trusted.insert((account.to_owned(), client.to_owned()), now);
        }
    }
}

/// Sliding-window attempt limiter, keyed by an arbitrary string (username or IP).
#[derive(Debug)]
pub struct LoginLimiter {
    max: usize,
    window: Duration,
    hits: Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl LoginLimiter {
    pub fn new(max: usize, window: Duration) -> Self {
        Self {
            max,
            window,
            hits: Mutex::new(HashMap::new()),
        }
    }

    /// Record an attempt for `key`; error if the window is already full.
    pub fn check(&self, key: &str) -> Result<(), RetryAfter> {
        let now = Instant::now();
        let mut hits = self.hits.lock().unwrap_or_else(|p| p.into_inner());
        if hits.len() > 10_000 {
            let window = self.window;
            hits.retain(|_, q| q.back().is_some_and(|t| now.duration_since(*t) < window));
        }
        let q = hits.entry(key.to_owned()).or_default();
        while q
            .front()
            .is_some_and(|t| now.duration_since(*t) >= self.window)
        {
            q.pop_front();
        }
        if q.len() >= self.max {
            let oldest = q.front().copied().unwrap_or(now);
            let wait = self.window.saturating_sub(now.duration_since(oldest));
            return Err(RetryAfter(wait.as_secs().max(1)));
        }
        q.push_back(now);
        Ok(())
    }
}
