//! Direct messages (M1 slice 4b): conversations between 2 to
//! [`MAX_DIRECT_MEMBERS`] people, outside any workspace. You can message people you share
//! a workspace with, and your friends; to you, anyone else does not exist (`NotFound`). One set of people has
//! one conversation: opening it again returns the same one. Someone who asks first, or
//! takes messages only from people they already talk to, decides how a new one reaches
//! them ([`crate::dm_requests`]).

use std::collections::{BTreeSet, HashMap};

use sqlx::PgPool;
use uuid::Uuid;
use yapp_domain::{ChannelId, MAX_DIRECT_MEMBERS, Seq, UserId};
use yapp_protocol::http::{DirectDto, UserDto};

use crate::blocks;
use crate::error::AppError;
use crate::profiles::user_dto;

/// What opening a conversation did.
pub struct Opened {
    pub direct: DirectDto,
    /// Whose devices need to resync to see it: its accepted members when it was just
    /// made, or `me` when it was a request waiting on me.
    pub resync: Vec<UserId>,
    /// It was a request waiting on `me`: opening it yourself accepts it, so your requests
    /// changed.
    pub accepted_request: bool,
}

/// The conversation between `me` and `others`, created if needed. Nobody with a block
/// between them and `me` can be in it. `may_start` is asked before creating one (a limit
/// on new conversations); opening an existing one never counts. A new one waits on
/// those of `others` who ask first and don't already talk with `me`, and isn't made at
/// all if one of them takes messages only from people they already talk to
/// ([`AppError::DmClosed`]). Opening one that waits on `me` accepts it: I'm writing to
/// them.
pub async fn open(
    pool: &PgPool,
    me: UserId,
    others: &[UserId],
    may_start: impl FnOnce() -> Result<(), AppError>,
) -> Result<Opened, AppError> {
    let others: BTreeSet<Uuid> = others
        .iter()
        .map(|u| u.as_uuid())
        .filter(|u| *u != me.as_uuid())
        .collect();
    if others.is_empty() {
        return Err(AppError::InvalidRequest(
            "name at least one other person".into(),
        ));
    }
    if others.len() + 1 > MAX_DIRECT_MEMBERS {
        return Err(AppError::InvalidRequest(format!(
            "a conversation has at most {MAX_DIRECT_MEMBERS} people"
        )));
    }
    let others: Vec<Uuid> = others.into_iter().collect();
    let reachable: i64 = sqlx::query_scalar(concat!(
        // Only people: a bot is never in a conversation (ADR-0016), so to this it is
        // someone you can't reach. Someone shares a workspace with you, or is your friend.
        "SELECT count(*) FROM users u WHERE u.id = ANY($2) AND u.kind = 'person' AND (\
             EXISTS (SELECT 1 FROM memberships m1 \
                 JOIN memberships m2 ON m2.workspace_id = m1.workspace_id \
                 WHERE m1.user_id = $1 AND m2.user_id = u.id) \
             OR ",
        crate::friends::friends!("$1", "u.id"),
        ")"
    ))
    .bind(me.as_uuid())
    .bind(&others)
    .fetch_one(pool)
    .await?;
    if reachable != others.len() as i64 {
        return Err(AppError::NotFound);
    }
    let mut conn = pool.acquire().await?;
    if blocks::any_between(&mut conn, me, &others).await? {
        return Err(AppError::Forbidden);
    }
    drop(conn);

    let mut members = others;
    members.push(me.as_uuid());
    members.sort();
    let key = members
        .iter()
        .map(Uuid::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let mut tx = pool.begin().await?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM channels WHERE direct_key = $1)")
            .bind(&key)
            .fetch_one(&mut *tx)
            .await?;
    // Asked after the limit and the peace checks, so trying many people's doors costs
    // as much as starting conversations.
    let mut waiting: Vec<Uuid> = Vec::new();
    if !exists {
        may_start()?;
        let others: Vec<Uuid> = members
            .iter()
            .copied()
            .filter(|m| *m != me.as_uuid())
            .collect();
        crate::peace::may_start_direct(&mut tx, me, &others).await?;
        waiting = crate::dm_requests::waits_on(&mut tx, me, &others).await?;
    }
    let new_id = ChannelId::new();
    let created = sqlx::query(
        "INSERT INTO channels (id, workspace_id, name, kind, direct_key) \
         VALUES ($1, NULL, '', 'direct', $2) ON CONFLICT (direct_key) DO NOTHING",
    )
    .bind(new_id.as_uuid())
    .bind(&key)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if created {
        sqlx::query(
            "INSERT INTO channel_members (channel_id, user_id, request) \
             SELECT $1, m, CASE WHEN m = ANY($3) THEN 'pending' END FROM unnest($2::uuid[]) m",
        )
        .bind(new_id.as_uuid())
        .bind(&members)
        .bind(&waiting)
        .execute(&mut *tx)
        .await?;
    }
    let id: Uuid = sqlx::query_scalar("SELECT id FROM channels WHERE direct_key = $1")
        .bind(&key)
        .fetch_one(&mut *tx)
        .await?;
    let accepted_request = !created
        && sqlx::query(
            "UPDATE channel_members SET request = NULL \
             WHERE channel_id = $1 AND user_id = $2 AND request IS NOT NULL",
        )
        .bind(id)
        .bind(me.as_uuid())
        .execute(&mut *tx)
        .await?
        .rows_affected()
            == 1;
    tx.commit().await?;
    let direct = list_where(pool, me, Some(ChannelId::from_uuid(id)))
        .await?
        .pop()
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("opened conversation not listed")))?;
    let resync = if created {
        (members.iter())
            .filter(|m| !waiting.contains(m))
            .map(|m| UserId::from_uuid(*m))
            .collect()
    } else if accepted_request {
        vec![me]
    } else {
        Vec::new()
    };
    Ok(Opened {
        direct,
        resync,
        accepted_request,
    })
}

