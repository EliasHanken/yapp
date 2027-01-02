//! Deleting your account. Asking needs your password and your username typed, and ends
//! every session at once. The account then waits [`GRACE_DAYS`]; signing in before then
//! cancels it ([`cancel_on_sign_in`]). After that a background job empties it in one
//! transaction: the `users` row stays as a tombstone named "Deleted account", so the
//! messages, reactions and audit rows that point at it still read sensibly, but
//! everything personal goes, it leaves every workspace, and its username is held for
//! [`HOLD_USERNAME_DAYS`] so nobody can pose as the person who left. With "delete my
//! messages", the job then deletes their messages, [`MESSAGES_PER_ROUND`] at a time, the
//! normal way (others see tombstones), and forgets the deletion when none are left. If the
//! box they ticked said that their comments in docs go too, those go the same way, a page at a
//! time ([`docs::comments::take_out_departed`]).

use std::time::Duration;

use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{ChannelId, DocId, InstallationId, MessageId, UserId, WorkspaceId};
use yapp_protocol::gateway::ServerFrame;

use crate::app::AppState;
use crate::apps::panels::Whose;
use crate::docs;
use crate::error::AppError;
use crate::messaging;
use crate::profiles::user_dto;

/// Days between asking and the account being emptied.
pub const GRACE_DAYS: i32 = 7;

/// Days a deleted account's username can't be taken by anyone else.
pub const HOLD_USERNAME_DAYS: i32 = 90;

/// What a deleted account is called wherever it still shows.
pub const DELETED_NAME: &str = "Deleted account";

/// How often waiting deletions are looked for, by default.
pub const EVERY: Duration = Duration::from_secs(60);

/// A deleted account's messages deleted per round, when it asked for that.
const MESSAGES_PER_ROUND: i64 = 500;

/// Pages their comments are taken from per round.
const PAGES_PER_ROUND: i64 = 100;

/// Accounts emptied per round; the rest wait for the next.
const ACCOUNTS_PER_ROUND: i64 = 20;

/// Hold the instance admins' rows until `tx` ends, so that two admins can't both leave. **Before
/// the account of whoever leaves**, or two at once would each hold their own and wait for the
/// other's. And apart from [`blocked`]: what that reads has to be from after the wait. Whoever
/// stores something that names an admin doesn't wait for it: an agent's change holds its
/// owner's row like that, and may need the row of whoever leaves next.
async fn hold_admins(tx: &mut PgConnection) -> Result<(), AppError> {
    sqlx::query(
        "SELECT 1 FROM users WHERE instance_admin AND deleted_at IS NULL \
         ORDER BY id FOR NO KEY UPDATE",
    )
    .execute(tx)
    .await?;
    Ok(())
}

/// Why `user` can't ask for deletion yet, in words for them; `None` if they can. Checked
/// in `tx`, which [holds the instance admins' rows](hold_admins).
async fn blocked(tx: &mut PgConnection, user: UserId) -> Result<Option<&'static str>, AppError> {
    let owns: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM memberships WHERE user_id = $1 AND role = 'owner')",
    )
    .bind(user.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    if owns {
        return Ok(Some(
            "you own a workspace: delete it first, or ask to have it handed over",
        ));
    }
    // Their agents go with them.
    let develops: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM apps WHERE developer_id = $1 AND NOT agent)",
    )
    .bind(user.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    if develops {
        return Ok(Some("you registered apps: delete them first"));
    }
    let admins: Vec<(Uuid, bool)> = sqlx::query_as(
        "SELECT u.id, d.user_id IS NOT NULL FROM users u \
         LEFT JOIN account_deletions d ON d.user_id = u.id \
         WHERE u.instance_admin AND u.deleted_at IS NULL",
    )
    .fetch_all(&mut *tx)
    .await?;
    let is_admin = admins.iter().any(|(id, _)| *id == user.as_uuid());
    let others_staying = admins
        .iter()
        .any(|(id, leaving)| *id != user.as_uuid() && !leaving);
    if is_admin && !others_staying {
        return Ok(Some(
            "you're this server's only admin: make someone else an admin first",
        ));
    }
    Ok(None)
}

