//! Ending the tokens of bots that somebody made, with their sessions, for a recovery code and the
//! operator's reset. The bots of agents are apart ([`super::agents::unlink_all_of`]): theirs ends
//! with a new password too, as only their owner has them. Others rely on these bots.

use sqlx::PgConnection;
use uuid::Uuid;
use yapp_domain::{InstallationId, UserId, WorkspaceId};
use yapp_protocol::http::AuditAction;

use super::installs;
use super::panels::Whose;
use crate::app::AppState;
use crate::error::AppError;
use crate::moderation;

/// Lock every installation whose token or code `person`'s account may end, in the order of their
/// ids, until the transaction ends. Taken before those are, as whoever removes an installation has
/// it first and then what belongs to it.
pub(super) async fn hold_all_of(tx: &mut PgConnection, person: UserId) -> Result<(), AppError> {
    sqlx::query(
        "SELECT 1 FROM app_installations WHERE id IN ( \
             SELECT installation_id FROM bot_tokens WHERE made_by = $1 \
             UNION SELECT installation_id FROM agents WHERE owner_id = $1 \
             UNION SELECT i.id FROM app_installations i JOIN apps a ON a.id = i.app_id \
                 WHERE a.made AND a.developer_id = $1) \
         ORDER BY id FOR NO KEY UPDATE",
    )
    .bind(person.as_uuid())
    .execute(tx)
    .await?;
    Ok(())
}

/// End every bot's token that `person` made, or `only` that one's, and unlink the computers that
/// have one. The bots stay, and where they are; they're silent until somebody makes a new token.
/// Each community's audit log says that `person` did it, not why. The caller holds `person`'s row,
/// locked if making a token is to wait for it, and calls [`ended`] once it's committed.
pub(crate) async fn end_made_by(
    tx: &mut PgConnection,
    person: UserId,
    only: Option<InstallationId>,
) -> Result<Vec<InstallationId>, AppError> {
    hold_all_of(&mut *tx, person).await?;
    // By what the token itself says: one that somebody else makes meanwhile is theirs.
    let gone: Vec<Uuid> = sqlx::query_scalar(
        "DELETE FROM bot_tokens WHERE made_by = $1 \
             AND ($2::uuid IS NULL OR installation_id = $2) RETURNING installation_id",
    )
    .bind(person.as_uuid())
    .bind(only.map(|id| id.as_uuid()))
    .fetch_all(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM app_linked_computers WHERE installation_id = ANY($1)")
        .bind(&gone)
        .execute(&mut *tx)
        .await?;
    let mut ended = Vec::new();
    for (installation, workspace, bot, name) in installs::names_of(&mut *tx, &gone).await? {
        moderation::record(
            &mut *tx,
            WorkspaceId::from_uuid(workspace),
            person,
            AuditAction::AppTokenEnded,
            Some(UserId::from_uuid(bot)),
            &name,
        )
        .await?;
        ended.push(InstallationId::from_uuid(installation));
    }
    Ok(ended)
}

/// End the codes nobody used yet for the apps the server made for `person`, their agents' too, or
/// for `only` that one, whose installations [`end_made_by`] has locked. Answers how many.
pub(crate) async fn end_codes_of(
    tx: &mut PgConnection,
    person: UserId,
    only: Option<InstallationId>,
) -> Result<u64, AppError> {
    let ended = sqlx::query(
        "DELETE FROM app_link_codes c USING app_installations i, apps a \
         WHERE i.id = c.installation_id AND a.id = i.app_id AND a.made \
         AND a.developer_id = $1 AND ($2::uuid IS NULL OR i.id = $2)",
    )
    .bind(person.as_uuid())
    .bind(only.map(|id| id.as_uuid()))
    .execute(tx)
    .await?;
    Ok(ended.rows_affected())
}

/// The tokens of `installations` were ended, and that's committed: what they have open here ends.
pub(crate) async fn ended(state: &AppState, installations: &[InstallationId]) {
    state.bot_gateways.look_again(installations);
    for installation in installations {
        super::changed(state, Whose::Installation(*installation)).await;
    }
}
