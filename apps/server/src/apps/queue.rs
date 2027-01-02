//! The event queue both ways of delivery share (ADR-0016 section 6): the re-check just
//! before an event goes out, its envelope, and recording how the attempt went. Webhooks
//! ([`super::delivery`]) and the bot gateway ([`super::gateway`]) differ only in how they
//! send.

use std::time::Duration;

use sqlx::{FromRow, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_app_manifest::Scope;
use yapp_domain::{AppId, DeliveryId, InstallationId, WorkspaceId};
use yapp_protocol::events::{EVENT_VERSION, Event, EventEnvelope};

use crate::apps::app_log::{self, Attempted, Outcome, Problem};
use crate::apps::delivery::{DeliveryConfig, retry_delay};
use crate::apps::live::{app_live, installation_live, may_hear};
use crate::apps::making::bots;
use crate::apps::secrets::{self, secret_columns};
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
    /// Its app's webhook secrets, sealed ([`Self::secrets`]).
    #[sqlx(flatten)]
    sealed: secrets::Stored,
    /// Its app's developer is an instance admin: any webhook port
    /// ([`super::guard::check_port`]).
    pub developer_admin: bool,
}

impl Queued {
    /// What signs it, newest first ([`secrets::Stored::open`]).
    pub fn secrets(&self, key: &crate::two_factor::Key) -> anyhow::Result<Vec<String>> {
        self.sealed.open(key, AppId::from_uuid(self.app_id))
    }

    /// It, for the log: this attempt (`took` so long), the one after those before.
    pub fn attempted(&self, took: Option<Duration>) -> Attempted<'_> {
        Attempted {
            app: self.app_id,
            installation: self.installation_id,
            workspace: self.workspace_id,
            event: &self.kind,
            attempt: Some(self.attempts.saturating_add(1)),
            took,
        }
    }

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

/// The columns of a [`Queued`], from its event `e` and app `a`.
macro_rules! queued_columns {
    () => {
        concat!(
            "SELECT e.id, e.installation_id, e.app_id, e.workspace_id, e.type, e.data, \
             e.occurred_at, e.attempts, a.webhook_url, ",
            secret_columns!(),
            ", coalesce((SELECT u.instance_admin FROM users u WHERE u.id = a.developer_id), \
             false) AS developer_admin "
        )
    };
}

/// Event `$1`, if its installation may still receive it: enabled, its app neither killed nor
/// paused, its bot with a token if it goes to an address (as in the others below), the event
/// subscribed and scoped (`$2`, the scope it needs), and in a channel its bot may still read.
const SENDABLE: &str = concat!(
    queued_columns!(),
    "FROM app_events e JOIN app_installations i ON i.id = e.installation_id \
     JOIN apps a ON a.id = i.app_id JOIN app_versions v ON v.id = i.version_id \
     WHERE e.id = $1 AND e.dead_at IS NULL AND ",
    installation_live!(),
    " AND ",
    may_hear!(),
    " AND e.type = ANY(v.events) \
     AND ($2::text IS NULL OR $2 = ANY(v.scopes)) \
     AND (e.channel_id IS NULL OR EXISTS (SELECT 1 FROM channels c WHERE c.id = e.channel_id AND ",
    readable_predicate!("i.bot_id"),
    "))"
);

/// `app.uninstalled` outlives its installation: it needs only its app live, and goes by
/// webhook only, since the bot's token went with the installation.
const SENDABLE_UNINSTALLED: &str = concat!(
    queued_columns!(),
    "FROM app_events e JOIN apps a ON a.id = e.app_id \
     WHERE e.id = $1 AND e.dead_at IS NULL AND a.webhook_url IS NOT NULL AND ",
    app_live!(),
    " AND NOT EXISTS \
     (SELECT 1 FROM app_installations i WHERE i.id = e.installation_id)"
);

