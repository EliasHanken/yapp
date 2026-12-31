//! Passkeys (`passkeys.v1`, docs/plans/2026-12-22-passkeys.md, T97): signing in with
//! Touch ID, Windows Hello or a security key, through a page of ours in the person's own
//! browser ([`page`]) that hands back to the app that started it ([`pages`]).
//!
//! What an authenticator signs is checked by `webauthn-rs`, never by us. Here is what's
//! around it: adding takes the password and the two-step code; removing, the password;
//! a passkey is saved, or a session made, only once the app that started the page
//! finishes it with its secret. A person has at most [`MAX_PASSKEYS`] for the server's
//! domain; they never replace the password, so losing the last one, or all of them when
//! the server moves to another domain, locks nobody out.
//!
//! All of someone's go when a recovery code is used ([`crate::recovery::recover`]), the
//! ones not named go when the password changes ([`crate::auth::change_password`]), and
//! they go with the account. Page addresses, codes and secrets never reach a log
//! (`webauthn-rs` writes authenticator data it can't read as an error, and all it's sent at
//! its trace level: by then a challenge is used up, and nothing in it is secret); changes
//! are logged with the account's and the passkey's id.

pub mod http;
mod page;
pub mod pages;
mod site;

use sqlx::types::Json;
use sqlx::{FromRow, PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use webauthn_rs::prelude::{
    AuthenticationResult, CreationChallengeResponse, DiscoverableAuthentication, Passkey,
    PasskeyRegistration, PublicKeyCredential, RequestChallengeResponse,
};
use webauthn_rs_proto::ResidentKeyRequirement;
use yapp_domain::{DisplayName, PasskeyId, UserId, Username};
use yapp_protocol::http::UserDto;
use yapp_protocol::passkeys::{DEFAULT_NAME, MAX_NAME_CHARS, MAX_PASSKEYS, PasskeyDto};

use pages::Adding;
pub use site::Site;

use crate::account::{self, CheckedPassword};
use crate::auth::{self, SessionMeta, SessionRow, Signed};
use crate::error::AppError;
use crate::profiles::user_dto;
use crate::two_factor::{self, SignInCode};

const REFUSED_SIGN_IN: AppError = AppError::PasskeyRefused { signing_in: true };
const REFUSED_ADDING: AppError = AppError::PasskeyRefused { signing_in: false };
const TOO_MANY: AppError =
    AppError::Conflict("you have as many passkeys as you may: remove one first");

/// webauthn-rs couldn't make a request: ours to fix, not the person's.
fn cant_ask(e: webauthn_rs::prelude::WebauthnError) -> AppError {
    AppError::Internal(anyhow::anyhow!("making a passkey request: {e}"))
}

#[derive(FromRow)]
struct Row {
    id: Uuid,
    name: String,
    domain: String,
    created_at: OffsetDateTime,
    last_used_at: Option<OffsetDateTime>,
}

impl Row {
    fn into_dto(self, site: &Site) -> PasskeyDto {
        PasskeyDto {
            id: PasskeyId::from_uuid(self.id),
            works: self.domain == site.domain(),
            name: self.name,
            created_at: self.created_at,
            last_used_at: self.last_used_at,
        }
    }
}

/// `user`'s passkeys, oldest first.
pub async fn list(pool: &PgPool, site: &Site, user: UserId) -> Result<Vec<PasskeyDto>, AppError> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, name, domain, created_at, last_used_at FROM passkeys \
         WHERE user_id = $1 ORDER BY created_at, id",
    )
    .bind(user.as_uuid())
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| r.into_dto(site)).collect())
}

/// Those made for a domain the server has left take no room.
async fn has_room(conn: &mut PgConnection, site: &Site, user: UserId) -> Result<(), AppError> {
    let n: i64 =
        sqlx::query_scalar("SELECT count(*) FROM passkeys WHERE user_id = $1 AND domain = $2")
            .bind(user.as_uuid())
            .bind(site.domain())
            .fetch_one(conn)
            .await?;
    match usize::try_from(n).unwrap_or(usize::MAX) < MAX_PASSKEYS {
        true => Ok(()),
        false => Err(TOO_MANY),
    }
}

/// What someone proved to start adding a passkey: their password, and with a code that
/// it's them, if two-step sign-in was on.
pub(crate) struct Proven {
    password: CheckedPassword,
    /// When two-step sign-in was turned on; `None` if no code was asked.
    two_factor: Option<OffsetDateTime>,
    /// Their handle then. The operator removing their passkeys gives them another.
    handle: Uuid,
}

