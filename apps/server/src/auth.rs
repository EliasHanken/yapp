//! Accounts and sessions (ADR-0006): Argon2id passwords, opaque random session tokens
//! stored only as SHA-256 hashes. Tokens and passwords are never logged.

use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasher, RandomState};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use argon2::{Algorithm, Argon2, Params, PasswordHasher, PasswordVerifier, Version};
use base64::Engine as _;
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{NewPassword, PasskeyId, SessionId, UserId, Username};
use yapp_protocol::http::{SessionDto, UserDto};

use crate::account;
use crate::app::AppState;
use crate::error::AppError;
use crate::password_slots;
use crate::profiles::user_dto;
use crate::two_factor::{self, SignInCode};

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

/// A hash of a random password, used to equalize timing for unknown usernames. Made when
/// the server starts, or the first unknown name would take twice as long.
pub(crate) fn dummy_hash() -> &'static str {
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

/// Somebody by the session they ask with. For what works without signing in, which looks at it in
/// the transaction that makes it ([`crate::account::hold_signed_in`]).
#[derive(Debug, Clone, Copy)]
pub struct Signed {
    pub user: UserId,
    pub session: SessionId,
}

impl AuthedSession {
    pub fn signed(&self) -> Signed {
        Signed {
            user: self.user.id,
            session: self.session_id,
        }
    }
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

/// What a new session records about where it came from.
#[derive(Debug, Default, Clone, Copy)]
pub struct SessionMeta<'a> {
    /// Shown in the session list (from the User-Agent).
    pub label: Option<&'a str>,
    /// The client's exact address ([`login_standing`] trusts it later); see
    /// [`crate::client_addr::Client::network`].
    pub client: Option<&'a str>,
}

/// Verify credentials and create a session. Unknown users and wrong passwords produce
/// the same error and comparable timing. Only after a right password is an account with
/// two-step sign-in asked for its code ([`two_factor::check_sign_in`]), so someone without
/// the password learns nothing of it.
pub async fn login(
    pool: &PgPool,
    username: &Username,
    password: &str,
    code: SignInCode<'_>,
    meta: SessionMeta<'_>,
) -> Result<(String, SessionRow, UserDto), AppError> {
    let row: Option<(Uuid, String, String, String, Option<Uuid>)> = sqlx::query_as(
        // Bots never sign in (ADR-0016): to a sign-in, a bot is no account at all.
        "SELECT id, username, display_name, password_hash, avatar_id FROM users \
         WHERE lower(username) = $1 AND kind = 'person' AND deleted_at IS NULL",
    )
    .bind(username.as_str())
    .fetch_optional(pool)
    .await?;

    let (phc, found) = match &row {
        Some((_, _, _, h, _)) => (h.clone(), true),
        None => (dummy_hash().to_owned(), false),
    };
    let password = password.to_owned();
    let verified_hash = phc.clone();
    // Known and unknown names alike wait for a slot here, and may be refused one.
    let ok = password_slots::run(move || verify_password(&password, &phc)).await?;
    let Some((id, uname, display_name, _, avatar)) = row.filter(|_| ok && found) else {
        return Err(AppError::Unauthorized);
    };

    let user = user_dto(id, uname, display_name, avatar, false);
    let session =
        create_session_if_password_unchanged(pool, user.id, meta, &verified_hash, code).await?;
    Ok((session.0, session.1, user))
}

/// Create a session for `user` and return its token. Also used by dev seeding.
pub async fn create_session(
    pool: &PgPool,
    user: UserId,
    label: Option<&str>,
) -> Result<(String, SessionRow), AppError> {
    let meta = SessionMeta {
        label,
        client: None,
    };
    insert_session(pool, user, meta).await
}

/// Create a login's session only if the user's password hash is still the one the login
/// verified, and the two-step code is right if the account uses it. The share lock orders
/// this against [`change_password`]'s update lock: a change that commits first makes the
/// hash differ (no session); a login that locks first makes the change wait, and then the
/// change revokes this session with the others. The code's step is used up in the same
/// transaction that makes the session.
pub async fn create_session_if_password_unchanged(
    pool: &PgPool,
    user: UserId,
    meta: SessionMeta<'_>,
    verified_hash: &str,
    code: SignInCode<'_>,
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
    two_factor::check_sign_in(&mut tx, user, code).await?;
    let session = insert_session(&mut *tx, user, meta).await?;
    tx.commit().await?;
    Ok(session)
}

