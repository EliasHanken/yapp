//! What a bot keeps between its runs (ADR-0016 section 9): small JSON values by key, an
//! installation's its own. No scope: it says nothing about anyone else, and an admin can
//! empty it by uninstalling.
//!
//! The limits hold however many writes come at once: each takes the installation's row
//! first, so they're checked one after the other, and none lands after an uninstall.

use sqlx::PgConnection;
use time::OffsetDateTime;
use yapp_domain::InstallationId;
use yapp_protocol::bot_storage::{
    MAX_STORAGE_BYTES, MAX_STORAGE_KEYS, MAX_STORAGE_VALUE_BYTES, PutStorageRequest,
    StoredValueDto, is_storage_key,
};

use crate::app::AppState;
use crate::apps::api::count;
use crate::apps::bot::BotPrincipal;
use crate::apps::limits::Use;
use crate::error::AppError;

fn checked(key: &str) -> Result<&str, AppError> {
    if is_storage_key(key) {
        Ok(key)
    } else {
        Err(AppError::InvalidRequest(
            "a key is 1 to 100 letters, digits, `.`, `_`, `:` or `-`, starting with a letter \
             or digit"
                .into(),
        ))
    }
}

/// `GET /v1/bot/storage/{key}`.
pub async fn get(
    state: &AppState,
    bot: &BotPrincipal,
    key: &str,
) -> Result<StoredValueDto, AppError> {
    count(state, bot, Use::Read)?;
    let row: Option<(String, OffsetDateTime)> = sqlx::query_as(
        "SELECT value, updated_at FROM bot_storage WHERE installation_id = $1 AND key = $2",
    )
    .bind(bot.installation.as_uuid())
    .bind(checked(key)?)
    .fetch_optional(&state.pool)
    .await?;
    let (value, updated_at) = row.ok_or(AppError::NotFound)?;
    Ok(StoredValueDto {
        value: serde_json::from_str(&value).map_err(|e| AppError::Internal(e.into()))?,
        updated_at,
    })
}

/// `PUT /v1/bot/storage/{key}`: keep the value there, in place of what was.
pub async fn put(
    state: &AppState,
    bot: &BotPrincipal,
    key: &str,
    req: &PutStorageRequest,
) -> Result<(), AppError> {
    count(state, bot, Use::Storage)?;
    let key = checked(key)?;
    let value = req.value.to_string();
    if value.len() > MAX_STORAGE_VALUE_BYTES {
        return Err(AppError::PayloadTooLarge);
    }
    let mut tx = state.pool.begin().await?;
    lock(&mut tx, bot.installation).await?;
    let (keys, bytes): (i64, i64) = sqlx::query_as(
        "SELECT count(*), coalesce(sum(bytes), 0) FROM bot_storage \
         WHERE installation_id = $1 AND key <> $2",
    )
    .bind(bot.installation.as_uuid())
    .bind(key)
    .fetch_one(&mut *tx)
    .await?;
    let used = |n: i64| usize::try_from(n).unwrap_or(usize::MAX);
    if used(keys) >= MAX_STORAGE_KEYS
        || used(bytes).saturating_add(key.len() + value.len()) > MAX_STORAGE_BYTES
    {
        return Err(AppError::StorageFull);
    }
    sqlx::query(
        "INSERT INTO bot_storage (installation_id, key, value) VALUES ($1, $2, $3) \
         ON CONFLICT (installation_id, key) DO UPDATE \
         SET value = EXCLUDED.value, updated_at = now()",
    )
    .bind(bot.installation.as_uuid())
    .bind(key)
    .bind(value)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// `DELETE /v1/bot/storage/{key}`: done too if nothing was there.
pub async fn delete(state: &AppState, bot: &BotPrincipal, key: &str) -> Result<(), AppError> {
    count(state, bot, Use::Storage)?;
    sqlx::query("DELETE FROM bot_storage WHERE installation_id = $1 AND key = $2")
        .bind(bot.installation.as_uuid())
        .bind(checked(key)?)
        .execute(&state.pool)
        .await?;
    Ok(())
}

/// Hold `installation`'s row until the transaction ends, or refuse if it was uninstalled
/// since its token was read.
async fn lock(db: &mut PgConnection, installation: InstallationId) -> Result<(), AppError> {
    sqlx::query_scalar::<_, i32>("SELECT 1 FROM app_installations WHERE id = $1 FOR NO KEY UPDATE")
        .bind(installation.as_uuid())
        .fetch_optional(db)
        .await?
        .map(drop)
        .ok_or(AppError::Unauthorized)
}