impl Proven {
    /// Lock the account until the transaction ends, if all of it still holds: a new
    /// password, two-step sign-in turned on or the operator removing their passkeys since
    /// ends an adding under way. Without that, one started with only the password would
    /// sign in without the code from now on, and one started by whoever took the device
    /// would be there right after they were all removed.
    async fn lock(&self, conn: &mut PgConnection) -> Result<(), AppError> {
        self.password.lock(conn).await.map_err(|e| match e {
            AppError::WrongPassword => REFUSED_ADDING,
            other => other,
        })?;
        let user = self.password.user();
        let handle: Option<Uuid> =
            sqlx::query_scalar("SELECT passkey_handle FROM users WHERE id = $1")
                .bind(user.as_uuid())
                .fetch_one(&mut *conn)
                .await?;
        if handle != Some(self.handle) {
            return Err(REFUSED_ADDING);
        }
        match two_factor::status(conn, user).await? {
            Some(on) if self.two_factor != Some(on) => Err(REFUSED_ADDING),
            _ => Ok(()),
        }
    }
}

/// What to ask the browser for so `user` gets a new passkey, if `password` and the
/// two-step code (used up) are theirs.
pub(crate) async fn start_adding(
    pool: &PgPool,
    site: &Site,
    user: &UserDto,
    password: &str,
    code: SignInCode<'_>,
) -> Result<(CreationChallengeResponse, PasskeyRegistration, Proven), AppError> {
    let checked = account::check_password(pool, user.id, password).await?;
    let mut tx = pool.begin().await?;
    checked.lock(&mut tx).await?;
    has_room(&mut tx, site, user.id).await?;
    two_factor::check_sign_in(&mut tx, user.id, code)
        .await
        .map_err(|e| match e {
            AppError::InvalidTwoFactor { .. } => AppError::InvalidTwoFactor { signing_in: false },
            other => other,
        })?;
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|e| anyhow::anyhow!("os rng failed: {e}"))?;
    let handle: Uuid = sqlx::query_scalar(
        "UPDATE users SET passkey_handle = coalesce(passkey_handle, $2) WHERE id = $1 \
         RETURNING passkey_handle",
    )
    .bind(user.id.as_uuid())
    .bind(Uuid::from_bytes(random))
    .fetch_one(&mut *tx)
    .await?;
    let proven = Proven {
        password: checked,
        two_factor: two_factor::status(&mut *tx, user.id).await?,
        handle,
    };
    // So a device that has one says so, instead of making a second.
    let has: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT credential_id FROM passkeys WHERE user_id = $1 AND domain = $2")
            .bind(user.id.as_uuid())
            .bind(site.domain())
            .fetch_all(&mut *tx)
            .await?;
    tx.commit().await?;
    let (mut asked, state) = site
        .webauthn
        .start_passkey_registration(handle, &user.username, &user.display_name, Some(has))
        .map_err(cant_ask)?;
    // Signing in takes no username, so the device must be able to find the passkey by
    // itself; webauthn-rs asks for the opposite.
    let choice = asked
        .public_key
        .authenticator_selection
        .get_or_insert_default();
    choice.resident_key = Some(ResidentKeyRequirement::Required);
    choice.require_resident_key = true;
    Ok((asked, state, proven))
}

/// Save the passkey `by` added, if what they proved still holds and their session is live:
/// a sign-out that came first ends the adding too.
pub(crate) async fn add(
    pool: &PgPool,
    site: &Site,
    by: &Adding,
    passkey: &Passkey,
) -> Result<PasskeyDto, AppError> {
    let (user, session) = (by.user, by.session);
    let mut tx = pool.begin().await?;
    by.proven.lock(&mut tx).await?;
    account::still_signed_in(&mut tx, Signed { user, session }).await?;
    has_room(&mut tx, site, user).await?;
    let id = PasskeyId::new();
    let row: Option<Row> = sqlx::query_as(
        "INSERT INTO passkeys (id, user_id, credential_id, credential, domain, name) \
         VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (credential_id) DO NOTHING \
         RETURNING id, name, domain, created_at, last_used_at",
    )
    .bind(id.as_uuid())
    .bind(user.as_uuid())
    .bind(passkey.cred_id().as_slice())
    .bind(Json(passkey))
    .bind(site.domain())
    .bind(DEFAULT_NAME)
    .fetch_optional(&mut *tx)
    .await?;
    let row = row.ok_or(REFUSED_ADDING)?;
    tx.commit().await?;
    tracing::info!(%user, passkey = %id, "passkey added");
    Ok(row.into_dto(site))
}

