//! Channels in sections (`sections.v1`, docs/plans/2026-12-22-channel-sections.md): the
//! named groups a workspace's channels are listed in, and the order of both.
//!
//! Nothing here may tell someone that a channel they can't see exists (T110):
//! - a section is listed with the channels its viewer can read, and one with none of those
//!   only to people who manage channels, who see every section, empty or not ([`listed`]);
//! - a channel is moved by naming one it goes before, never by a number, so channels the
//!   mover can't see keep their places without the mover hearing of them ([`place_channel`]);
//! - only those who see what changed are told that something did;
//! - in the audit log, a channel's move is for those who can read it, and the sections'
//!   own entries for those who manage channels ([`crate::moderation::audit_log`]).

mod arranging;
pub mod http;

use std::collections::HashMap;

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use yapp_domain::{ChannelId, Power, SectionId, SectionName, Standing, UserId, WorkspaceId};
use yapp_protocol::http::AuditAction;
use yapp_protocol::sections::{MAX_SECTIONS, SectionDto};

use crate::authz::{self, readable_predicate};
use crate::channel_settings;
use crate::error::AppError;
use crate::moderation;
use crate::standing;

/// Every section of the workspaces `viewer` is in, in order, by workspace: for
/// [`listed`], which decides what `viewer` hears of them.
pub(crate) async fn of_workspaces_of(
    pool: &PgPool,
    viewer: UserId,
) -> Result<HashMap<Uuid, Vec<(Uuid, String)>>, AppError> {
    let rows: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT s.workspace_id, s.id, s.name FROM channel_sections s \
         JOIN memberships m ON m.workspace_id = s.workspace_id AND m.user_id = $1 \
         ORDER BY s.position, s.id",
    )
    .bind(viewer.as_uuid())
    .fetch_all(pool)
    .await?;
    let mut sections: HashMap<Uuid, Vec<(Uuid, String)>> = HashMap::new();
    for (workspace, id, name) in rows {
        sections.entry(workspace).or_default().push((id, name));
    }
    Ok(sections)
}

/// One workspace's `sections` as someone standing as `who` is told of them: `channels` are
/// those they can read, in order, each with its section.
pub(crate) fn listed(
    sections: Vec<(Uuid, String)>,
    channels: &[(ChannelId, Option<Uuid>)],
    who: &Standing,
) -> Vec<SectionDto> {
    let sees_empty = who.may(Power::ManageChannels);
    sections
        .into_iter()
        .map(|(id, name)| SectionDto {
            id: SectionId::from_uuid(id),
            name,
            channels: channels
                .iter()
                .filter(|(_, section)| *section == Some(id))
                .map(|(channel, _)| *channel)
                .collect(),
        })
        .filter(|s| sees_empty || !s.channels.is_empty())
        .collect()
}

/// A section `actor` may change, and it's their turn in its workspace.
struct Managed {
    workspace: WorkspaceId,
    name: String,
}

/// The section `id`, if `actor` may change it: `NotFound` if there is none or they aren't
/// in its workspace, `Forbidden` to members who don't manage channels only once they can
/// see it, else `NotFound` too.
async fn managed(
    conn: &mut PgConnection,
    actor: UserId,
    id: SectionId,
) -> Result<Managed, AppError> {
    let workspace: Option<Uuid> =
        sqlx::query_scalar("SELECT workspace_id FROM channel_sections WHERE id = $1")
            .bind(id.as_uuid())
            .fetch_optional(&mut *conn)
            .await?;
    let workspace = WorkspaceId::from_uuid(workspace.ok_or(AppError::NotFound)?);
    match standing::take_turn(conn, actor, workspace, Power::ManageChannels).await {
        Err(AppError::Forbidden) if !sees(conn, workspace, id).await?.contains(&actor) => {
            return Err(AppError::NotFound);
        }
        other => other?,
    };
    // Read once it's their turn: it may have been renamed, or be gone, since the line above.
    let name: Option<String> =
        sqlx::query_scalar("SELECT name FROM channel_sections WHERE id = $1")
            .bind(id.as_uuid())
            .fetch_optional(conn)
            .await?;
    Ok(Managed {
        workspace,
        name: name.ok_or(AppError::NotFound)?,
    })
}

/// Who `section` of `workspace` is listed to.
async fn sees(
    conn: &mut PgConnection,
    workspace: WorkspaceId,
    section: SectionId,
) -> Result<Vec<UserId>, AppError> {
    who_sees(conn, workspace, &[], &[section.as_uuid()]).await
}

