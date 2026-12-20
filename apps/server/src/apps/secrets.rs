//! Apps' webhook secrets (ADR-0016 §5, and §8 of its 2026-12-20 amendment; threat T74):
//! sealed at rest with XChaCha20-Poly1305 under the server's key file
//! ([`crate::two_factor::sealed`]), bound to their app (`app-webhook:<id>`), so a dump of
//! the database alone signs nothing and a sealed secret moved to another app's row
//! doesn't open.
//!
//! **Rotation** makes a new secret, said once; the one before keeps signing after it for
//! [`OVERLAP`], or until the developer ends the overlap, so a bot can switch without
//! missing an event. Only the developer rotates; to anyone else the app doesn't exist.

use std::time::Duration;

use sqlx::{FromRow, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{AppId, UserId};
use yapp_protocol::apps::WebhookSecretResponse;

use crate::apps::registry::WEBHOOK_SECRET_PREFIX;
use crate::auth::random_token;
use crate::error::AppError;
use crate::two_factor::Key;
use crate::two_factor::sealed::{NONCE_BYTES, Sealed};

/// How long the secret before a rotation keeps signing beside the new one.
pub const OVERLAP: Duration = Duration::from_secs(24 * 60 * 60);

/// What an app's webhook secret is sealed for: that app, and only as its webhook secret.
fn sealed_for(app: AppId) -> Vec<u8> {
    [b"app-webhook:".as_slice(), app.as_uuid().as_bytes()].concat()
}

/// A new secret for `app`: said this once, and sealed to store.
pub(crate) struct Fresh {
    pub secret: String,
    pub sealed: Sealed,
}

pub(crate) fn fresh(key: &Key, app: AppId) -> Result<Fresh, AppError> {
    let secret = random_token(WEBHOOK_SECRET_PREFIX)?;
    let sealed = key.seal_for(&sealed_for(app), secret.as_bytes())?;
    Ok(Fresh { secret, sealed })
}

/// A sealed secret as two columns read it.
fn from_columns(ciphertext: Vec<u8>, nonce: Vec<u8>) -> anyhow::Result<Sealed> {
    let nonce: [u8; NONCE_BYTES] = nonce
        .try_into()
        .map_err(|_| anyhow::anyhow!("a webhook secret has a bad nonce"))?;
    Ok(Sealed { ciphertext, nonce })
}

/// The columns an event about to go out reads its app's secrets from (`a` is the app):
/// the one before a rotation only while its overlap lasts.
macro_rules! secret_columns {
    () => {
        "a.webhook_secret_ct AS secret_ct, a.webhook_secret_nonce AS secret_nonce, \
         CASE WHEN a.webhook_previous_until > now() THEN a.webhook_previous_ct END \
         AS previous_ct, \
         CASE WHEN a.webhook_previous_until > now() THEN a.webhook_previous_nonce END \
         AS previous_nonce"
    };
}
pub(crate) use secret_columns;

/// An app's secrets as [`secret_columns`] read them, still sealed.
#[derive(FromRow)]
pub(crate) struct Stored {
    secret_ct: Option<Vec<u8>>,
    secret_nonce: Option<Vec<u8>>,
    previous_ct: Option<Vec<u8>>,
    previous_nonce: Option<Vec<u8>>,
}

impl Stored {
    /// What signs `app`'s webhooks now, newest first: two only while a rotation overlaps.
    /// Fails if a secret doesn't open (another key file) or was never sealed (written
    /// behind the server's back since it started): nothing is sent unsigned.
    pub(crate) fn open(&self, key: &Key, app: AppId) -> anyhow::Result<Vec<String>> {
        let aad = sealed_for(app);
        let open = |ct: &[u8], nonce: &[u8]| -> anyhow::Result<String> {
            let secret = key.open_for(&aad, &from_columns(ct.to_vec(), nonce.to_vec())?)?;
            String::from_utf8(secret).map_err(|_| anyhow::anyhow!("a webhook secret isn't text"))
        };
        let (Some(ct), Some(nonce)) = (&self.secret_ct, &self.secret_nonce) else {
            anyhow::bail!("app {app}'s webhook secret isn't sealed");
        };
        let mut secrets = vec![open(ct, nonce)?];
        if let (Some(ct), Some(nonce)) = (&self.previous_ct, &self.previous_nonce) {
            secrets.push(open(ct, nonce)?);
        }
        Ok(secrets)
    }
}

/// A new webhook secret for `developer`'s `app`, said this once. The one it replaces
/// signs after it until [`OVERLAP`] from now; one already overlapping is dropped. (A
/// secret never sealed, written behind the server's back since it started, is dropped
/// at once: it signs nothing anyway.)
pub async fn rotate(
    pool: &PgPool,
    key: &Key,
    developer: UserId,
    app: AppId,
) -> Result<WebhookSecretResponse, AppError> {
    let fresh = fresh(key, app)?;
    let until: Option<OffsetDateTime> = sqlx::query_scalar(
        "UPDATE apps SET webhook_previous_ct = webhook_secret_ct, \
         webhook_previous_nonce = webhook_secret_nonce, \
         webhook_previous_until = CASE WHEN webhook_secret_ct IS NOT NULL \
             THEN now() + make_interval(secs => $5) END, \
         webhook_secret_ct = $3, webhook_secret_nonce = $4, webhook_secret = NULL \
         WHERE id = $1 AND developer_id = $2 \
         RETURNING coalesce(webhook_previous_until, now())",
    )
    .bind(app.as_uuid())
    .bind(developer.as_uuid())
    .bind(&fresh.sealed.ciphertext)
    .bind(&fresh.sealed.nonce[..])
    .bind(OVERLAP.as_secs_f64())
    .fetch_optional(pool)
    .await?;
    let previous_until = until.ok_or(AppError::NotFound)?;
    tracing::info!(%app, "app webhook secret rotated");
    Ok(WebhookSecretResponse {
        webhook_secret: fresh.secret,
        previous_until,
    })
}

/// End the overlap now: only `developer`'s `app`'s newest secret signs, and the one
/// before is deleted.
pub async fn end_overlap(pool: &PgPool, developer: UserId, app: AppId) -> Result<(), AppError> {
    let changed = sqlx::query(
        "UPDATE apps SET webhook_previous_ct = NULL, webhook_previous_nonce = NULL, \
         webhook_previous_until = NULL WHERE id = $1 AND developer_id = $2",
    )
    .bind(app.as_uuid())
    .bind(developer.as_uuid())
    .execute(pool)
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(AppError::NotFound);
    }
    tracing::info!(%app, "app webhook secret overlap ended");
    Ok(())
}

