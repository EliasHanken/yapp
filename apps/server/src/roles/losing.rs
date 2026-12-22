//! What someone loses along with a role: nobody keeps, or keeps for themselves, what was
//! taken from them. Each runs in the transaction of the change it follows, in the
//! workspace's turn ([`super::take_turn`]), and is audited as that change's doing.

use sqlx::{FromRow, PgConnection};
use uuid::Uuid;
use yapp_domain::{RoleId, Switches, UserId, WorkspaceId};
use yapp_protocol::http::AuditAction;
use yapp_protocol::roles::WentRoleDto;

use crate::error::AppError;
use crate::moderation::record;
use crate::workspaces::revoke_dead_links;

/// A custom role that went from someone along with a change.
#[derive(Debug, Clone, FromRow)]
pub(crate) struct Went {
    user_id: Uuid,
    role_id: Uuid,
    name: String,
    switches: Vec<String>,
}

impl Went {
    pub(super) fn turned_on(&self) -> Switches {
        Switches::from_names(&self.switches)
    }

    pub(super) fn is_from(&self, user: UserId) -> bool {
        self.user_id == user.as_uuid()
    }

    pub(super) fn into_dto(self) -> WentRoleDto {
        WentRoleDto {
            id: RoleId::from_uuid(self.role_id),
            name: self.name,
        }
    }
}

/// `user`'s built-in role was lowered in `workspace`: every custom role of theirs that turns
/// something on goes too, or they'd keep by it what they were lowered for. Those that turn
/// nothing on are groups, and stay.
pub(super) async fn when_lowered(
    tx: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    user: UserId,
) -> Result<Vec<Went>, AppError> {
    let went: Vec<Went> = sqlx::query_as(
        "DELETE FROM member_roles mr USING workspace_roles r \
         WHERE r.id = mr.role_id AND mr.workspace_id = $1 AND mr.user_id = $2 \
           AND r.switches <> '{}' \
         RETURNING mr.user_id, r.id AS role_id, r.name, r.switches",
    )
    .bind(workspace.as_uuid())
    .bind(user.as_uuid())
    .fetch_all(&mut *tx)
    .await?;
    audit(tx, actor, workspace, &went).await?;
    Ok(went)
}

/// What `people` have in `workspace` changed, as `actor`'s doing: end what they may no
/// longer have, the roles they gave themselves and the join links they made. Returns those
/// roles.
pub(super) async fn settle(
    tx: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    people: &[UserId],
) -> Result<Vec<Went>, AppError> {
    let went = self_given(&mut *tx, actor, workspace, people).await?;
    revoke_dead_links(tx, workspace, actor, people).await?;
    Ok(went)
}

/// Something `people` have in `workspace` changed. A role someone gave themselves stays only
/// while they may manage roles by something else than such a role: once that ends, all they
/// gave themselves goes.
async fn self_given(
    tx: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    people: &[UserId],
) -> Result<Vec<Went>, AppError> {
    let people: Vec<Uuid> = people.iter().map(|p| p.as_uuid()).collect();
    let went: Vec<Went> = sqlx::query_as(
        "DELETE FROM member_roles mr USING workspace_roles r \
         WHERE r.id = mr.role_id AND mr.workspace_id = $1 AND mr.user_id = ANY($2) \
           AND mr.given_by = mr.user_id \
           AND NOT EXISTS (SELECT 1 FROM memberships m \
             WHERE m.workspace_id = $1 AND m.user_id = mr.user_id \
               AND (m.role IN ('owner', 'admin') OR EXISTS ( \
                 SELECT 1 FROM workspace_roles by_role \
                 WHERE by_role.workspace_id = $1 AND 'manage_roles' = ANY(by_role.switches) \
                   AND (m.role = ANY(by_role.held_by) OR EXISTS ( \
                     SELECT 1 FROM member_roles other WHERE other.role_id = by_role.id \
                       AND other.user_id = m.user_id \
                       AND other.given_by IS DISTINCT FROM other.user_id))))) \
         RETURNING mr.user_id, r.id AS role_id, r.name, r.switches",
    )
    .bind(workspace.as_uuid())
    .bind(people)
    .fetch_all(&mut *tx)
    .await?;
    audit(tx, actor, workspace, &went).await?;
    Ok(went)
}

async fn audit(
    tx: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    went: &[Went],
) -> Result<(), AppError> {
    for role in went {
        let from = Some(UserId::from_uuid(role.user_id));
        let action = AuditAction::RoleTaken;
        record(&mut *tx, workspace, actor, action, from, &role.name).await?;
    }
    Ok(())
}