/// An interaction (`$1`), if its bot may still get it: not yet answered or expired, nor being
/// worked on (the bot said `later`, so it has it), its installation enabled, its app
/// neither killed nor paused, the scope it came by still approved, and its bot still able
/// to read the channel. [`bots::may_be_asked`] is the rest.
const SENDABLE_INTERACTION: &str = concat!(
    queued_columns!(),
    "FROM app_events e JOIN app_interactions x ON x.id = e.id \
     JOIN app_installations i ON i.id = e.installation_id \
     JOIN apps a ON a.id = i.app_id JOIN app_versions v ON v.id = i.version_id \
     WHERE e.id = $1 AND e.dead_at IS NULL AND x.answered_at IS NULL AND NOT x.later \
     AND x.expires_at > now() \
     AND ",
    installation_live!(),
    " AND ",
    may_hear!(),
    " AND x.scope = ANY(v.scopes) \
     AND EXISTS (SELECT 1 FROM channels c WHERE c.id = x.channel_id AND ",
    readable_predicate!("i.bot_id"),
    ")"
);

/// A test event (`app.ping`), if its installation may still act: enabled, its app
/// neither killed nor paused. No subscription or scope: it says nothing happened.
const SENDABLE_PING: &str = concat!(
    queued_columns!(),
    "FROM app_events e JOIN app_installations i ON i.id = e.installation_id \
     JOIN apps a ON a.id = i.app_id WHERE e.id = $1 AND e.dead_at IS NULL AND ",
    installation_live!(),
    " AND ",
    may_hear!()
);

/// An event about something of its own, if its installation may still hear of it: it runs, with
/// the scope `$2`, and its bot may read the channel. No subscription, and only a hint: what's
/// true is `GET /v1/bot/panels`, and for an ask what taking its yes says.
const SENDABLE_OWN: &str = concat!(
    queued_columns!(),
    "FROM app_events e JOIN app_installations i ON i.id = e.installation_id \
     JOIN apps a ON a.id = i.app_id JOIN app_versions v ON v.id = i.version_id \
     WHERE e.id = $1 AND e.dead_at IS NULL AND ",
    installation_live!(),
    " AND ",
    may_hear!(),
    " AND $2 = ANY(v.scopes) \
     AND EXISTS (SELECT 1 FROM channels c WHERE c.id = e.channel_id AND ",
    readable_predicate!("i.bot_id"),
    ")"
);

/// The event type of interactions: not one a manifest subscribes to, since the
/// `commands` and `widgets` scopes bring it.
pub const INTERACTION: &str = "interaction";

/// The event type of test events: not one a manifest subscribes to either; every
/// installation may be sent one.
pub const PING: &str = "app.ping";

/// The scope that brings the events of type `kind`, which are about an app's own panels or asks:
/// every app that has it gets them.
fn own(kind: &str) -> Option<Scope> {
    match kind {
        "panel.added" | "panel.removed" => Some(Scope::Widgets),
        "ask.answered" | "ask.over" => Some(Scope::Asks),
        _ => None,
    }
}

/// Which lane an event waits in, as SQL over `app_events e`: an interaction has its own
/// (its id), and so has news of an ask, whose yes lasts an hour, so neither waits behind the
/// channel's events; anything else its
/// channel's, or the one for events without a channel.
macro_rules! lane {
    () => {
        "CASE WHEN e.type IN ('interaction', 'ask.answered', 'ask.over') THEN e.id \
         ELSE e.channel_id END"
    };
}
pub(crate) use lane;

/// Each lane's first waiting event, as the SQL query `heads` (a `WITH` clause) with the
/// `app_events` columns choosing one takes; `$only` narrows which events `e` count.
///
/// It goes from one lane to the next by the index `app_events_heads`, so its cost is the
/// number of lanes, not of events. `DISTINCT ON` would read the whole queue each time.
macro_rules! heads {
    ($only:literal) => {
        concat!(
            "WITH RECURSIVE heads AS ((",
            $crate::apps::queue::next_head!($only),
            ") UNION ALL SELECT n.* FROM heads h CROSS JOIN LATERAL (",
            $crate::apps::queue::next_head!(
                $only,
                " AND (e.installation_id, ",
                $crate::apps::queue::lane_key!(),
                ") > (h.installation_id, h.lane_key)"
            ),
            ") n) "
        )
    };
}
pub(crate) use heads;

