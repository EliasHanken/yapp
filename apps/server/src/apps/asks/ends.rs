//! What ends an ask without an answer: its time, and whatever stops its bot. Every question looks
//! at the clock itself, so the upkeep here only writes down what's true already, and tells people
//! and the bot.

use std::time::Duration;

use sqlx::PgConnection;
use uuid::Uuid;
use yapp_domain::{AppId, AskId, InstallationId};

use super::{Held, Place, state_called, state_now};
use crate::app::AppState;
use crate::apps::outbox;
use crate::chat;
use crate::error::AppError;

/// How often [`tell`] looks.
const EVERY: Duration = Duration::from_secs(10);

/// How many asks [`tell`] looks up at a time.
const AT_A_TIME: usize = 500;

/// Whose asks end.
#[derive(Debug, Clone, Copy)]
pub(in crate::apps) enum Whose {
    /// Of an app, wherever it's installed.
    App(AppId),
    Installation(InstallationId),
}

impl Whose {
    /// The app, or the installation.
    fn ids(self) -> (Option<Uuid>, Option<Uuid>) {
        match self {
            Whose::App(app) => (Some(app.as_uuid()), None),
            Whose::Installation(id) => (None, Some(id.as_uuid())),
        }
    }
}

/// End the open asks and the yeses not taken of `whose` bot, in the transaction that stops it: it's
/// disabled, paused, killed or uninstalled, or has a new token. Nothing brings them back. The
/// caller holds the app or the installation.
pub(in crate::apps) async fn stop(conn: &mut PgConnection, whose: Whose) -> Result<(), AppError> {
    stop_all_but(conn, whose, &[]).await
}

/// [`stop`], but for those whose action is one of `kept` (ids and titles): what a new version of
/// the app may still ask for.
pub(in crate::apps) async fn stop_all_but(
    conn: &mut PgConnection,
    whose: Whose,
    kept: &[(String, String)],
) -> Result<(), AppError> {
    let (app, installation) = whose.ids();
    let (ids, titles): (Vec<&str>, Vec<&str>) = kept
        .iter()
        .map(|(id, title)| (id.as_str(), title.as_str()))
        .unzip();
    sqlx::query(concat!(
        "UPDATE app_asks k SET state = CASE k.state WHEN 'open' THEN 'stopped' ELSE 'void' END, \
         over_at = clock_timestamp(), untold = true \
         WHERE (k.app_id = $1 OR k.installation_id = $2) AND ",
        state_now!(),
        " IN ('open', 'yes') AND NOT EXISTS (SELECT 1 FROM unnest($3::text[], $4::text[]) \
         AS a (id, title) WHERE a.id = k.action AND a.title = k.action_title)"
    ))
    .bind(app)
    .bind(installation)
    .bind(ids)
    .bind(titles)
    .execute(conn)
    .await?;
    Ok(())
}

/// Write down what the clock ended, and tell people and the bot of that and of what was
/// [stopped](stop): for the asks of `whose` bot, or for all there are. Oldest first. One that
/// fails is tried again at the next look, and keeps none behind it waiting.
pub(in crate::apps) async fn tell(state: &AppState, whose: Option<Whose>) -> Result<(), AppError> {
    let (app, installation) = whose.map_or((None, None), Whose::ids);
    let mut last = Uuid::nil();
    loop {
        let over: Vec<Uuid> = sqlx::query_scalar(concat!(
            "SELECT k.id FROM app_asks k WHERE k.id > $1 \
             AND ($2::uuid IS NULL OR k.app_id = $2) \
             AND ($3::uuid IS NULL OR k.installation_id = $3) \
             AND (k.untold OR (k.state IN ('open', 'yes') AND ",
            state_now!(),
            " <> k.state)) ORDER BY k.id LIMIT $4"
        ))
        .bind(last)
        .bind(app)
        .bind(installation)
        .bind(AT_A_TIME as i64)
        .fetch_all(&state.pool)
        .await?;
        for ask in &over {
            match tell_of(state, AskId::from_uuid(*ask)).await {
                // Deleted meanwhile, or its channel was.
                Ok(()) | Err(AppError::NotFound) => {}
                Err(e) => tracing::warn!(%ask, error = %e, "nobody was told that an ask is over"),
            }
        }
        match over.last() {
            Some(id) if over.len() == AT_A_TIME => last = *id,
            _ => return Ok(()),
        }
    }
}

async fn tell_of(state: &AppState, ask: AskId) -> Result<(), AppError> {
    let mut tx = state.pool.begin().await?;
    let place = Place::of(&mut tx, ask).await?;
    let held = Held::hold(&mut tx, ask, &place).await?;
    let news = sqlx::query(
        "UPDATE app_asks SET untold = false, state = $2, over_at = coalesce(over_at, CASE $2 \
         WHEN 'ran_out' THEN until ELSE answered_at + interval '1 hour' END) \
         WHERE id = $1 AND (untold OR state <> $2)",
    )
    .bind(held.id)
    .bind(&held.state)
    .execute(&mut *tx)
    .await?;
    if news.rows_affected() == 0 {
        return Ok(());
    }
    outbox::ask_over(&mut tx, &held.news(), state_called(&held.state)).await?;
    let message = held.changed(&mut tx).await?;
    tx.commit().await?;
    chat::publish_edit(state, held.channel(), &message, &[]).await;
    Ok(())
}

/// Run [`tell`] every so often, until the server stops.
pub(crate) fn spawn(state: AppState) {
    let stop = state.shutdown.clone();
    tokio::spawn(async move {
        let mut each = tokio::time::interval(EVERY);
        each.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = stop.cancelled() => return,
                _ = each.tick() => {}
            }
            if let Err(e) = tell(&state, None).await {
                tracing::warn!(error = %e, "looking for asks that are over");
            }
        }
    });
}
