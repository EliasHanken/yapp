//! Workspaces, channels and roles (M1 slice 4). The rules:
//! - anyone signed in may create a workspace and becomes its only owner;
//! - the owner and admins create channels; a private channel starts with its creator;
//! - the owner sets the built-in roles, and admins those below their own; custom ones are
//!   [`crate::roles`];
//! - the owner removes anyone else, admins remove members, and anyone but the owner may
//!   leave; leaving a workspace also leaves its private channels;
//! - join links work only while their maker may invite: removing someone, or taking that
//!   from them, revokes the links they made;
//! - to someone outside a workspace it does not exist (`NotFound`, never `Forbidden`).
//!
//! Every change returns the users whose view changed, for [`crate::hub::Hub::access_changed`].

use std::collections::HashMap;

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use yapp_domain::{
    ChannelId, ChannelKind, ChannelMedium, ChannelName, Known, Level, Power, Role, RoleId, Seq,
    UserId, WorkspaceId, WorkspaceName,
};
use yapp_protocol::http::{AuditAction, ChannelDto, MemberDto};

use crate::error::AppError;
use crate::moderation;
use crate::profiles::user_dto;
use crate::roles;
use crate::standing::{self, Standing};

/// Workspaces one user may own.
pub const MAX_OWNED_WORKSPACES: i64 = 50;
/// Channels one workspace may have.
pub const MAX_CHANNELS: i64 = 500;

/// Create a workspace owned by `owner`, with what `template` brings (a public
/// `#general` for [`yapp_domain::WorkspaceTemplate::Blank`]).
pub async fn create_workspace(
    pool: &PgPool,
    owner: UserId,
    name: &WorkspaceName,
    template: &yapp_domain::Template,
) -> Result<WorkspaceId, AppError> {
    let mut tx = pool.begin().await?;
    // Serialize one user's creations so the cap holds under concurrency.
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR UPDATE")
        .bind(owner.as_uuid())
        .execute(&mut *tx)
        .await?;
    let owned: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM memberships WHERE user_id = $1 AND role = 'owner'",
    )
    .bind(owner.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    if owned >= MAX_OWNED_WORKSPACES {
        return Err(AppError::InvalidRequest(format!(
            "you can own at most {MAX_OWNED_WORKSPACES} workspaces"
        )));
    }
    let id = WorkspaceId::new();
    sqlx::query("INSERT INTO workspaces (id, name) VALUES ($1, $2)")
        .bind(id.as_uuid())
        .bind(name.as_str())
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'owner')")
        .bind(id.as_uuid())
        .bind(owner.as_uuid())
        .execute(&mut *tx)
        .await?;
    crate::welcome::apply_template(&mut tx, id, owner, template).await?;
    tx.commit().await?;
    Ok(id)
}

/// `user`'s role in `workspace`, if they are a member.
pub async fn role_of(
    db: &mut PgConnection,
    user: UserId,
    workspace: WorkspaceId,
) -> Result<Option<Role>, AppError> {
    let role: Option<String> =
        sqlx::query_scalar("SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2")
            .bind(workspace.as_uuid())
            .bind(user.as_uuid())
            .fetch_optional(db)
            .await?;
    role.map(|r| parse_role(&r)).transpose()
}

fn parse_role(stored: &str) -> Result<Role, AppError> {
    Role::parse(stored)
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("unknown role {stored:?} in database")))
}

/// Create a channel in `workspace` as `actor`. Returns it and the users who can now see it.
pub async fn create_channel(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    name: &ChannelName,
    kind: ChannelKind,
    medium: ChannelMedium,
) -> Result<(ChannelDto, Vec<UserId>), AppError> {
    // Requests refuse these already (`yapp_protocol::strict`); never store one.
    if !kind.is_known() || !medium.is_known() {
        return Err(AppError::InvalidRequest(
            "a kind of channel this server doesn't know".into(),
        ));
    }
    let mut tx = pool.begin().await?;
    standing::ensure_may(&mut tx, actor, workspace, Power::ManageChannels).await?;
    let new = NewChannel {
        name,
        kind,
        medium,
        is_room: false,
    };
    let made = insert_channel(&mut tx, actor, workspace, new).await?;
    tx.commit().await?;
    Ok(made)
}