/// `user` asks for their account to be deleted, with `password` and their username
/// `typed`. Every one of their sessions ends (the ids returned, for the hub to close);
/// the account is emptied at the time returned unless they sign in before then.
pub async fn request(
    pool: &PgPool,
    user: UserId,
    password: &str,
    typed: &str,
    delete_messages: bool,
    delete_comments: bool,
) -> Result<(OffsetDateTime, Vec<Uuid>), AppError> {
    if delete_comments && !delete_messages {
        return Err(AppError::InvalidRequest(
            "comments are only deleted along with the messages".into(),
        ));
    }
    let checked = super::check_password(pool, user, password).await?;
    let mut tx = pool.begin().await?;
    // Asked for before: whoever empties the account ([`purge`]) holds that, and then takes the
    // account. So that first here too.
    sqlx::query("SELECT 1 FROM account_deletions WHERE user_id = $1 FOR UPDATE")
        .bind(user.as_uuid())
        .execute(&mut *tx)
        .await?;
    hold_admins(&mut tx).await?;
    checked.lock(&mut tx).await?;
    let username: String = sqlx::query_scalar("SELECT username FROM users WHERE id = $1")
        .bind(user.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
    if !typed.trim().eq_ignore_ascii_case(&username) {
        return Err(AppError::InvalidRequest(
            "type your username to confirm".into(),
        ));
    }
    if let Some(why) = blocked(&mut tx, user).await? {
        return Err(AppError::InvalidRequest(why.into()));
    }
    // Asking again starts the wait again, with the latest choice about messages and comments.
    let delete_at: OffsetDateTime = sqlx::query_scalar(
        "INSERT INTO account_deletions (user_id, delete_messages, delete_comments) \
         VALUES ($1, $2, $3) \
         ON CONFLICT (user_id) DO UPDATE SET requested_at = now(), \
             delete_messages = EXCLUDED.delete_messages, \
             delete_comments = EXCLUDED.delete_comments \
         RETURNING requested_at + make_interval(days => $4)",
    )
    .bind(user.as_uuid())
    .bind(delete_messages)
    .bind(delete_comments)
    .bind(GRACE_DAYS)
    .fetch_one(&mut *tx)
    .await?;
    let ended: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE sessions SET revoked_at = now() \
         WHERE user_id = $1 AND revoked_at IS NULL RETURNING id",
    )
    .bind(user.as_uuid())
    .fetch_all(&mut *tx)
    .await?;
    crate::ai_tokens::revoke_all_of(&mut tx, user).await?;
    crate::apps::agents::unlink_all_of(&mut tx, user).await?;
    tx.commit().await?;
    tracing::info!(%user, delete_messages, delete_comments, "account deletion asked for");
    Ok((delete_at, ended))
}

/// `user` just signed in: a deletion waiting out its grace period is cancelled. Says
/// whether there was one.
pub async fn cancel_on_sign_in(pool: &PgPool, user: UserId) -> Result<bool, AppError> {
    let cancelled =
        sqlx::query("DELETE FROM account_deletions WHERE user_id = $1 AND purged_at IS NULL")
            .bind(user.as_uuid())
            .execute(pool)
            .await?
            .rows_affected();
    if cancelled > 0 {
        tracing::info!(%user, "account deletion cancelled by signing in");
    }
    Ok(cancelled > 0)
}

/// May `username` (lower case) be taken by a new account: not held for a deleted one?
pub(crate) async fn username_held(
    conn: &mut PgConnection,
    username: &str,
) -> Result<bool, AppError> {
    if is_tombstone_name(username) {
        return Ok(true);
    }
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM held_usernames \
         WHERE username_lower = lower($1) AND held_until > now())",
    )
    .bind(username)
    .fetch_one(&mut *conn)
    .await?)
}

