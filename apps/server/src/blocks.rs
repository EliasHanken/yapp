//! Blocking people (M1 slice 9). A block is the blocker's alone: the person blocked isn't
//! told and can't list it. Between the two, a one-to-one conversation takes no new
//! messages either way, and neither can start a conversation with the other. Shared
//! workspace channels are unaffected (moderators handle those); hiding a blocked
//! person's messages there is up to the blocker's app. Neither sees the other's presence,
//! status sentence or local time ([`presence::watchers`], [`profiles`]), but both still
//! see the other's profile: a block doesn't hide that someone exists.

use std::collections::HashSet;

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::http::UserDto;

use crate::app::AppState;
use crate::error::AppError;
use crate::hub::Blocks;
use crate::presence;
use crate::profiles::{self, user_dto};

/// Block (`on`) or unblock `target`. Both are idempotent. A block hides each one's
/// presence from the other, at once; lifting the last one between them shows it again
/// ([`crate::hub::Hub::block_changed`], which decides under the hub's lock).
///
/// A block also ends a friendship between the two, with their friend requests
/// ([`crate::friends::blocked`]), in the same transaction: no friendship outlives a
/// block. Lifting a block does the same, so a friendship left under it anyway (by
/// hand, or from before) can't come back with it.
pub async fn set(state: &AppState, me: UserId, target: UserId, on: bool) -> Result<(), AppError> {
    if target == me {
        return Err(AppError::InvalidRequest("you can't block yourself".into()));
    }
    let mut tx = state.pool.begin().await?;
    let sql = if on {
        // Only people you could know exist: blocking mustn't tell you whether an id is taken.
        if !profiles::can_see(&mut tx, me, target).await? {
            return Err(AppError::NotFound);
        }
        "INSERT INTO user_blocks (blocker_id, blocked_id) VALUES ($1, $2) ON CONFLICT DO NOTHING"
    } else {
        "DELETE FROM user_blocks WHERE blocker_id = $1 AND blocked_id = $2"
    };
    let changed = sqlx::query(sql)
        .bind(me.as_uuid())
        .bind(target.as_uuid())
        .execute(&mut *tx)
        .await?
        .rows_affected()
        > 0;
    // Whether they saw each other with the friendship still counted: a block between
    // friends who share nothing else hides them, and the hub says so.
    let share = if changed {
        Some(presence::shares(&mut tx, me, target).await?)
    } else {
        None
    };
    // Only a block, or a block really lifted: unblocking someone you never blocked
    // mustn't touch your requests to each other.
    let friends = if on || changed {
        crate::friends::blocked(&mut tx, me, target).await?
    } else {
        crate::friends::Changed::default()
    };
    tx.commit().await?;
    // Only a real change reaches the hub: an id you never blocked stays untouched.
    if let Some(share) = share {
        state.hub.block_changed(me, target, on, share);
        // Their messages left my Activity, or came back.
        crate::inbox::announce(state, &[me]);
    }
    friends.announce(state);
    Ok(())
}

/// The blocks `user` is party to, either way.
pub async fn both_ways(pool: &PgPool, user: UserId) -> Result<Blocks, AppError> {
    let rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT blocker_id, blocked_id FROM user_blocks WHERE blocker_id = $1 OR blocked_id = $1",
    )
    .bind(user.as_uuid())
    .fetch_all(pool)
    .await?;
    let mut blocks = Blocks::default();
    for (blocker, blocked) in rows {
        if blocker == user.as_uuid() {
            blocks.made.insert(UserId::from_uuid(blocked));
        } else {
            blocks.against.insert(UserId::from_uuid(blocker));
        }
    }
    Ok(blocks)
}

/// The people `me` blocked, most recent first.
pub async fn list(pool: &PgPool, me: UserId) -> Result<Vec<UserDto>, AppError> {
    let rows: Vec<(Uuid, String, String, Option<Uuid>, bool)> = sqlx::query_as(
        "SELECT u.id, u.username, u.display_name, u.avatar_id, u.kind = 'bot' FROM user_blocks b \
         JOIN users u ON u.id = b.blocked_id WHERE b.blocker_id = $1 ORDER BY b.created_at DESC",
    )
    .bind(me.as_uuid())
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, un, dn, av, bot)| user_dto(id, un, dn, av, bot))
        .collect())
}

/// Everyone `me` blocked or was blocked by: [`crate::authz::mcp_unblocked`] as a list.
pub async fn either_way(pool: &PgPool, me: UserId) -> Result<HashSet<UserId>, AppError> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT blocked_id FROM user_blocks WHERE blocker_id = $1 \
         UNION SELECT blocker_id FROM user_blocks WHERE blocked_id = $1",
    )
    .bind(me.as_uuid())
    .fetch_all(pool)
    .await?;
    Ok(ids.into_iter().map(UserId::from_uuid).collect())
}

/// Has `me` blocked, or been blocked by, any of `others`?
pub async fn any_between(
    db: &mut PgConnection,
    me: UserId,
    others: &[Uuid],
) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM user_blocks WHERE \
         (blocker_id = $1 AND blocked_id = ANY($2)) OR (blocked_id = $1 AND blocker_id = ANY($2)))",
    )
    .bind(me.as_uuid())
    .bind(others)
    .fetch_one(db)
    .await?)
}

/// SQL predicate over a `channels c` row: it's a one-to-one conversation between `$u` and
/// someone with a block between them, either way.
macro_rules! blocks_direct_predicate {
    ($u:literal) => {
        concat!(
            "(c.kind = 'direct' ",
            "AND (SELECT count(*) FROM channel_members o WHERE o.channel_id = c.id ",
            "AND o.user_id <> ",
            $u,
            ") = 1 ",
            "AND EXISTS (SELECT 1 FROM channel_members o JOIN user_blocks b ",
            "ON (b.blocker_id = ",
            $u,
            " AND b.blocked_id = o.user_id) ",
            "OR (b.blocked_id = ",
            $u,
            " AND b.blocker_id = o.user_id) ",
            "WHERE o.channel_id = c.id AND o.user_id <> ",
            $u,
            "))"
        )
    };
}
pub(crate) use blocks_direct_predicate;

/// Is `channel` a one-to-one conversation between `author` and someone with a block
/// between them?
pub async fn blocks_direct(
    db: &mut PgConnection,
    author: UserId,
    channel: ChannelId,
) -> Result<bool, AppError> {
    const SQL: &str = concat!(
        "SELECT EXISTS (SELECT 1 FROM channels c WHERE c.id = $1 AND ",
        blocks_direct_predicate!("$2"),
        ")"
    );
    Ok(sqlx::query_scalar(SQL)
        .bind(channel.as_uuid())
        .bind(author.as_uuid())
        .fetch_one(db)
        .await?)
}