/// Who can read one of `channels` of `workspace`, or is listed one of `sections`, as
/// [`listed`] decides it: those who manage channels, and those who can read a channel in it.
async fn who_sees(
    conn: &mut PgConnection,
    workspace: WorkspaceId,
    channels: &[Uuid],
    sections: &[Uuid],
) -> Result<Vec<UserId>, AppError> {
    let who: Vec<Uuid> = sqlx::query_scalar(concat!(
        "SELECT viewer.user_id FROM memberships viewer WHERE viewer.workspace_id = $1 AND (\
         (cardinality($3::uuid[]) > 0 AND (",
        standing::holds!("viewer", "'manage_channels'"),
        ")) OR EXISTS (SELECT 1 FROM channels c \
             LEFT JOIN channel_places p ON p.channel_id = c.id \
             WHERE c.workspace_id = $1 AND (c.id = ANY($2) OR p.section_id = ANY($3)) AND ",
        readable_predicate!("viewer.user_id"),
        "))"
    ))
    .bind(workspace.as_uuid())
    .bind(channels)
    .bind(sections)
    .fetch_all(conn)
    .await?;
    Ok(who.into_iter().map(UserId::from_uuid).collect())
}

/// Make a section in `workspace` as `actor`, last. Returns it and who sees it, to tell
/// them.
pub(crate) async fn create(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    name: &SectionName,
) -> Result<(SectionDto, Vec<UserId>), AppError> {
    let mut tx = pool.begin().await?;
    standing::take_turn(&mut tx, actor, workspace, Power::ManageChannels).await?;
    let mut order = section_order(&mut tx, workspace).await?;
    if order.len() >= MAX_SECTIONS {
        return Err(AppError::InvalidRequest(format!(
            "a workspace can have at most {MAX_SECTIONS} sections"
        )));
    }
    let id = SectionId::new();
    sqlx::query(
        "INSERT INTO channel_sections (id, workspace_id, name, position) VALUES ($1, $2, $3, 0)",
    )
    .bind(id.as_uuid())
    .bind(workspace.as_uuid())
    .bind(name.as_str())
    .execute(&mut *tx)
    .await?;
    order.push(id.as_uuid());
    put_sections_in_order(&mut tx, &order).await?;
    let made = AuditAction::SectionCreated;
    moderation::record(&mut tx, workspace, actor, made, None, name.as_str()).await?;
    let told = sees(&mut tx, workspace, id).await?;
    tx.commit().await?;
    let section = SectionDto {
        id,
        name: name.as_str().to_owned(),
        channels: Vec::new(),
    };
    Ok((section, told))
}

/// Rename `section` as `actor`. Returns who sees it.
pub(crate) async fn rename(
    pool: &PgPool,
    actor: UserId,
    section: SectionId,
    name: &SectionName,
) -> Result<Vec<UserId>, AppError> {
    let mut tx = pool.begin().await?;
    let was = managed(&mut tx, actor, section).await?;
    if was.name == name.as_str() {
        return Ok(Vec::new());
    }
    sqlx::query("UPDATE channel_sections SET name = $2 WHERE id = $1")
        .bind(section.as_uuid())
        .bind(name.as_str())
        .execute(&mut *tx)
        .await?;
    let detail = format!("{} to {}", was.name, name.as_str());
    let renamed = AuditAction::SectionRenamed;
    moderation::record(&mut tx, was.workspace, actor, renamed, None, &detail).await?;
    let told = sees(&mut tx, was.workspace, section).await?;
    tx.commit().await?;
    Ok(told)
}

/// Delete `section` as `actor`: its channels stay, after those in no section and in the
/// order they had. Returns who saw it.
pub(crate) async fn delete(
    pool: &PgPool,
    actor: UserId,
    section: SectionId,
) -> Result<Vec<UserId>, AppError> {
    let mut tx = pool.begin().await?;
    let was = managed(&mut tx, actor, section).await?;
    let told = sees(&mut tx, was.workspace, section).await?;
    let left = channel_order(&mut tx, was.workspace, Some(section)).await?;
    if !left.is_empty() {
        let mut order = channel_order(&mut tx, was.workspace, None).await?;
        order.extend(left);
        put_channels_in_order(&mut tx, None, &order).await?;
    }
    sqlx::query("DELETE FROM channel_sections WHERE id = $1")
        .bind(section.as_uuid())
        .execute(&mut *tx)
        .await?;
    let deleted = AuditAction::SectionDeleted;
    moderation::record(&mut tx, was.workspace, actor, deleted, None, &was.name).await?;
    tx.commit().await?;
    Ok(told)
}