/// The first event of the first lane, of those meeting the conditions.
macro_rules! next_head {
    ($($condition:expr),*) => {
        concat!(
            "SELECT e.id, e.installation_id, e.app_id, e.channel_id, e.type, \
             e.next_attempt_at, ",
            $crate::apps::queue::lane_key!(),
            " AS lane_key FROM app_events e WHERE e.dead_at IS NULL",
            $($condition,)*
            " ORDER BY e.installation_id, ",
            $crate::apps::queue::lane_key!(),
            ", e.ord LIMIT 1"
        )
    };
}
pub(crate) use next_head;

/// [`lane`] with the nil id for no channel, as `app_events_heads` has it: a missing value
/// can't be compared.
macro_rules! lane_key {
    () => {
        concat!(
            "coalesce(",
            $crate::apps::queue::lane!(),
            ", '00000000-0000-0000-0000-000000000000'::uuid)"
        )
    };
}
pub(crate) use lane_key;

/// What [`take`] found.
pub enum Taken {
    /// Send it.
    Send(Box<Queued>),
    /// Its installation may no longer receive it: deleted, unsent.
    Dropped,
    /// Nothing to do: it was delivered, dead-lettered or rescheduled since the caller
    /// looked (even during the re-check), or its app now gets events the other way.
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
        None if kind == INTERACTION => {
            let found = sqlx::query_as(SENDABLE_INTERACTION)
                .bind(id)
                .fetch_optional(pool)
                .await?;
            match found {
                Some(found) if bots::may_be_asked(pool, id).await? => Some(found),
                _ => None,
            }
        }
        None if kind == PING => {
            sqlx::query_as(SENDABLE_PING)
                .bind(id)
                .fetch_optional(pool)
                .await?
        }
        None => match own(&kind) {
            Some(scope) => {
                sqlx::query_as(SENDABLE_OWN)
                    .bind(id)
                    .bind(scope.as_str())
                    .fetch_optional(pool)
                    .await?
            }
            None => None,
        },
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
    match found {
        Some(found) => Ok(Taken::Send(Box::new(found))),
        None => drop_unsendable(pool, id).await,
    }
}