pub(crate) async fn insert_session<'e>(
    db: impl sqlx::PgExecutor<'e>,
    user: UserId,
    meta: SessionMeta<'_>,
) -> Result<(String, SessionRow), AppError> {
    let token = random_token(TOKEN_PREFIX)?;
    let id = SessionId::new();
    let expires_at = OffsetDateTime::now_utc() + SESSION_TTL;
    sqlx::query(
        "INSERT INTO sessions (id, user_id, token_hash, expires_at, label, client_key) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(id.as_uuid())
    .bind(user.as_uuid())
    .bind(token_hash(&token))
    .bind(expires_at)
    .bind(meta.label)
    .bind(meta.client)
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

/// Close the apps that are open with a session another process ended, as the operator's
/// `two-factor-off` does: their requests are refused at once, but not what they're sent.
pub(crate) fn spawn_looker(state: AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(state.config.sessions_every);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = state.shutdown.cancelled() => return,
            }
            if let Err(e) = close_ended(&state).await {
                tracing::warn!(error = %e, "looking for sessions that ended failed");
            }
        }
    });
}

async fn close_ended(state: &AppState) -> Result<(), AppError> {
    let open: Vec<Uuid> = (state.hub.open_sessions().iter().map(|s| s.as_uuid())).collect();
    if open.is_empty() {
        return Ok(());
    }
    let ended: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM sessions WHERE id = ANY($1) AND revoked_at IS NOT NULL")
            .bind(open)
            .fetch_all(&state.pool)
            .await?;
    for session in ended {
        state.revoke_session(SessionId::from_uuid(session));
    }
    Ok(())
}

/// Resolve a bearer token to a live session.
pub async fn authenticate(pool: &PgPool, token: &str) -> Result<AuthedSession, AppError> {
    if !token.starts_with(TOKEN_PREFIX) {
        return Err(AppError::Unauthorized);
    }
    let row: Option<(Uuid, OffsetDateTime, Uuid, String, String, Option<Uuid>)> = sqlx::query_as(
        "SELECT s.id, s.expires_at, u.id, u.username, u.display_name, u.avatar_id \
         FROM sessions s JOIN users u ON u.id = s.user_id \
         WHERE s.token_hash = $1 AND s.revoked_at IS NULL AND s.expires_at > now() \
         AND u.deleted_at IS NULL",
    )
    .bind(token_hash(token))
    .fetch_optional(pool)
    .await?;
    let (sid, expires_at, uid, username, display_name, avatar) =
        row.ok_or(AppError::Unauthorized)?;
    Ok(AuthedSession {
        session_id: SessionId::from_uuid(sid),
        // Only people have sessions: bots use their tokens (ADR-0016).
        user: user_dto(uid, username, display_name, avatar, false),
        expires_at,
    })
}