/// A channel to make.
pub(crate) struct NewChannel<'a> {
    pub name: &'a ChannelName,
    pub kind: ChannelKind,
    pub medium: ChannelMedium,
    /// A temporary room, whose name needn't be free.
    pub is_room: bool,
}

/// The part of [`create_channel`] that makes it, in the caller's transaction: the caller
/// has decided that `maker` may.
pub(crate) async fn insert_channel(
    tx: &mut PgConnection,
    maker: UserId,
    workspace: WorkspaceId,
    new: NewChannel<'_>,
) -> Result<(ChannelDto, Vec<UserId>), AppError> {
    let NewChannel {
        name,
        kind,
        medium,
        is_room,
    } = new;
    // Serialize channel creation per workspace so the cap holds under concurrency.
    sqlx::query("SELECT 1 FROM workspaces WHERE id = $1 FOR NO KEY UPDATE")
        .bind(workspace.as_uuid())
        .execute(&mut *tx)
        .await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM channels WHERE workspace_id = $1")
        .bind(workspace.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
    if count >= MAX_CHANNELS {
        return Err(AppError::InvalidRequest(format!(
            "a workspace can have at most {MAX_CHANNELS} channels"
        )));
    }
    let id = ChannelId::new();
    let inserted = sqlx::query(
        "INSERT INTO channels (id, workspace_id, name, kind, medium, is_room) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (workspace_id, name) WHERE NOT is_room DO NOTHING",
    )
    .bind(id.as_uuid())
    .bind(workspace.as_uuid())
    .bind(name.as_str())
    .bind(kind.as_str())
    .bind(medium.as_str())
    .bind(is_room)
    .execute(&mut *tx)
    .await?;
    if inserted.rows_affected() == 0 {
        return Err(AppError::NameTaken);
    }
    let can_see = match kind {
        // Unknown is refused above; were it not, it would be as closed as private.
        ChannelKind::Private | ChannelKind::Unknown => {
            sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2)")
                .bind(id.as_uuid())
                .bind(maker.as_uuid())
                .execute(&mut *tx)
                .await?;
            vec![maker]
        }
        ChannelKind::Public => member_ids(&mut *tx, workspace).await?,
    };
    let channel = ChannelDto {
        id,
        workspace_id: workspace,
        name: name.as_str().to_owned(),
        kind,
        medium,
        latest_seq: Seq::ZERO,
        last_read_seq: Seq::ZERO,
        topic: String::new(),
        muted: false,
        muted_until: None,
        slow_mode_s: 0,
        room: None,
    };
    Ok((channel, can_see))
}

pub(crate) async fn member_ids(
    db: &mut PgConnection,
    workspace: WorkspaceId,
) -> Result<Vec<UserId>, AppError> {
    let ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT user_id FROM memberships WHERE workspace_id = $1")
            .bind(workspace.as_uuid())
            .fetch_all(db)
            .await?;
    Ok(ids.into_iter().map(UserId::from_uuid).collect())
}