/// Move `section` right before `before`, or last, as `actor`. Returns who sees it.
pub(crate) async fn place(
    pool: &PgPool,
    actor: UserId,
    section: SectionId,
    before: Option<SectionId>,
) -> Result<Vec<UserId>, AppError> {
    let mut tx = pool.begin().await?;
    let m = managed(&mut tx, actor, section).await?;
    let order = section_order(&mut tx, m.workspace).await?;
    let before = before.map(|b| b.as_uuid());
    let moved = moved(&order, section.as_uuid(), before).ok_or(AppError::NotFound)?;
    if moved == order {
        return Ok(Vec::new());
    }
    put_sections_in_order(&mut tx, &moved).await?;
    let told = sees(&mut tx, m.workspace, section).await?;
    tx.commit().await?;
    Ok(told)
}

/// Move `channel` to `section` (`None`: to no section), right before `before` there, or
/// last, as `actor`. Returns who can read it: nobody else's list changes. They're told
/// even when nothing moved: `actor` could otherwise tell a channel they can't see, which
/// theirs went past, from none.
pub(crate) async fn place_channel(
    pool: &PgPool,
    actor: UserId,
    channel: ChannelId,
    section: Option<SectionId>,
    before: Option<ChannelId>,
) -> Result<Vec<UserId>, AppError> {
    let mut tx = pool.begin().await?;
    let power = Power::ManageChannels;
    let workspace = channel_settings::managed(&mut tx, actor, channel, "sections", power).await?;
    standing::take_turn(&mut tx, actor, workspace, power).await?;
    // Read once it's their turn: they may have been kept out of it since.
    if !authz::can_read(&mut tx, actor, channel).await? {
        return Err(AppError::NotFound);
    }
    if crate::rooms::is_room(&mut tx, channel).await? {
        return Err(AppError::InvalidRequest(
            "a temporary room has no place to choose".into(),
        ));
    }
    let from = section_of(&mut tx, channel).await?;
    let to = match section {
        Some(id) => Some(name_of(&mut tx, workspace, id).await?),
        None => None,
    };
    // One they can't see is answered as one that isn't there.
    if let Some(before) = before
        && !authz::can_read(&mut tx, actor, before).await?
    {
        return Err(AppError::NotFound);
    }
    let order = channel_order(&mut tx, workspace, section).await?;
    let before = before.map(|b| b.as_uuid());
    let new = moved(&order, channel.as_uuid(), before).ok_or(AppError::NotFound)?;
    put_channels_in_order(&mut tx, section, &new).await?;
    if from.as_ref().map(|(id, _)| *id) != section {
        let from = from.as_ref().map(|(_, name)| name.as_str());
        log_move(&mut tx, (workspace, actor), channel, from, to.as_deref()).await?;
    }
    let told = authz::readers_of(&mut tx, channel).await?;
    tx.commit().await?;
    Ok(told)
}

/// Say in the audit log that `channel` went from one section, or none, to another, by name.
async fn log_move(
    tx: &mut PgConnection,
    (workspace, actor): (WorkspaceId, UserId),
    channel: ChannelId,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<(), AppError> {
    let name = moderation::name_in_log(&mut *tx, channel).await?;
    let detail = match (from, to) {
        (_, Some(to)) => format!("{name} to {to}"),
        (Some(from), None) => format!("{name} out of {from}"),
        (None, None) => name,
    };
    let moved = AuditAction::ChannelMoved;
    moderation::record_in_channel(tx, workspace, actor, moved, None, &detail, channel).await
}

/// The section `channel` is in, and its name.
async fn section_of(
    conn: &mut PgConnection,
    channel: ChannelId,
) -> Result<Option<(SectionId, String)>, AppError> {
    let row: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT s.id, s.name FROM channel_places p \
         JOIN channel_sections s ON s.id = p.section_id WHERE p.channel_id = $1",
    )
    .bind(channel.as_uuid())
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|(id, name)| (SectionId::from_uuid(id), name)))
}

/// The name of `section`, if it's `workspace`'s.
async fn name_of(
    conn: &mut PgConnection,
    workspace: WorkspaceId,
    section: SectionId,
) -> Result<String, AppError> {
    sqlx::query_scalar("SELECT name FROM channel_sections WHERE id = $1 AND workspace_id = $2")
        .bind(section.as_uuid())
        .bind(workspace.as_uuid())
        .fetch_optional(conn)
        .await?
        .ok_or(AppError::NotFound)
}

/// `order` with `what` right before `before`, or last; `what` needn't be in it yet.
/// `None` if `before` isn't there. Before itself is where it is.
fn moved(order: &[Uuid], what: Uuid, before: Option<Uuid>) -> Option<Vec<Uuid>> {
    if before == Some(what) {
        return order.contains(&what).then(|| order.to_vec());
    }
    let mut new: Vec<Uuid> = order.iter().copied().filter(|id| *id != what).collect();
    let at = match before {
        Some(before) => new.iter().position(|id| *id == before)?,
        None => new.len(),
    };
    new.insert(at, what);
    Some(new)
}