/// Seal every webhook secret still stored as written (apps from before sealing), at the
/// server's start: one row at a time, each sealed for its own app. How many it sealed.
pub async fn seal_plaintext(pool: &PgPool, key: &Key) -> anyhow::Result<u64> {
    let rows: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id, webhook_secret FROM apps WHERE webhook_secret IS NOT NULL")
            .fetch_all(pool)
            .await?;
    let mut sealed = 0;
    for (id, secret) in rows {
        let app = AppId::from_uuid(id);
        let s = key.seal_for(&sealed_for(app), secret.as_bytes())?;
        // Only if it's still the same secret: a rotation meanwhile already sealed its own.
        sealed += sqlx::query(
            "UPDATE apps SET webhook_secret_ct = $2, webhook_secret_nonce = $3, \
             webhook_secret = NULL WHERE id = $1 AND webhook_secret = $4",
        )
        .bind(id)
        .bind(&s.ciphertext)
        .bind(&s.nonce[..])
        .bind(&secret)
        .execute(pool)
        .await?
        .rows_affected();
    }
    if sealed > 0 {
        tracing::info!(sealed, "sealed apps' webhook secrets stored from before");
    }
    Ok(sealed)
}

/// How many apps' current webhook secret doesn't open under `key`: a server restored
/// without its key file (backups leave it out) made a new one, and those apps sign
/// nothing until their secret is rotated. A count only, for the start's warning.
pub async fn unopenable(pool: &PgPool, key: &Key) -> anyhow::Result<u64> {
    let rows: Vec<(Uuid, Vec<u8>, Vec<u8>)> = sqlx::query_as(
        "SELECT id, webhook_secret_ct, webhook_secret_nonce FROM apps \
         WHERE webhook_secret_ct IS NOT NULL",
    )
    .fetch_all(pool)
    .await?;
    let shut = rows
        .into_iter()
        .filter(|(id, ct, nonce)| {
            let current = Stored {
                secret_ct: Some(ct.clone()),
                secret_nonce: Some(nonce.clone()),
                previous_ct: None,
                previous_nonce: None,
            };
            current.open(key, AppId::from_uuid(*id)).is_err()
        })
        .count();
    Ok(u64::try_from(shut)?)
}