/// Name `user`'s passkey `id`: the display-name rule, at most [`MAX_NAME_CHARS`].
pub async fn rename(
    pool: &PgPool,
    site: &Site,
    user: UserId,
    id: PasskeyId,
    name: &str,
) -> Result<PasskeyDto, AppError> {
    let name = DisplayName::parse(name).map_err(|e| {
        AppError::InvalidRequest(e.to_string().replace("display name", "a passkey's name"))
    })?;
    if name.as_str().chars().count() > MAX_NAME_CHARS {
        return Err(AppError::InvalidRequest(format!(
            "a passkey's name is at most {MAX_NAME_CHARS} characters"
        )));
    }
    let row: Option<Row> = sqlx::query_as(
        "UPDATE passkeys SET name = $3 WHERE id = $1 AND user_id = $2 \
         RETURNING id, name, domain, created_at, last_used_at",
    )
    .bind(id.as_uuid())
    .bind(user.as_uuid())
    .bind(name.as_str())
    .fetch_optional(pool)
    .await?;
    Ok(row.ok_or(AppError::NotFound)?.into_dto(site))
}

/// Remove `user`'s passkey `id`, if `password` is theirs.
pub async fn remove(
    pool: &PgPool,
    user: UserId,
    id: PasskeyId,
    password: &str,
) -> Result<(), AppError> {
    let checked = account::check_password(pool, user, password).await?;
    let mut tx = pool.begin().await?;
    checked.lock(&mut tx).await?;
    let gone = sqlx::query("DELETE FROM passkeys WHERE id = $1 AND user_id = $2")
        .bind(id.as_uuid())
        .bind(user.as_uuid())
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if gone == 0 {
        return Err(AppError::NotFound);
    }
    tx.commit().await?;
    tracing::info!(%user, passkey = %id, "passkey removed");
    Ok(())
}

/// Remove `user`'s passkeys but those in `keep`, in the caller's transaction, which holds
/// the lock on `user`'s row. How many went.
pub(crate) async fn remove_except(
    conn: &mut PgConnection,
    user: UserId,
    keep: &[PasskeyId],
) -> Result<u64, AppError> {
    let keep: Vec<Uuid> = keep.iter().map(|id| id.as_uuid()).collect();
    let gone = sqlx::query("DELETE FROM passkeys WHERE user_id = $1 AND id <> ALL($2)")
        .bind(user.as_uuid())
        .bind(keep)
        .execute(conn)
        .await?;
    Ok(gone.rows_affected())
}

/// Remove every passkey of `user`'s and end an adding under way, for the operator's commands. The
/// caller holds the lock on `user`'s row. How many went.
pub(crate) async fn remove_all_beside_the_server(
    conn: &mut PgConnection,
    user: UserId,
) -> Result<u64, AppError> {
    let removed = remove_except(&mut *conn, user, &[]).await?;
    // The server that runs holds the pages under way, and this is another process: they
    // were started for this handle ([`Proven::lock`]).
    sqlx::query("UPDATE users SET passkey_handle = NULL WHERE id = $1")
        .bind(user.as_uuid())
        .execute(conn)
        .await?;
    Ok(removed)
}

/// `yapp-server admin passkeys-off`: remove every passkey of `username`'s, for someone
/// whose device was taken, and end an adding under way. The account and how many; `None`
/// when there's no such account.
pub async fn remove_all_by_operator(
    pool: &PgPool,
    username: &Username,
) -> Result<Option<(UserId, u64)>, AppError> {
    let mut tx = pool.begin().await?;
    let id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM users WHERE lower(username) = $1 AND kind = 'person' FOR UPDATE",
    )
    .bind(username.as_str())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(user) = id.map(UserId::from_uuid) else {
        return Ok(None);
    };
    let removed = remove_all_beside_the_server(&mut tx, user).await?;
    tx.commit().await?;
    tracing::info!(%user, removed, "passkeys removed by the operator");
    Ok(Some((user, removed)))
}

/// How many passkeys were made for another domain than `domain`: they no longer work.
pub async fn made_for_another_domain(pool: &PgPool, domain: Option<&str>) -> Result<i64, AppError> {
    let n = sqlx::query_scalar("SELECT count(*) FROM passkeys WHERE domain IS DISTINCT FROM $1")
        .bind(domain)
        .fetch_one(pool)
        .await?;
    Ok(n)
}

/// A passkey's right answer to a sign-in page. Not signed in yet: the app that started
/// the page still has to finish it.
#[derive(Debug, Clone)]
pub struct Recognized {
    user: UserId,
    passkey: PasskeyId,
    result: AuthenticationResult,
}

/// What to ask the browser for so someone signs in: any passkey for our domain.
fn start_signing_in(
    site: &Site,
) -> Result<(RequestChallengeResponse, DiscoverableAuthentication), AppError> {
    site.webauthn
        .start_discoverable_authentication()
        .map_err(cant_ask)
}

/// Whether the browser says the page was in a frame of another site's, or doesn't say what
/// it signed. Our page is in no frame; `webauthn-rs` looks at this only when adding.
fn framed(answer: &PublicKeyCredential) -> bool {
    #[derive(serde::Deserialize)]
    struct Signed {
        #[serde(default, rename = "crossOrigin")]
        cross_origin: bool,
    }
    let signed = serde_json::from_slice(answer.response.client_data_json.as_ref());
    signed.map_or(true, |s: Signed| s.cross_origin)
}