/// `workspace`'s sections, in order.
async fn section_order(
    conn: &mut PgConnection,
    workspace: WorkspaceId,
) -> Result<Vec<Uuid>, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT id FROM channel_sections WHERE workspace_id = $1 ORDER BY position, id",
    )
    .bind(workspace.as_uuid())
    .fetch_all(conn)
    .await?)
}

async fn put_sections_in_order(conn: &mut PgConnection, order: &[Uuid]) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE channel_sections s SET position = o.position::integer \
         FROM unnest($1::uuid[]) WITH ORDINALITY AS o (id, position) \
         WHERE s.id = o.id AND s.position <> o.position",
    )
    .bind(order)
    .execute(conn)
    .await?;
    Ok(())
}

/// The channels of `workspace` in `section` (`None`: in none), in order, whoever can see
/// them. Temporary rooms aren't among them: they come after the rest, as they're made.
async fn channel_order(
    conn: &mut PgConnection,
    workspace: WorkspaceId,
    section: Option<SectionId>,
) -> Result<Vec<Uuid>, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT c.id FROM channels c LEFT JOIN channel_places p ON p.channel_id = c.id \
         WHERE c.workspace_id = $1 AND NOT c.is_room AND p.section_id IS NOT DISTINCT FROM $2 \
         ORDER BY p.position NULLS LAST, c.created_at, c.name",
    )
    .bind(workspace.as_uuid())
    .bind(section.map(|s| s.as_uuid()))
    .fetch_all(conn)
    .await?)
}

/// Put `order` in `section`, in that order.
async fn put_channels_in_order(
    conn: &mut PgConnection,
    section: Option<SectionId>,
    order: &[Uuid],
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO channel_places AS p (channel_id, section_id, position) \
         SELECT o.id, $1, o.position::integer \
         FROM unnest($2::uuid[]) WITH ORDINALITY AS o (id, position) \
         ON CONFLICT (channel_id) DO UPDATE \
         SET section_id = excluded.section_id, position = excluded.position \
         WHERE (p.section_id, p.position) IS DISTINCT FROM (excluded.section_id, excluded.position)",
    )
    .bind(section.map(|s| s.as_uuid()))
    .bind(order)
    .execute(conn)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use yapp_domain::Role;

    use super::*;

    fn ids<const N: usize>() -> [Uuid; N] {
        std::array::from_fn(|n| Uuid::from_u128(n as u128 + 1))
    }

    #[test]
    fn a_move_goes_before_another_or_last() {
        let [a, b, c, new] = ids();
        let order = [a, b, c];
        assert_eq!(moved(&order, c, Some(a)), Some(vec![c, a, b]));
        assert_eq!(moved(&order, a, None), Some(vec![b, c, a]));
        assert_eq!(moved(&order, a, Some(b)), Some(vec![a, b, c]), "already");
        assert_eq!(moved(&order, b, Some(b)), Some(vec![a, b, c]), "itself");
        assert_eq!(moved(&order, new, Some(b)), Some(vec![a, new, b, c]));
        assert_eq!(moved(&order, a, Some(new)), None, "not there");
        assert_eq!(moved(&[], a, None), Some(vec![a]));
    }

    #[test]
    fn a_section_with_nothing_for_you_isnt_listed_unless_you_manage_channels() {
        let [work, board, empty] = ids();
        let sections = || {
            vec![
                (work, "Work".to_owned()),
                (board, "Board".to_owned()),
                (empty, "Empty".to_owned()),
            ]
        };
        let [design, general] = [ChannelId::new(), ChannelId::new()];
        // Board has a channel this person can't read, so it isn't among theirs.
        let theirs = [(general, None), (design, Some(work))];
        let names = |role| {
            let listed = listed(sections(), &theirs, &Standing::built_in(role));
            let said = listed.into_iter().map(|s| (s.name, s.channels));
            said.collect::<Vec<_>>()
        };
        for role in [Role::Member, Role::Moderator] {
            assert_eq!(names(role), [("Work".to_owned(), vec![design])]);
        }
        for role in [Role::Admin, Role::Owner] {
            assert_eq!(
                names(role),
                [
                    ("Work".to_owned(), vec![design]),
                    ("Board".to_owned(), vec![]),
                    ("Empty".to_owned(), vec![]),
                ],
                "empty and hidden look the same"
            );
        }
    }
}