/// `session` still goes on, for a request that waited since [`authenticate`]: ask it once the
/// waiting is over. The session isn't held. Whoever ends one may hold what the caller then waits
/// for, and nobody's signing out should wait for the caller either.
pub(crate) async fn ensure_live(
    conn: &mut PgConnection,
    session: SessionId,
) -> Result<(), AppError> {
    // Not `now()`, which is when the caller's transaction began.
    let live: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM sessions WHERE id = $1 AND revoked_at IS NULL \
         AND expires_at > clock_timestamp())",
    )
    .bind(session.as_uuid())
    .fetch_one(conn)
    .await?;
    if live {
        Ok(())
    } else {
        Err(AppError::Unauthorized)
    }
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
/// gone, is `NotFound`, so ids cannot be probed. A device signed out this way no longer
/// makes its network trusted for the account's login delay (its `client_key` is cleared).
pub async fn revoke_own(pool: &PgPool, user: UserId, session: SessionId) -> Result<(), AppError> {
    let done = sqlx::query(
        "UPDATE sessions SET revoked_at = now(), client_key = NULL \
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

/// What a password change ended, so it can be told.
pub struct PasswordChanged {
    /// The other sessions, whose connections are to be closed.
    pub ended: Vec<SessionId>,
    pub passkeys_removed: bool,
}

/// Change `user`'s password after verifying the current one, revoke every other session
/// of theirs, end their unused recovery codes, and remove their passkeys but those in
/// `keep_passkeys`.
pub async fn change_password(
    pool: &PgPool,
    user: UserId,
    keep: SessionId,
    keep_passkeys: &[PasskeyId],
    current: &str,
    new: &NewPassword,
) -> Result<PasswordChanged, AppError> {
    let checked = account::check_password(pool, user, current).await?;
    let new = new.as_str().to_owned();
    let new_hash = password_slots::run(move || hash_password(&new)).await??;
    let mut tx = pool.begin().await?;
    checked.lock(&mut tx).await?;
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
    // Whoever had the old password may have made AI tokens, agents, recovery codes and passkeys
    // with it.
    let passkeys_removed = crate::passkeys::remove_except(&mut tx, user, keep_passkeys).await? > 0;
    crate::ai_tokens::revoke_all_of(&mut tx, user).await?;
    crate::apps::agents::unlink_all_of(&mut tx, user).await?;
    crate::recovery::end_unused(&mut tx, user).await?;
    // After a password change only the network that made it stays trusted for the
    // account's login delay: whoever had the old password may have signed in elsewhere.
    sqlx::query("UPDATE sessions SET client_key = NULL WHERE user_id = $1 AND id <> $2")
        .bind(user.as_uuid())
        .bind(keep.as_uuid())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(PasswordChanged {
        ended: revoked
            .into_iter()
            .map(|(id,)| SessionId::from_uuid(id))
            .collect(),
        passkeys_removed,
    })
}

/// Seconds until the caller may retry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryAfter(pub u64);

/// Whose login delay an attempt counts against.
#[derive(Debug, Clone, Copy)]
pub enum LoginSubject<'a> {
    /// An existing account.
    Account(UserId),
    /// A username no account has.
    Unknown(&'a str),
}

/// A delay per username that grows with login attempts since the last success (threat
/// model T4). The first `free` attempts cost nothing; after that each one must wait 2^k
/// seconds after the last (1, 2, 4, …), capped at `max`. A success resets it, and so does
/// an hour without attempts. It slows password guessing against one account from many
/// addresses.
///
/// An attempt counts when it starts, under the lock, so parallel requests cannot all pass
/// through one opening. Callers skip the delay for clients that have signed in to the
/// account before ([`login_standing`]), so guessing cannot lock the owner out of their
/// usual networks.
///
/// Real accounts are tracked exactly, by id (accounts come only from invites, so that
/// table stays small), and nothing done with made-up names touches them. Made-up names
/// get the same delay so it does not reveal which accounts exist, in a fixed number of
/// slots chosen by a hash keyed at random per process: memory never grows, and a flood
/// of names can only add delay to colliding names, never lift one. State is in memory
/// (one server process in M1).
#[derive(Debug)]
pub struct LoginBackoff {
    free: u32,
    max: Duration,
    accounts: Mutex<HashMap<UserId, Attempts>>,
    hasher: RandomState,
    unknown: Mutex<Vec<Attempts>>,
}

#[derive(Debug, Clone, Copy, Default)]
struct Attempts {
    count: u32,
    last: Option<Instant>,
}

impl Attempts {
    fn is_stale(&self, now: Instant) -> bool {
        self.last
            .is_none_or(|last| now.saturating_duration_since(last) >= BACKOFF_FORGET_AFTER)
    }

    fn touch(&mut self, now: Instant) {
        self.last = Some(self.last.map_or(now, |last| last.max(now)));
    }
}

const BACKOFF_FORGET_AFTER: Duration = Duration::from_secs(3600);
/// About 2 MB, ample for one instance.
const UNKNOWN_SLOTS: usize = 1 << 16;
/// Past this many tracked accounts, entries an hour old are dropped.
const PRUNE_ACCOUNTS_ABOVE: usize = 10_000;

impl LoginBackoff {
    pub fn new(free: u32, max: Duration) -> Self {
        Self::with_slots(free, max, UNKNOWN_SLOTS)
    }

    /// With `slots` slots for made-up names.
    pub fn with_slots(free: u32, max: Duration, slots: usize) -> Self {
        Self {
            free,
            max,
            accounts: Mutex::new(HashMap::new()),
            hasher: RandomState::new(),
            unknown: Mutex::new(vec![Attempts::default(); slots.max(1)]),
        }
    }

    /// How many slots made-up names share.
    pub fn slots(&self) -> usize {
        lock(&self.unknown).len()
    }

    fn delay(&self, count: u32) -> Duration {
        if count < self.free {
            return Duration::ZERO;
        }
        let exp = (count - self.free).min(20);
        Duration::from_secs(1u64 << exp).min(self.max)
    }

    /// Run `f` on the subject's attempts, under the lock.
    fn with<R>(
        &self,
        subject: LoginSubject<'_>,
        now: Instant,
        f: impl FnOnce(&mut Attempts) -> R,
    ) -> R {
        match subject {
            LoginSubject::Account(id) => {
                let mut accounts = lock(&self.accounts);
                if accounts.len() > PRUNE_ACCOUNTS_ABOVE && !accounts.contains_key(&id) {
                    accounts.retain(|_, a| !a.is_stale(now));
                }
                f(accounts.entry(id).or_default())
            }
            LoginSubject::Unknown(name) => {
                let mut slots = lock(&self.unknown);
                let hash = self.hasher.hash_one(name.to_lowercase());
                let ix = (hash % slots.len() as u64) as usize;
                f(&mut slots[ix])
            }
        }
    }

    /// Start a login attempt: counts it, or says how long to wait first.
    pub fn attempt(&self, subject: LoginSubject<'_>, now: Instant) -> Result<(), RetryAfter> {
        self.with(subject, now, |a| {
            if a.is_stale(now) {
                *a = Attempts::default();
            } else if let Some(last) = a.last
                && a.count >= self.free
            {
                let ready = last + self.delay(a.count);
                if now < ready {
                    let wait = (ready - now).as_secs_f64().ceil().max(1.0);
                    return Err(RetryAfter(wait as u64));
                }
            }
            a.count = a.count.saturating_add(1);
            a.touch(now);
            Ok(())
        })
    }

    /// The attempt failed at `now`: the next delay runs from here (verification takes time).
    pub fn failed(&self, subject: LoginSubject<'_>, now: Instant) {
        self.with(subject, now, |a| a.touch(now));
    }

    /// The attempt turned out not to be a guess (the password was right and the account
    /// asked for its two-step code): it no longer counts. Its time stays the last
    /// attempt's, and nothing more is taken back, so a sign-in can't clear the delay
    /// that wrong codes built up.
    pub fn take_back(&self, subject: LoginSubject<'_>, now: Instant) {
        self.with(subject, now, |a| a.count = a.count.saturating_sub(1));
    }

    pub fn succeeded(&self, subject: LoginSubject<'_>) {
        if let LoginSubject::Account(id) = subject {
            lock(&self.accounts).remove(&id);
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// How long a successful sign-in from a client exempts it from the account's delay.
pub const TRUST_DAYS: i32 = 30;

/// What a login attempt needs to know before checking the password.
#[derive(Debug, Clone, Copy)]
pub struct LoginStanding {
    /// The account, if `username` names one.
    pub user: Option<UserId>,
    /// It signed in from this exact address in the last [`TRUST_DAYS`], in a session that was
    /// not signed out remotely or ended by a password change.
    pub trusted: bool,
}

pub async fn login_standing(
    pool: &PgPool,
    username: &Username,
    client: &str,
) -> Result<LoginStanding, AppError> {
    let row: Option<(Uuid, bool)> = sqlx::query_as(
        "SELECT u.id, EXISTS (SELECT 1 FROM sessions s WHERE s.user_id = u.id \
                AND s.client_key = $2 AND s.created_at > now() - make_interval(days => $3)) \
         FROM users u WHERE lower(u.username) = $1",
    )
    .bind(username.as_str())
    .bind(client)
    .bind(TRUST_DAYS)
    .fetch_optional(pool)
    .await?;
    Ok(match row {
        Some((id, trusted)) => LoginStanding {
            user: Some(UserId::from_uuid(id)),
            trusted,
        },
        None => LoginStanding {
            user: None,
            trusted: false,
        },
    })
}

/// Sliding-window attempt limiter, keyed by an arbitrary string (username or IP).
#[derive(Debug)]
pub struct LoginLimiter {
    max: usize,
    window: Duration,
    keys: Mutex<Keys>,
}

/// What a [`LoginLimiter`] remembers.
#[derive(Debug)]
struct Keys {
    windows: HashMap<String, Window>,
    /// When those with nothing left in their window were last forgotten.
    cleared: Instant,
}

/// One key's attempts, and attempts taken back, within the window.
#[derive(Debug, Default)]
struct Window {
    hits: VecDeque<Instant>,
    forgiven: VecDeque<Instant>,
}

impl Window {
    /// Forget what's older than `window` at `now`.
    fn trim(&mut self, now: Instant, window: Duration) {
        for q in [&mut self.hits, &mut self.forgiven] {
            while q.front().is_some_and(|t| now.duration_since(*t) >= window) {
                q.pop_front();
            }
        }
    }
}

impl LoginLimiter {
    pub fn new(max: usize, window: Duration) -> Self {
        Self {
            max,
            window,
            keys: Mutex::new(Keys {
                windows: HashMap::new(),
                cleared: Instant::now(),
            }),
        }
    }

    /// Record an attempt for `key`; error if the window is already full.
    pub fn check(&self, key: &str) -> Result<(), RetryAfter> {
        self.check_at(key).map(drop)
    }

    /// [`Self::check`], returning when the attempt was counted: what [`Self::forgive`]
    /// takes back.
    pub fn check_at(&self, key: &str) -> Result<Instant, RetryAfter> {
        let now = Instant::now();
        let mut keys = self.lock();
        // Once a window, so it costs little, and a key lasts two windows at most.
        if now.duration_since(keys.cleared) >= self.window {
            let window = self.window;
            keys.windows.retain(|_, w| {
                w.trim(now, window);
                !w.hits.is_empty() || !w.forgiven.is_empty()
            });
            keys.cleared = now;
        }
        let w = keys.windows.entry(key.to_owned()).or_default();
        w.trim(now, self.window);
        if w.hits.len() >= self.max {
            let oldest = w.hits.front().copied().unwrap_or(now);
            let wait = self.window.saturating_sub(now.duration_since(oldest));
            return Err(RetryAfter(wait.as_secs().max(1)));
        }
        w.hits.push_back(now);
        Ok(now)
    }

    /// How many keys are remembered (tests and diagnostics).
    pub fn keys(&self) -> usize {
        self.lock().windows.len()
    }

    /// How many attempts `key` has in the window.
    pub fn counted(&self, key: &str) -> usize {
        let now = Instant::now();
        let mut keys = self.lock();
        keys.windows.get_mut(key).map_or(0, |w| {
            w.trim(now, self.window);
            w.hits.len()
        })
    }

    /// Take back `key`'s attempt counted `at` ([`Self::check_at`]), if it's still in the
    /// window. At most the limit's worth are taken back per window, so taking back can
    /// at most double what gets through.
    pub fn forgive(&self, key: &str, at: Instant) {
        let now = Instant::now();
        let mut keys = self.lock();
        let Some(w) = keys.windows.get_mut(key) else {
            return;
        };
        w.trim(now, self.window);
        if w.forgiven.len() >= self.max {
            return;
        }
        if let Some(ix) = w.hits.iter().position(|t| *t == at) {
            w.hits.remove(ix);
            w.forgiven.push_back(now);
        }
    }

    /// Forget every attempt of `key`: what it was held back for is over.
    pub fn forget(&self, key: &str) {
        self.lock().windows.remove(key);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Keys> {
        self.keys.lock().unwrap_or_else(|p| p.into_inner())
    }
}

#[cfg(test)]
mod limiter_tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    #[test]
    fn forgiving_takes_back_exactly_the_attempt_named() {
        let limiter = LoginLimiter::new(2, MINUTE);
        let first = limiter.check_at("k").unwrap();
        let second = limiter.check_at("k").unwrap();
        assert!(limiter.check("k").is_err(), "full");
        limiter.forgive("k", first);
        assert_eq!(limiter.counted("k"), 1);
        limiter.forgive("k", first);
        assert_eq!(
            limiter.counted("k"),
            1,
            "already taken back: nothing else goes"
        );
        limiter.forgive("k", second);
        assert_eq!(limiter.counted("k"), 0);
    }

    #[test]
    fn keys_unused_for_a_window_are_forgotten() {
        let window = Duration::from_millis(20);
        let limiter = LoginLimiter::new(2, window);
        for i in 0..50 {
            limiter.check(&format!("k{i}")).unwrap();
        }
        assert_eq!(limiter.keys(), 50);
        std::thread::sleep(window * 2);
        limiter.check("another").unwrap();
        assert_eq!(limiter.keys(), 1);
    }

    #[test]
    fn forgiving_an_attempt_that_isnt_counted_changes_nothing() {
        let limiter = LoginLimiter::new(2, MINUTE);
        let at = limiter.check_at("k").unwrap();
        limiter.forgive("k", at + Duration::from_nanos(1));
        limiter.forgive("other", at);
        assert_eq!(limiter.counted("k"), 1);
    }

    #[test]
    fn no_more_attempts_are_forgiven_in_a_window_than_the_limit_allows() {
        let limiter = LoginLimiter::new(1, MINUTE);
        let first = limiter.check_at("k").unwrap();
        limiter.forgive("k", first);
        let second = limiter.check_at("k").unwrap();
        limiter.forgive("k", second);
        assert_eq!(limiter.counted("k"), 1, "the second refund isn't given");
        assert!(limiter.check("k").is_err());
    }
}