/// The members of `workspace`, owner first, then admins, then members, by username. With
/// `with_roles`, also the custom roles each holds and, for staff, how high each stands.
pub async fn members(
    pool: &PgPool,
    viewer: UserId,
    workspace: WorkspaceId,
    with_roles: bool,
) -> Result<Vec<MemberDto>, AppError> {
    let mut conn = pool.acquire().await?;
    let viewer = standing::level_of(&mut conn, viewer, workspace)
        .await?
        .ok_or(AppError::NotFound)?;
    let mut held: HashMap<UserId, Vec<RoleId>> = HashMap::new();
    let mut standings = HashMap::new();
    if with_roles {
        let rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT mr.user_id, mr.role_id FROM member_roles mr \
             JOIN workspace_roles r ON r.id = mr.role_id \
             WHERE mr.workspace_id = $1 ORDER BY lower(r.name)",
        )
        .bind(workspace.as_uuid())
        .fetch_all(&mut *conn)
        .await?;
        for (user, role) in rows {
            let roles = held.entry(UserId::from_uuid(user)).or_default();
            roles.push(RoleId::from_uuid(role));
        }
        // How high someone stands tells what their roles turn on, which is staff's to know.
        if viewer.is_at_least(Level::Staff) {
            standings = standing::everyone_in(&mut conn, workspace).await?;
        }
    }
    let rows: Vec<(Uuid, String, String, Option<Uuid>, bool, String)> = sqlx::query_as(
        "SELECT u.id, u.username, u.display_name, u.avatar_id, u.kind = 'bot', m.role \
         FROM memberships m \
         JOIN users u ON u.id = m.user_id WHERE m.workspace_id = $1 \
         ORDER BY CASE m.role WHEN 'owner' THEN 0 WHEN 'admin' THEN 1 ELSE 2 END, \
                  lower(u.username)",
    )
    .bind(workspace.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    rows.into_iter()
        .map(|(id, username, display_name, avatar, bot, role)| {
            let user = UserId::from_uuid(id);
            Ok(MemberDto {
                user: user_dto(id, username, display_name, avatar, bot),
                role: parse_role(&role)?,
                roles: held.remove(&user).unwrap_or_default(),
                level: standings.get(&user).map(|s| s.level()),
            })
        })
        .collect()
}

/// Give `target` the built-in `role` of `workspace`: the owner to anyone, admins to those
/// below them and up to moderator ([`roles::ensure_may_set`]). Nobody changes their own, and
/// the owner's never changes. Someone lowered loses the custom roles that would keep them
/// where they were ([`roles::after_setting`]). The change, its audit entries and the end of
/// the links they may no longer make commit together. Returns what it did.
pub async fn set_role(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    target: UserId,
    role: Role,
) -> Result<roles::Changed, AppError> {
    let mut tx = pool.begin().await?;
    let standing = roles::take_turn(&mut tx, actor, workspace).await?;
    if role == Role::Owner {
        return Err(AppError::InvalidRequest("a workspace has one owner".into()));
    }
    if target == actor {
        return Err(AppError::InvalidRequest(match standing.level() {
            Level::Owner => "the owner's role can't change".into(),
            _ => "your own role is for someone above you to change".into(),
        }));
    }
    if crate::apps::is_bot(&mut tx, target).await? {
        return Err(AppError::UninstallApp);
    }
    let now = standing::look_up(&mut tx, target, workspace)
        .await?
        .ok_or(AppError::NotFound)?;
    let change = (now.role(), role);
    roles::ensure_may_set(&mut tx, &standing, workspace, now.level(), change).await?;
    let done =
        sqlx::query("UPDATE memberships SET role = $3 WHERE workspace_id = $1 AND user_id = $2")
            .bind(workspace.as_uuid())
            .bind(target.as_uuid())
            .bind(role.as_str())
            .execute(&mut *tx)
            .await?;
    if done.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }
    moderation::record(
        &mut tx,
        workspace,
        actor,
        AuditAction::RoleChanged,
        Some(target),
        role.as_str(),
    )
    .await?;
    let changed = roles::after_setting(&mut tx, actor, workspace, target, change).await?;
    tx.commit().await?;
    Ok(changed)
}

/// Revoke the join links of those of `makers` who may no longer invite people to
/// `workspace`, as `actor`'s doing: their roles changed.
pub(crate) async fn revoke_dead_links(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    actor: UserId,
    makers: &[UserId],
) -> Result<(), AppError> {
    let ids: Vec<Uuid> = makers.iter().map(|u| u.as_uuid()).collect();
    let lost: Vec<Uuid> = sqlx::query_scalar(concat!(
        "SELECT DISTINCT i.created_by FROM invites i WHERE i.workspace_id = $1 \
         AND i.created_by = ANY($2) AND NOT i.creates_accounts AND i.revoked_at IS NULL \
         AND NOT EXISTS (SELECT 1 FROM memberships m WHERE m.workspace_id = $1 \
             AND m.user_id = i.created_by AND ",
        standing::holds!("m", "'invite_people'"),
        ")"
    ))
    .bind(workspace.as_uuid())
    .bind(ids)
    .fetch_all(&mut *db)
    .await?;
    for maker in lost {
        revoke_links_by(db, workspace, UserId::from_uuid(maker), actor, "demoted").await?;
    }
    Ok(())
}

