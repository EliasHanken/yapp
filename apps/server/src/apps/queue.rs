//! The event queue both ways of delivery share (ADR-0016 section 6): the re-check just
//! before an event goes out, its envelope, and recording how the attempt went. Webhooks
//! ([`super::delivery`]) and the bot gateway ([`super::gateway`]) differ only in how they
//! send.

use sqlx::{FromRow, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{AppId, DeliveryId, InstallationId, WorkspaceId};
use yapp_protocol::events::{EVENT_VERSION, Event, EventEnvelope};

use crate::apps::delivery::{DeliveryConfig, retry_delay};
use crate::authz::readable_predicate;

/// How an installation gets its events: by webhook when its app has an address,
/// otherwise over the bot gateway. Never both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    Webhook,
    Gateway,
}

/// An event that passed the re-check, ready to send.
#[derive(FromRow)]
pub struct Queued {
    pub id: Uuid,
    pub installation_id: Uuid,
    pub app_id: Uuid,
    workspace_id: Uuid,
    #[sqlx(rename = "type")]
    pub kind: String,
    data: serde_json::Value,
    occurred_at: OffsetDateTime,
    attempts: i32,
    /// Its app's webhook address; `None` for the gateway.
    pub webhook_url: Option<String>,
    pub webhook_secret: String,
}

impl Queued {
    pub fn envelope(&self) -> Result<EventEnvelope, String> {
        let event: Event =
            serde_json::from_value(serde_json::json!({ "type": self.kind, "data": self.data }))
                .map_err(|_| "unreadable event".to_owned())?;
        Ok(EventEnvelope {
            delivery_id: DeliveryId::from_uuid(self.id),
            event,
            version: EVENT_VERSION,
            app_id: AppId::from_uuid(self.app_id),
            installation_id: InstallationId::from_uuid(self.installation_id),
            workspace_id: WorkspaceId::from_uuid(self.workspace_id),
            occurred_at: self.occurred_at,
        })
    }
}

/// Event `$1`, if its installation may still receive it: enabled, its app not switched
/// off, the event subscribed and scoped (`$2`, the scope it needs), and in a channel its
/// bot may still read.
const SENDABLE: &str = concat!(
    "SELECT e.id, e.installation_id, e.app_id, e.workspace_id, e.type, e.data, e.occurred_at, \
     e.attempts, a.webhook_url, a.webhook_secret \
     FROM app_events e JOIN app_installations i ON i.id = e.installation_id \
     JOIN apps a ON a.id = i.app_id JOIN app_versions v ON v.id = i.version_id \
     WHERE e.id = $1 AND e.dead_at IS NULL \
     AND i.enabled AND a.killed_at IS NULL AND e.type = ANY(v.events) \
     AND ($2::text IS NULL OR $2 = ANY(v.scopes)) \
     AND (e.channel_id IS NULL OR EXISTS (SELECT 1 FROM channels c WHERE c.id = e.channel_id AND ",
    readable_predicate!("i.bot_id"),
    "))"
);

/// `app.uninstalled` outlives its installation: it needs only its app not switched off,
/// and goes by webhook only, since the bot's token went with the installation.
const SENDABLE_UNINSTALLED: &str = "SELECT e.id, e.installation_id, e.app_id, e.workspace_id, \
     e.type, e.data, e.occurred_at, e.attempts, a.webhook_url, a.webhook_secret \
     FROM app_events e JOIN apps a ON a.id = e.app_id \
     WHERE e.id = $1 AND e.dead_at IS NULL AND a.webhook_url IS NOT NULL \
     AND a.killed_at IS NULL AND NOT EXISTS \
     (SELECT 1 FROM app_installations i WHERE i.id = e.installation_id)";

/// What [`take`] found.
pub enum Taken {
    /// Send it.
    Send(Box<Queued>),
    /// Its installation may no longer receive it: deleted, unsent.
    Dropped,
    /// Nothing to do: it was delivered, dead-lettered or rescheduled since the caller
    /// looked, or its app now gets events the other way.
    Nothing,
}

/// Event `id`, re-checked just before it goes out `via` this way; looked at again since
/// the caller's view may be stale.
pub async fn take(pool: &PgPool, id: Uuid, via: Via) -> anyhow::Result<Taken> {
    let waiting: Option<String> = sqlx::query_scalar(
        "SELECT e.type FROM app_events e JOIN apps a ON a.id = e.app_id \
         WHERE e.id = $1 AND e.dead_at IS NULL AND e.next_attempt_at <= now() \
         AND (a.webhook_url IS NOT NULL) = $2",
    )
    .bind(id)
    .bind(via == Via::Webhook)
    .fetch_optional(pool)
    .await?;
    let Some(kind) = waiting else {
        return Ok(Taken::Nothing);
    };
    let found: Option<Queued> = match yapp_app_manifest::EventType::parse(&kind) {
        None => None,
        Some(yapp_app_manifest::EventType::AppUninstalled) if via == Via::Webhook => {
            sqlx::query_as(SENDABLE_UNINSTALLED)
                .bind(id)
                .fetch_optional(pool)
                .await?
        }
        Some(yapp_app_manifest::EventType::AppUninstalled) => None,
        Some(parsed) => {
            sqlx::query_as(SENDABLE)
                .bind(id)
                .bind(parsed.required_scope().map(|s| s.as_str()))
                .fetch_optional(pool)
                .await?
        }
    };
    let Some(found) = found else {
        sqlx::query("DELETE FROM app_events WHERE id = $1")
            .bind(id)
            .execute(pool)
            .await?;
        tracing::debug!(%id, "event dropped: no longer for this bot");
        return Ok(Taken::Dropped);
    };
    Ok(Taken::Send(Box::new(found)))
}

/// `event` reached its bot.
pub async fn delivered(pool: &PgPool, id: Uuid) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM app_events WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// An attempt at `event` failed (`why`, in a few words): try again after a backoff, or,
/// a day after its first attempt, make it a dead letter without its data.
pub async fn failed(
    pool: &PgPool,
    event: &Queued,
    why: &str,
    config: &DeliveryConfig,
) -> anyhow::Result<()> {
    let failures = u32::try_from(event.attempts).unwrap_or(0).saturating_add(1);
    let wait = retry_delay(&config.retry_after, failures, jitter());
    let dead: Option<bool> = sqlx::query_scalar(
        "UPDATE app_events SET attempts = attempts + 1, last_error = $2, \
         first_attempt_at = coalesce(first_attempt_at, now()), \
         next_attempt_at = now() + make_interval(secs => $3), \
         dead_at = CASE WHEN coalesce(first_attempt_at, now()) \
             <= now() - make_interval(secs => $4) THEN now() END, \
         data = CASE WHEN coalesce(first_attempt_at, now()) \
             <= now() - make_interval(secs => $4) THEN '{}'::jsonb ELSE data END \
         WHERE id = $1 RETURNING dead_at IS NOT NULL",
    )
    .bind(event.id)
    .bind(why)
    .bind(wait.as_secs_f64())
    .bind(config.dead_after.as_secs_f64())
    .fetch_optional(pool)
    .await?;
    if dead == Some(true) {
        tracing::warn!(id = %event.id, installation = %event.installation_id, why, "event dead-lettered");
    }
    Ok(())
}

/// A number from 0 to 1, for spreading retries.
fn jitter() -> f64 {
    let mut b = [0u8; 4];
    if getrandom::fill(&mut b).is_err() {
        return 0.5;
    }
    f64::from(u32::from_le_bytes(b)) / f64::from(u32::MAX)
}