/// Whose passkey signed `answer`. Every reason it isn't accepted is one error, so an
/// answer tells nothing of which passkeys there are.
async fn recognize(
    pool: &PgPool,
    site: &Site,
    state: DiscoverableAuthentication,
    answer: &PublicKeyCredential,
) -> Result<Recognized, AppError> {
    if framed(answer) {
        return Err(REFUSED_SIGN_IN);
    }
    let (handle, credential_id) = site
        .webauthn
        .identify_discoverable_authentication(answer)
        .map_err(|_| REFUSED_SIGN_IN)?;
    let found: Option<(Uuid, Uuid, Json<Passkey>)> = sqlx::query_as(
        "SELECT p.id, p.user_id, p.credential FROM passkeys p JOIN users u ON u.id = p.user_id \
         WHERE p.credential_id = $1 AND p.domain = $2 AND u.passkey_handle = $3 \
         AND u.deleted_at IS NULL",
    )
    .bind(credential_id)
    .bind(site.domain())
    .bind(handle)
    .fetch_optional(pool)
    .await?;
    let (id, user, Json(passkey)) = found.ok_or(REFUSED_SIGN_IN)?;
    let result = site
        .webauthn
        .finish_discoverable_authentication_v2(answer, state, &passkey)
        .map_err(|e| {
            tracing::info!(passkey = %id, reason = ?e, "passkey refused");
            REFUSED_SIGN_IN
        })?;
    // webauthn-rs asks for this and checks it; it's what stands in for the two-step code.
    if !result.user_verified() {
        return Err(REFUSED_SIGN_IN);
    }
    Ok(Recognized {
        user: UserId::from_uuid(user),
        passkey: PasskeyId::from_uuid(id),
        result,
    })
}

/// Sign `who` in: refused if the passkey or the account went since it answered. Two-step
/// sign-in isn't asked (founder, 2026-12-22): a passkey is the device and the person.
async fn sign_in(
    pool: &PgPool,
    who: &Recognized,
    meta: SessionMeta<'_>,
) -> Result<(String, SessionRow, UserDto), AppError> {
    let mut tx = pool.begin().await?;
    // The account first, as everything that ends sessions or passkeys locks it.
    let account: Option<(String, String, Option<Uuid>)> = sqlx::query_as(
        "SELECT username, display_name, avatar_id FROM users \
         WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
    )
    .bind(who.user.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let (username, display_name, avatar) = account.ok_or(REFUSED_SIGN_IN)?;
    // The count beside it, which webauthn-rs keeps to itself.
    let stored: Option<(Json<Passkey>, i64)> = sqlx::query_as(
        "SELECT credential, (credential #>> '{cred,counter}')::bigint FROM passkeys \
         WHERE id = $1 AND user_id = $2 FOR UPDATE",
    )
    .bind(who.passkey.as_uuid())
    .bind(who.user.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let (Json(mut passkey), count) = stored.ok_or(REFUSED_SIGN_IN)?;
    // The answer was checked against the count before; another with the same one may have
    // signed in since. Passkeys that sync always say 0, and count for nothing.
    let answered = i64::from(who.result.counter());
    if (answered, count) != (0, 0) && answered <= count {
        tracing::info!(passkey = %who.passkey, "passkey refused: it was used since");
        return Err(REFUSED_SIGN_IN);
    }
    passkey.update_credential(&who.result);
    sqlx::query("UPDATE passkeys SET credential = $2, last_used_at = now() WHERE id = $1")
        .bind(who.passkey.as_uuid())
        .bind(Json(&passkey))
        .execute(&mut *tx)
        .await?;
    let (token, session) = auth::insert_session(&mut *tx, who.user, meta).await?;
    tx.commit().await?;
    tracing::info!(user = %who.user, passkey = %who.passkey, "signed in with a passkey");
    let user = user_dto(who.user.as_uuid(), username, display_name, avatar, false);
    Ok((token, session, user))
}

/// One of someone's passkeys in their export: never its key.
#[derive(Debug, serde::Serialize, FromRow)]
pub(crate) struct Exported {
    name: String,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    last_used_at: Option<OffsetDateTime>,
}

pub(crate) async fn for_export(pool: &PgPool, user: UserId) -> Result<Vec<Exported>, AppError> {
    let rows = sqlx::query_as(
        "SELECT name, created_at, last_used_at FROM passkeys WHERE user_id = $1 \
         ORDER BY created_at, id",
    )
    .bind(user.as_uuid())
    .fetch_all(pool)
    .await?;
    Ok(rows)
}