/// `me`'s conversations, newest first. Those waiting on `me` (requests) aren't mine yet.
pub async fn list(pool: &PgPool, me: UserId) -> Result<Vec<DirectDto>, AppError> {
    list_where(pool, me, None).await
}

async fn list_where(
    pool: &PgPool,
    me: UserId,
    only: Option<ChannelId>,
) -> Result<Vec<DirectDto>, AppError> {
    type Row = (Uuid, i64, i64, bool, Option<time::OffsetDateTime>);
    let chans: Vec<Row> = sqlx::query_as(
        "SELECT c.id, c.last_seq, coalesce(rs.seq, 0), m.user_id IS NOT NULL, m.until \
         FROM channels c \
         JOIN channel_members cm ON cm.channel_id = c.id AND cm.user_id = $1 \
             AND cm.request IS NULL \
         LEFT JOIN read_states rs ON rs.channel_id = c.id AND rs.user_id = $1 \
         LEFT JOIN channel_mutes m ON m.channel_id = c.id AND m.user_id = $1 \
             AND (m.until IS NULL OR m.until > now()) \
         WHERE c.kind = 'direct' AND ($2::uuid IS NULL OR c.id = $2) \
         ORDER BY c.created_at DESC, c.id",
    )
    .bind(me.as_uuid())
    .bind(only.map(|c| c.as_uuid()))
    .fetch_all(pool)
    .await?;
    let ids: Vec<Uuid> = chans.iter().map(|(id, ..)| *id).collect();
    let mut members = members_of(pool, &ids).await?;
    chans
        .into_iter()
        .map(|(id, last_seq, last_read, muted, muted_until)| {
            Ok(DirectDto {
                id: ChannelId::from_uuid(id),
                members: members.remove(&id).unwrap_or_default(),
                latest_seq: Seq::try_from(last_seq).map_err(|e| AppError::Internal(e.into()))?,
                last_read_seq: Seq::try_from(last_read)
                    .map_err(|e| AppError::Internal(e.into()))?,
                muted,
                muted_until,
            })
        })
        .collect()
}

/// Everyone in each of the conversations `ids`, by username: those they wait on too, as
/// the others see them.
pub(crate) async fn members_of(
    pool: &PgPool,
    ids: &[Uuid],
) -> Result<HashMap<Uuid, Vec<UserDto>>, AppError> {
    let rows: Vec<(Uuid, Uuid, String, String, Option<Uuid>, bool)> = sqlx::query_as(
        "SELECT cm.channel_id, u.id, u.username, u.display_name, u.avatar_id, u.kind = 'bot' \
         FROM channel_members cm \
         JOIN users u ON u.id = cm.user_id WHERE cm.channel_id = ANY($1) \
         ORDER BY lower(u.username)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;
    let mut members: HashMap<Uuid, Vec<UserDto>> = HashMap::new();
    for (channel, id, username, display_name, avatar, bot) in rows {
        members
            .entry(channel)
            .or_default()
            .push(user_dto(id, username, display_name, avatar, bot));
    }
    Ok(members)
}

/// Everyone `me` shares a workspace with, and their friends, by username.
pub async fn people(pool: &PgPool, me: UserId) -> Result<Vec<UserDto>, AppError> {
    let rows: Vec<(Uuid, String, String, Option<Uuid>, bool)> = sqlx::query_as(concat!(
        "SELECT u.id, u.username, u.display_name, u.avatar_id, u.kind = 'bot' \
         FROM users u WHERE u.id <> $1 AND (EXISTS ( \
             SELECT 1 FROM memberships m1 JOIN memberships m2 ON m2.workspace_id = m1.workspace_id \
             WHERE m1.user_id = $1 AND m2.user_id = u.id) OR ",
        crate::friends::friends!("$1", "u.id"),
        ") AND ",
        crate::apps::live::known_to!("u.id", "$1"),
        " ORDER BY lower(u.username)"
    ))
    .bind(me.as_uuid())
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, username, display_name, avatar, bot)| {
            user_dto(id, username, display_name, avatar, bot)
        })
        .collect())
}