/// Event `id`, which its installation may no longer receive, goes unsent; unless it
/// became a dead letter since [`take`] looked (the sender's expiry can run between its
/// two queries): a dead letter is final, and kept for its time. Its app's log says so.
pub async fn drop_unsendable(pool: &PgPool, id: Uuid) -> anyhow::Result<Taken> {
    let gone: Option<(Uuid, Uuid, Uuid, String)> = sqlx::query_as(
        "DELETE FROM app_events WHERE id = $1 AND dead_at IS NULL \
         RETURNING app_id, installation_id, workspace_id, type",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    let Some((app, installation, workspace, kind)) = gone else {
        return Ok(Taken::Nothing);
    };
    tracing::debug!(%id, "event dropped: no longer for this bot");
    let dropped = Attempted {
        app,
        installation,
        workspace,
        event: &kind,
        attempt: None,
        took: None,
    };
    app_log::delivery(pool, &dropped, Outcome::Dropped, Some(Problem::NotAllowed)).await;
    Ok(Taken::Dropped)
}

/// Interactions whose time ran out: their events, unsent, go; and the interactions
/// themselves a while after, once nothing can answer them, nor ask a yes after them
/// ([`super::asks`]).
pub async fn expire_interactions(pool: &PgPool) -> anyhow::Result<()> {
    sqlx::query(
        "DELETE FROM app_events e USING app_interactions x \
         WHERE x.id = e.id AND x.expires_at <= now()",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "DELETE FROM app_interactions WHERE expires_at < now() - interval '10 minutes' \
         AND used_at < now() - interval '15 minutes'",
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// `event` reached its bot, `took` after it was sent: it goes, its installation's last
/// delivery is now, and its app's log says so. A dead letter stays one (it expired
/// while the attempt was out): it's final.
///
/// Two statements, each on its own: uninstalling holds the installation, then drops its
/// events, so holding the event while waiting for the installation would deadlock, and
/// the event, still queued, would be sent again.
pub async fn delivered(pool: &PgPool, event: &Queued, took: Duration) -> anyhow::Result<()> {
    let gone = sqlx::query("DELETE FROM app_events WHERE id = $1 AND dead_at IS NULL")
        .bind(event.id)
        .execute(pool)
        .await?;
    if gone.rows_affected() > 0 {
        sqlx::query(
            "UPDATE app_installations SET last_delivery_at = now(), last_delivery_error = NULL, \
             heard_at = now() WHERE id = $1",
        )
        .bind(event.installation_id)
        .execute(pool)
        .await?;
    }
    app_log::delivery(pool, &event.attempted(Some(took)), Outcome::Delivered, None).await;
    Ok(())
}

/// Remember that a try at sending `installation`'s bot an event just failed, and `why`.
async fn record_failure(pool: &PgPool, installation: Uuid, why: &str) -> anyhow::Result<()> {
    sqlx::query(
        "UPDATE app_installations SET last_delivery_at = now(), last_delivery_error = $2 \
         WHERE id = $1",
    )
    .bind(installation)
    .bind(why)
    .execute(pool)
    .await?;
    Ok(())
}

/// How an attempt failed: in a few words for the workspace's admins (`why`: `HTTP 500`,
/// `refused: …`), as a coarse [`Problem`] for the developer's log, and after how long.
pub struct Failed<'a> {
    pub why: &'a str,
    pub problem: Problem,
    pub took: Option<Duration>,
}

/// An attempt at `event` failed: try again after a backoff, or, a day after its first
/// attempt, make it a dead letter without its data. One that expired while the attempt
/// was out stays a dead letter: it's final. An interaction is never tried again, nor
/// kept: it's useless after its few seconds. Its app's log gets the attempt.
pub async fn failed(
    pool: &PgPool,
    event: &Queued,
    how: &Failed<'_>,
    config: &DeliveryConfig,
) -> anyhow::Result<()> {
    let why = how.why;
    record_failure(pool, event.installation_id, why).await?;
    let attempted = event.attempted(how.took);
    if event.kind == INTERACTION {
        tracing::debug!(id = %event.id, why, "interaction not delivered");
        sqlx::query("DELETE FROM app_events WHERE id = $1")
            .bind(event.id)
            .execute(pool)
            .await?;
        app_log::delivery(pool, &attempted, Outcome::Failed, Some(how.problem)).await;
        return Ok(());
    }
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
         WHERE id = $1 AND dead_at IS NULL RETURNING dead_at IS NOT NULL",
    )
    .bind(event.id)
    .bind(why)
    .bind(wait.as_secs_f64())
    .bind(config.dead_after.as_secs_f64())
    .fetch_optional(pool)
    .await?;
    let outcome = match dead {
        // Already a dead letter, or gone: this attempt still happened.
        None | Some(false) => Outcome::Failed,
        Some(true) => {
            tracing::warn!(id = %event.id, installation = %event.installation_id, why, "event dead-lettered");
            Outcome::DeadLetter
        }
    };
    app_log::delivery(pool, &attempted, outcome, Some(how.problem)).await;
    Ok(())
}

/// Make every event not delivered `dead_after` its first attempt, or its queuing, a dead
/// letter without its data, however it was to go (a webhook failing, or a gateway nobody
/// connects to); each app's log says so.
pub async fn expire(pool: &PgPool, dead_after: Duration) -> anyhow::Result<()> {
    sqlx::query(
        "WITH dead AS (UPDATE app_events SET dead_at = now(), data = '{}'::jsonb, \
             last_error = coalesce(last_error, 'expired') \
             WHERE dead_at IS NULL \
             AND coalesce(first_attempt_at, occurred_at) <= now() - make_interval(secs => $1) \
             RETURNING app_id, installation_id, workspace_id, type) \
         INSERT INTO app_log (app_id, installation_id, workspace_id, kind, what, outcome, error) \
         SELECT app_id, installation_id, workspace_id, 'delivery', type, 'dead_letter', $2 \
         FROM dead",
    )
    .bind(dead_after.as_secs_f64())
    .bind(Problem::Expired.word())
    .execute(pool)
    .await?;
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