/// Empty waiting accounts and delete departed authors' messages and comments until shutdown.
pub fn spawn_job(state: AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(state.config.account_every);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = state.shutdown.cancelled() => return,
            }
            if let Err(e) = round(&state).await {
                tracing::warn!(error = %e, "deleting accounts failed");
            }
        }
    });
}

/// One round: every account due is emptied, then messages and comments are deleted for those
/// that asked.
pub async fn round(state: &AppState) -> Result<(), AppError> {
    let due: Vec<Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM account_deletions WHERE purged_at IS NULL \
         AND requested_at <= now() - make_interval(days => $1) \
         ORDER BY requested_at LIMIT $2",
    )
    .bind(GRACE_DAYS)
    .bind(ACCOUNTS_PER_ROUND)
    .fetch_all(&state.pool)
    .await?;
    for user in due {
        // One failing doesn't hold up the rest; it's tried again next round.
        if let Err(e) = purge(state, UserId::from_uuid(user)).await {
            tracing::warn!(error = %e, %user, "emptying a deleted account failed");
        }
    }
    delete_messages(state).await?;
    delete_comments(state).await?;
    forget_done(&state.pool).await
}

/// What was removed with an account, for after its transaction commits.
struct Purged {
    /// The installations whose bot has no token now.
    bots: Vec<InstallationId>,
    /// Who saw the account, told of its new name.
    sharers: Vec<UserId>,
    /// Stored bytes of its pictures, stickers and unsent uploads.
    objects: Vec<Uuid>,
    /// Its export waiting to be downloaded, if any.
    exports: Vec<Uuid>,
    /// Its friends, and whoever had a friend request to or from it listed: their lists
    /// changed.
    friends: Vec<UserId>,
}

async fn purge(state: &AppState, user: UserId) -> Result<(), AppError> {
    let mut tx = state.pool.begin().await?;
    // Still due, and not cancelled by a sign-in that holds the row.
    let waiting: Option<bool> = sqlx::query_scalar(
        "SELECT delete_messages FROM account_deletions WHERE user_id = $1 \
         AND purged_at IS NULL AND requested_at <= now() - make_interval(days => $2) \
         FOR UPDATE SKIP LOCKED",
    )
    .bind(user.as_uuid())
    .bind(GRACE_DAYS)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(delete_messages) = waiting else {
        return Ok(());
    };
    // Workspaces and their rooms before people, as everywhere.
    crate::rooms::lock_around(&mut tx, user).await?;
    // Asking checked these; only an operator's change since can make them true.
    hold_admins(&mut tx).await?;
    if let Some(why) = blocked(&mut tx, user).await? {
        sqlx::query("DELETE FROM account_deletions WHERE user_id = $1")
            .bind(user.as_uuid())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        tracing::warn!(%user, why, "account deletion cancelled: no longer allowed");
        return Ok(());
    }
    let purged = empty(&mut tx, user).await?;
    if delete_messages {
        sqlx::query("UPDATE account_deletions SET purged_at = now() WHERE user_id = $1")
            .bind(user.as_uuid())
            .execute(&mut *tx)
            .await?;
    } else {
        sqlx::query("DELETE FROM account_deletions WHERE user_id = $1")
            .bind(user.as_uuid())
            .execute(&mut *tx)
            .await?;
    }
    let (username, display_name): (String, String) =
        sqlx::query_as("SELECT username, display_name FROM users WHERE id = $1")
            .bind(user.as_uuid())
            .fetch_one(&mut *tx)
            .await?;
    tx.commit().await?;
    tracing::info!(%user, "account deleted");

    crate::apps::tokens::ended(state, &purged.bots).await;
    for key in &purged.objects {
        if let Err(e) = state.objects.delete(&key.to_string()).await {
            tracing::warn!(error = %e, object = %key, "deleting a deleted account's file failed");
        }
    }
    for export in purged.exports {
        super::export::remove_file(&state.config.exports.dir, export).await;
    }
    let frame = ServerFrame::UserUpdated {
        user: user_dto(user.as_uuid(), username, display_name, None, false),
    };
    for sharer in &purged.sharers {
        state.hub.send_to_user(*sharer, &frame);
    }
    // It's gone from the lists of who is in a workspace, too.
    state.hub.directory_changed_in_turns(purged.sharers);
    crate::friends::changed(state, purged.friends.iter().copied());
    // It left every workspace: anything still held for it (a voice seat) goes. Others
    // only see a new name, so their connections stay.
    state.access_changed(&[user]).await;
    // Nor is it kept out of a channel any more, and the bots whose token it holds with it.
    crate::apps::changed(state, Whose::Keeper(user, None)).await;
    Ok(())
}

