//! Ending the tokens of bots that somebody made, with their sessions, for a recovery code, the
//! operator's reset and a ban. The bots of agents are apart ([`super::agents::unlink_all_of`]):
//! theirs ends with a new password too, as only their owner has them. Others rely on these bots.

use sqlx::PgConnection;
use uuid::Uuid;
use yapp_domain::{InstallationId, UserId, WorkspaceId};
use yapp_protocol::http::AuditAction;

use super::asks::ends;
use super::bot::BotPrincipal;
use super::installs;
use super::panels::Whose;
use crate::account::Ends;
use crate::app::AppState;
use crate::error::AppError;
use crate::moderation;

/// Lock every installation whose token or code `person`'s account may end, or those in `workspace`,
/// in the order of their ids, until the transaction ends. Taken before those are, as whoever
/// removes an installation has it first and then what belongs to it.
pub(super) async fn hold_all_of(
    tx: &mut PgConnection,
    person: UserId,
    workspace: Option<WorkspaceId>,
) -> Result<(), AppError> {
    sqlx::query(
        "SELECT 1 FROM app_installations WHERE id IN ( \
             SELECT installation_id FROM bot_tokens WHERE made_by = $1 \
             UNION SELECT installation_id FROM agents WHERE owner_id = $1 \
             UNION SELECT i.id FROM app_installations i JOIN apps a ON a.id = i.app_id \
                 WHERE a.made AND a.developer_id = $1) \
         AND ($2::uuid IS NULL OR workspace_id = $2) \
         ORDER BY id FOR NO KEY UPDATE",
    )
    .bind(person.as_uuid())
    .bind(workspace.map(|w| w.as_uuid()))
    .execute(tx)
    .await?;
    Ok(())
}

/// End every bot's token that `person` made, or those that `which` says, and unlink the computers
/// that have one. The bots stay, and where they are; they're silent until somebody makes a new
/// token, and what they asked and nobody answered is over. Each community's audit log says that
/// `person` did it, or who banned them, not why. The caller holds `person`'s row, locked if making
/// a token is to wait for it, and calls [`ended`] once it's committed.
pub(crate) async fn end_made_by(
    tx: &mut PgConnection,
    person: UserId,
    which: Ends<InstallationId>,
) -> Result<Vec<InstallationId>, AppError> {
    hold_all_of(&mut *tx, person, which.workspace()).await?;
    // By what the token itself says: one that somebody else makes meanwhile is theirs.
    let gone: Vec<Uuid> = sqlx::query_scalar(
        "DELETE FROM bot_tokens WHERE made_by = $1 \
             AND ($2::uuid IS NULL OR installation_id = $2) \
             AND ($3::uuid IS NULL OR installation_id IN \
                 (SELECT id FROM app_installations WHERE workspace_id = $3)) \
         RETURNING installation_id",
    )
    .bind(person.as_uuid())
    .bind(which.only().map(|id| id.as_uuid()))
    .bind(which.workspace().map(|w| w.as_uuid()))
    .fetch_all(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM app_linked_computers WHERE installation_id = ANY($1)")
        .bind(&gone)
        .execute(&mut *tx)
        .await?;
    for installation in &gone {
        let whose = ends::Whose::Installation(InstallationId::from_uuid(*installation));
        ends::stop(&mut *tx, whose).await?;
    }
    let mut ended = Vec::new();
    for (installation, workspace, bot, name) in installs::names_of(&mut *tx, &gone).await? {
        moderation::record(
            &mut *tx,
            WorkspaceId::from_uuid(workspace),
            which.by(person),
            AuditAction::AppTokenEnded,
            Some(UserId::from_uuid(bot)),
            &name,
        )
        .await?;
        ended.push(InstallationId::from_uuid(installation));
    }
    Ok(ended)
}

/// End the token that `bot` asked with, and unlink the computer that has it. For a computer whose
/// person said no after all ([`super::making`]): nobody else has that token, and nobody is to.
/// The bot itself is who did it in the audit log, as that's all that's known.
pub(super) async fn give_up(state: &AppState, bot: &BotPrincipal) -> Result<(), AppError> {
    let id = bot.installation.as_uuid();
    let mut tx = state.pool.begin().await?;
    sqlx::query("SELECT 1 FROM app_installations WHERE id = $1 FOR NO KEY UPDATE")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    // A new one that came meanwhile isn't this one's to end.
    let gone = sqlx::query("DELETE FROM bot_tokens WHERE installation_id = $1 AND token_hash = $2")
        .bind(id)
        .bind(bot.token.as_bytes())
        .execute(&mut *tx)
        .await?;
    if gone.rows_affected() == 0 {
        return Err(AppError::Unauthorized);
    }
    sqlx::query("DELETE FROM app_linked_computers WHERE installation_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    ends::stop(&mut tx, ends::Whose::Installation(bot.installation)).await?;
    for (_, workspace, user, name) in installs::names_of(&mut tx, &[id]).await? {
        let (workspace, user) = (WorkspaceId::from_uuid(workspace), UserId::from_uuid(user));
        let action = AuditAction::AppTokenEnded;
        moderation::record(&mut tx, workspace, user, action, Some(user), &name).await?;
    }
    tx.commit().await?;
    ended(state, &[bot.installation]).await;
    Ok(())
}

/// End the codes nobody used yet for the apps the server made for `person`, their agents' too, as
/// `which` says, whose installations [`end_made_by`] has locked. Answers how many.
pub(crate) async fn end_codes_of(
    tx: &mut PgConnection,
    person: UserId,
    which: Ends<InstallationId>,
) -> Result<u64, AppError> {
    let ended = sqlx::query(
        "DELETE FROM app_link_codes c USING app_installations i, apps a \
         WHERE i.id = c.installation_id AND a.id = i.app_id AND a.made \
         AND a.developer_id = $1 AND ($2::uuid IS NULL OR i.id = $2) \
         AND ($3::uuid IS NULL OR i.workspace_id = $3)",
    )
    .bind(person.as_uuid())
    .bind(which.only().map(|id| id.as_uuid()))
    .bind(which.workspace().map(|id| id.as_uuid()))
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