/// Deletes the secrets before rotations whose overlap is over; how many. They sign
/// nothing already ([`secret_columns`] looks at the time): this keeps them out of the
/// database and its backups too.
pub async fn forget_lapsed(pool: &PgPool) -> anyhow::Result<u64> {
    let forgotten = sqlx::query(
        "UPDATE apps SET webhook_previous_ct = NULL, webhook_previous_nonce = NULL, \
         webhook_previous_until = NULL WHERE webhook_previous_until <= now()",
    )
    .execute(pool)
    .await?
    .rows_affected();
    Ok(forgotten)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_opens_for_its_own_app_only() {
        let key = Key::random().unwrap();
        let (mine, theirs) = (AppId::new(), AppId::new());
        let f = fresh(&key, mine).unwrap();
        assert!(f.secret.starts_with(WEBHOOK_SECRET_PREFIX));
        let stored = |s: &Sealed| Stored {
            secret_ct: Some(s.ciphertext.clone()),
            secret_nonce: Some(s.nonce.to_vec()),
            previous_ct: None,
            previous_nonce: None,
        };
        assert_eq!(stored(&f.sealed).open(&key, mine).unwrap(), [f.secret]);
        assert!(
            stored(&f.sealed).open(&key, theirs).is_err(),
            "another app's row"
        );
        assert!(
            stored(&f.sealed)
                .open(&Key::random().unwrap(), mine)
                .is_err(),
            "another key"
        );
        // Never as an incoming webhook's secret, sealed under the same key.
        let as_hook = [b"webhook:".as_slice(), mine.as_uuid().as_bytes()].concat();
        assert!(key.open_for(&as_hook, &f.sealed).is_err());
    }

    #[test]
    fn during_an_overlap_both_open_newest_first() {
        let key = Key::random().unwrap();
        let app = AppId::new();
        let (new, old) = (fresh(&key, app).unwrap(), fresh(&key, app).unwrap());
        let both = Stored {
            secret_ct: Some(new.sealed.ciphertext.clone()),
            secret_nonce: Some(new.sealed.nonce.to_vec()),
            previous_ct: Some(old.sealed.ciphertext.clone()),
            previous_nonce: Some(old.sealed.nonce.to_vec()),
        };
        assert_eq!(both.open(&key, app).unwrap(), [new.secret, old.secret]);
    }

    #[test]
    fn an_unsealed_secret_signs_nothing() {
        let unsealed = Stored {
            secret_ct: None,
            secret_nonce: None,
            previous_ct: None,
            previous_nonce: None,
        };
        let err = unsealed
            .open(&Key::random().unwrap(), AppId::new())
            .unwrap_err();
        assert!(err.to_string().contains("isn't sealed"), "{err}");
    }
}