/// Everything personal of `user` goes, in `tx`, which [holds the rooms around
/// them](crate::rooms::lock_around); the row stays, renamed and emptied.
async fn empty(tx: &mut PgConnection, user: UserId) -> Result<Purged, AppError> {
    let sharers = crate::presence::sharers(&mut *tx, user).await?.users;
    let id = user.as_uuid();
    let username: String =
        sqlx::query_scalar("SELECT lower(username) FROM users WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    sqlx::query(
        "INSERT INTO held_usernames (username_lower, held_until) \
         VALUES ($1, now() + make_interval(days => $2)) \
         ON CONFLICT (username_lower) DO UPDATE SET held_until = EXCLUDED.held_until",
    )
    .bind(&username)
    .bind(HOLD_USERNAME_DAYS)
    .execute(&mut *tx)
    .await?;

    // Leave every workspace the usual way: its private channels too, and links made.
    let workspaces: Vec<Uuid> =
        sqlx::query_scalar("SELECT workspace_id FROM memberships WHERE user_id = $1")
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
    for ws in workspaces {
        crate::workspaces::remove_in(&mut *tx, user, WorkspaceId::from_uuid(ws), user).await?;
    }

    // Unset first: the users row points at its pictures.
    sqlx::query(
        "UPDATE users SET username = $2, display_name = $3, password_hash = '!', bio = '', \
         avatar_id = NULL, banner_id = NULL, presence = 'invisible', instance_admin = false, \
         status_text = NULL, status_clear_at = NULL, local_time = false, \
         utc_offset_minutes = NULL, colour = NULL, dm_from = 'workspaces', \
         friend_requests_from = 'everyone', direct_connections = NULL, aside_reachable = true, \
         deleted_at = now() \
         WHERE id = $1",
    )
    .bind(id)
    .bind(tombstone_username(user))
    .bind(DELETED_NAME)
    .execute(&mut *tx)
    .await?;
    let mut objects: Vec<Uuid> =
        sqlx::query_scalar("DELETE FROM profile_images WHERE user_id = $1 RETURNING id")
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
    objects.extend(
        sqlx::query_scalar::<_, Uuid>("DELETE FROM stickers WHERE owner_id = $1 RETURNING id")
            .bind(id)
            .fetch_all(&mut *tx)
            .await?,
    );
    objects.extend(
        sqlx::query_scalar::<_, Uuid>(
            "DELETE FROM attachments WHERE uploader_id = $1 AND message_id IS NULL RETURNING id",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await?,
    );
    for table in [
        "DELETE FROM sessions WHERE user_id = $1",
        "DELETE FROM recovery_codes WHERE user_id = $1",
        "DELETE FROM two_factor WHERE user_id = $1",
        "DELETE FROM passkeys WHERE user_id = $1",
        "UPDATE users SET passkey_handle = NULL WHERE id = $1",
        "DELETE FROM access_tokens WHERE user_id = $1",
        "DELETE FROM read_states WHERE user_id = $1",
        "DELETE FROM saved_messages WHERE user_id = $1",
        "DELETE FROM message_reminders WHERE user_id = $1",
        "DELETE FROM doc_mentions WHERE user_id = $1",
        "DELETE FROM doc_names WHERE user_id = $1 OR by_id = $1",
        "DELETE FROM workspace_doc_authors WHERE user_id = $1",
        "UPDATE workspace_doc_pictures SET added_by = NULL WHERE added_by = $1",
        "DELETE FROM inbox_items WHERE user_id = $1",
        "DELETE FROM scheduled_messages WHERE author_id = $1",
        "DELETE FROM channel_mutes WHERE user_id = $1",
        "DELETE FROM thread_follows WHERE user_id = $1",
        "DELETE FROM app_interactions WHERE user_id = $1",
        "DELETE FROM user_blocks WHERE blocker_id = $1 OR blocked_id = $1",
        "DELETE FROM held_messages WHERE author_id = $1",
        "DELETE FROM member_timeouts WHERE user_id = $1",
        "DELETE FROM voice_mutes WHERE user_id = $1",
        "DELETE FROM channel_bans WHERE user_id = $1",
        "DELETE FROM calls_kept WHERE caller_id = $1",
        "DELETE FROM slow_mode_posts WHERE user_id = $1",
        "DELETE FROM app_developer_actions WHERE developer_id = $1",
        // A temporary room goes on for whoever is in it, without their name.
        "UPDATE channels c SET name = 'room' FROM temporary_rooms r \
         WHERE r.channel_id = c.id AND r.made_by = $1",
        "UPDATE temporary_rooms SET made_by = NULL WHERE made_by = $1",
        "UPDATE app_panels SET added_by = NULL WHERE added_by = $1",
        "UPDATE bot_voice_rooms SET allowed_by = NULL WHERE allowed_by = $1",
        "UPDATE agent_tab_channels SET allowed_by = NULL WHERE allowed_by = $1",
    ] {
        sqlx::query(table).bind(id).execute(&mut *tx).await?;
    }
    // The programs that knew them are told to forget them, and not who it was.
    crate::games::players::forget(&mut *tx, user, None).await?;
    let exports = super::export::remove_for(&mut *tx, user).await?;
    let friends = crate::friends::forget(&mut *tx, user).await?;
    // Anyone could make an account with these, whoever made them. Their other links went with their
    // places above.
    sqlx::query(
        "UPDATE invites SET revoked_at = now() WHERE created_by = $1 AND revoked_at IS NULL",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    // Last: whoever stops an app, or writes down that an ask is over, holds the channel, the app
    // and where it's installed before the ask, and some of the above needs those.
    // Only now that the account is emptied, and not as they ask for it: until then they can come back,
    // and others rely on those bots and webhooks. Their bots' open asks end with the tokens.
    let bots = super::end_ways_in(&mut *tx, user).await?.bots;
    sqlx::query("UPDATE app_asks SET answer_says = NULL WHERE answered_by = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    Ok(Purged {
        bots,
        sharers,
        objects,
        exports,
        friends,
    })
}

/// What every deleted account's username starts with, and so what no one else's may:
/// the rest comes from the account's id, which others can see, so a name taken early
/// would block that deletion, and one taken later would pose as someone who left.
pub(crate) const TOMBSTONE_PREFIX: &str = "deleted-";

/// Whether `username` is a deleted account's kind of name, in any case.
pub(crate) fn is_tombstone_name(username: &str) -> bool {
    username
        .get(..TOMBSTONE_PREFIX.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(TOMBSTONE_PREFIX))
}

/// [`TOMBSTONE_PREFIX`] and the last 24 hex digits of the account's id: 32 characters,
/// the most a username has, and unique in practice (the id's random part).
fn tombstone_username(user: UserId) -> String {
    let hex = user.as_uuid().simple().to_string();
    format!("{TOMBSTONE_PREFIX}{}", &hex[hex.len() - 24..])
}

/// Delete a round of messages of accounts emptied with "delete my messages".
async fn delete_messages(state: &AppState) -> Result<(), AppError> {
    let mine: Vec<(Uuid, Uuid, Uuid)> = sqlx::query_as(
        "SELECT m.author_id, m.channel_id, m.id FROM account_deletions d \
         JOIN messages m ON m.author_id = d.user_id \
         WHERE d.purged_at IS NOT NULL AND m.deleted_at IS NULL AND m.call IS NULL \
         ORDER BY m.id LIMIT $1",
    )
    .bind(MESSAGES_PER_ROUND)
    .fetch_all(&state.pool)
    .await?;
    for (author, channel, message) in mine {
        let (author, channel) = (UserId::from_uuid(author), ChannelId::from_uuid(channel));
        // One failing doesn't hold up the rest; it's tried again next round.
        match delete_one(state, author, channel, MessageId::from_uuid(message)).await {
            Ok(deleted) => {
                crate::chat::publish_delete(state, channel, deleted).await;
            }
            Err(e) => {
                tracing::warn!(error = %e, %message, "deleting a deleted account's message failed");
            }
        }
    }
    Ok(())
}

/// Delete the comments on a round of pages of accounts emptied with "delete my messages and
/// comments". What's done has their name no more, so what's left is found again after a stop.
async fn delete_comments(state: &AppState) -> Result<(), AppError> {
    let pages: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT DISTINCT c.author_id, c.doc_id FROM account_deletions d \
         JOIN doc_comments c ON c.author_id = d.user_id \
         WHERE d.purged_at IS NOT NULL AND d.delete_comments \
         ORDER BY c.doc_id, c.author_id LIMIT $1",
    )
    .bind(PAGES_PER_ROUND)
    .fetch_all(&state.pool)
    .await?;
    for (author, doc) in pages {
        let (author, doc) = (UserId::from_uuid(author), DocId::from_uuid(doc));
        // One failing doesn't hold up the rest; it's tried again next round.
        if let Err(e) = docs::comments::take_out_departed(state, author, doc).await {
            tracing::warn!(error = %e, %doc, "deleting a deleted account's comments failed");
        }
    }
    Ok(())
}