/// Revoke the join links `user` made for `workspace` (they may no longer invite), and
/// record it as `actor`'s doing, `why`, unless they did it to themselves.
async fn revoke_links_by(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    user: UserId,
    actor: UserId,
    why: &str,
) -> Result<(), AppError> {
    let revoked = sqlx::query(
        "UPDATE invites SET revoked_at = now() WHERE workspace_id = $1 AND created_by = $2 \
         AND NOT creates_accounts AND revoked_at IS NULL",
    )
    .bind(workspace.as_uuid())
    .bind(user.as_uuid())
    .execute(&mut *db)
    .await?
    .rows_affected();
    if revoked > 0 && actor != user {
        moderation::record(
            db,
            workspace,
            actor,
            AuditAction::InviteRevoked,
            Some(user),
            why,
        )
        .await?;
    }
    Ok(())
}

/// Remove `target` from `workspace`, or leave it when `target` is `actor` (a time-out
/// keeps nobody from leaving). Their access to
/// the workspace's private channels ends too, so rejoining later starts afresh. Returns
/// the user whose view changed.
pub async fn remove_member(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    target: UserId,
) -> Result<UserId, AppError> {
    let mut tx = pool.begin().await?;
    let changed = remove_member_in(&mut tx, actor, workspace, target).await?;
    tx.commit().await?;
    Ok(changed)
}

/// [`remove_member`] in the caller's transaction `tx`, which commits it.
pub(crate) async fn remove_member_in(
    tx: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    target: UserId,
) -> Result<UserId, AppError> {
    // Before reading where they stand: a role given meanwhile counts.
    moderation::lock_bans(&mut *tx, workspace, moderation::BanLock::Change).await?;
    let actor_standing = Standing::of(&mut *tx, actor, workspace).await?;
    if target == actor {
        if actor_standing.level() == Level::Owner {
            return Err(AppError::InvalidRequest(
                "the owner can't leave their workspace".into(),
            ));
        }
    } else {
        let target_level = standing::level_of(&mut *tx, target, workspace)
            .await?
            .ok_or(AppError::NotFound)?;
        actor_standing.may_on(Power::RemoveMember, Some(target_level))?;
        if crate::apps::is_bot(&mut *tx, target).await? {
            return Err(AppError::UninstallApp);
        }
    }
    remove_in(&mut *tx, actor, workspace, target).await?;
    if target != actor {
        moderation::record(
            &mut *tx,
            workspace,
            actor,
            AuditAction::MemberRemoved,
            Some(target),
            "",
        )
        .await?;
    }
    Ok(target)
}

/// Take `target` out of `workspace` and its private channels, revoking links they made
/// (as `actor`'s doing) and their AI tokens for it: the part of removing, leaving and
/// banning that changes rows. The caller has checked permission. Nothing happens if
/// they're not in it.
pub(crate) async fn remove_in(
    tx: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    target: UserId,
) -> Result<(), AppError> {
    // Lock the membership first: a concurrent add to a private channel holds it shared
    // until it commits, so the delete below then sees (and removes) what it added.
    sqlx::query("SELECT 1 FROM memberships WHERE workspace_id = $1 AND user_id = $2 FOR UPDATE")
        .bind(workspace.as_uuid())
        .bind(target.as_uuid())
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "DELETE FROM channel_members cm USING channels c \
         WHERE c.id = cm.channel_id AND c.workspace_id = $1 AND cm.user_id = $2",
    )
    .bind(workspace.as_uuid())
    .bind(target.as_uuid())
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM memberships WHERE workspace_id = $1 AND user_id = $2")
        .bind(workspace.as_uuid())
        .bind(target.as_uuid())
        .execute(&mut *tx)
        .await?;
    // Leaving, removal and bans all come here: their AI tokens for it end with the
    // membership, and rejoining starts without them.
    crate::ai_tokens::revoke_in_workspace(&mut *tx, workspace, target).await?;
    revoke_links_by(tx, workspace, target, actor, "removed").await
}