/// Forget the deletions with nothing left to delete.
async fn forget_done(pool: &PgPool) -> Result<(), AppError> {
    let done: Vec<Uuid> = sqlx::query_scalar(
        "DELETE FROM account_deletions d WHERE d.purged_at IS NOT NULL AND NOT EXISTS \
         (SELECT 1 FROM messages m WHERE m.author_id = d.user_id \
          AND m.deleted_at IS NULL AND m.call IS NULL) \
         AND NOT (d.delete_comments AND EXISTS \
         (SELECT 1 FROM doc_comments c WHERE c.author_id = d.user_id)) RETURNING user_id",
    )
    .fetch_all(pool)
    .await?;
    for user in done {
        tracing::info!(%user, "all that a deleted account asked for is deleted");
    }
    Ok(())
}

async fn delete_one(
    state: &AppState,
    author: UserId,
    channel: ChannelId,
    message: MessageId,
) -> Result<messaging::Deleted, AppError> {
    let mut tx = state.pool.begin().await?;
    let deleted = messaging::delete_departed_authors_in(&mut tx, author, channel, message).await?;
    tx.commit().await?;
    Ok(deleted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tombstone_username_fits_the_username_rules() {
        let name = tombstone_username(UserId::new());
        assert_eq!(name.len(), 32);
        yapp_domain::Username::parse(&name).unwrap();
        assert!(is_tombstone_name(&name), "and is one no one else may take");
    }

    #[test]
    fn only_names_starting_deleted_dash_are_kept() {
        assert!(is_tombstone_name("DELETED-x"));
        for free in ["deleted", "deletedx", "undeleted-x", "dele", ""] {
            assert!(!is_tombstone_name(free), "{free}");
        }
    }
}
