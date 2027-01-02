//! Moderation (M1 slice 9): workspace bans and the audit log.
//!
//! A ban removes someone and keeps them out, even with a join link, until unbanned. The
//! audit log records what moderators did (removals, bans, role changes, deleting others'
//! messages, join links), readable by the workspace's owner and admins. It never holds
//! message text.

use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{ChannelId, DocId, InstallationId, Level, Power, UserId, WorkspaceId};
use yapp_protocol::http::{AuditAction, AuditEntryDto, BanDto, UserDto};
use yapp_protocol::rooms::A_PRIVATE_ROOM;

use crate::account;
use crate::app::AppState;
use crate::apps::tokens;
use crate::calendar;
use crate::error::AppError;
use crate::invites;
use crate::profiles::{self, user_dto};
use crate::standing::{self, Standing};
use crate::workspaces;

/// Longest ban reason, in characters.
pub const MAX_REASON_CHARS: usize = 200;
/// Most audit entries in a page.
pub const MAX_AUDIT_PAGE: u16 = 100;

pub(crate) fn action_name(action: AuditAction) -> &'static str {
    match action {
        AuditAction::MemberRemoved => "member_removed",
        AuditAction::MemberBanned => "member_banned",
        AuditAction::MemberUnbanned => "member_unbanned",
        AuditAction::RoleChanged => "role_changed",
        AuditAction::MessageDeleted => "message_deleted",
        AuditAction::InviteCreated => "invite_created",
        AuditAction::InviteRevoked => "invite_revoked",
        AuditAction::EmojiAdded => "emoji_added",
        AuditAction::EmojiRemoved => "emoji_removed",
        AuditAction::StickerAdded => "sticker_added",
        AuditAction::StickerRemoved => "sticker_removed",
        AuditAction::AppInstalled => "app_installed",
        AuditAction::AppUpgraded => "app_upgraded",
        AuditAction::AppUpgradeRequested => "app_upgrade_requested",
        AuditAction::AppUpgradeApproved => "app_upgrade_approved",
        AuditAction::AppDisabled => "app_disabled",
        AuditAction::AppEnabled => "app_enabled",
        AuditAction::AppTokenRotated => "app_token_rotated",
        AuditAction::AppTokenEnded => "app_token_ended",
        AuditAction::AppLinked => "app_linked",
        AuditAction::AppUninstalled => "app_uninstalled",
        AuditAction::AppKilled => "app_killed",
        AuditAction::AppUnkilled => "app_unkilled",
        AuditAction::AppPaused => "app_paused",
        AuditAction::AppResumed => "app_resumed",
        AuditAction::ReportResolved => "report_resolved",
        AuditAction::TimedOut => "timed_out",
        AuditAction::TimeoutLifted => "timeout_lifted",
        AuditAction::SlowModeChanged => "slow_mode_changed",
        AuditAction::LockdownStarted => "lockdown_started",
        AuditAction::LockdownLifted => "lockdown_lifted",
        AuditAction::WordFilterChanged => "word_filter_changed",
        AuditAction::MessageHeld => "message_held",
        AuditAction::MessageReleased => "message_released",
        AuditAction::WelcomeChanged => "welcome_changed",
        AuditAction::WebhookCreated => "webhook_created",
        AuditAction::WebhookRegenerated => "webhook_regenerated",
        AuditAction::WebhookDeleted => "webhook_deleted",
        AuditAction::WebhookEnded => "webhook_ended",
        AuditAction::AiToolsEnabled => "ai_tools_enabled",
        AuditAction::AiToolsDisabled => "ai_tools_disabled",
        AuditAction::AiTokenCreated => "ai_token_created",
        AuditAction::AiTokenRevoked => "ai_token_revoked",
        AuditAction::VoiceMoved => "voice_moved",
        AuditAction::VoiceDisconnected => "voice_disconnected",
        AuditAction::VoiceMuted => "voice_muted",
        AuditAction::VoiceUnmuted => "voice_unmuted",
        AuditAction::VoiceSettingsChanged => "voice_settings_changed",
        AuditAction::RoomSettingsChanged => "room_settings_changed",
        AuditAction::RoomEnded => "room_ended",
        AuditAction::EventSettingsChanged => "event_settings_changed",
        AuditAction::EventChanged => "event_changed",
        AuditAction::EventCancelled => "event_cancelled",
        AuditAction::LinkCardsEnabled => "link_cards_enabled",
        AuditAction::LinkCardsDisabled => "link_cards_disabled",
        AuditAction::LinkCardsHidden => "link_cards_hidden",
        AuditAction::ChannelRepositoryChanged => "channel_repository_changed",
        AuditAction::ChannelBanAdded => "channel_ban_added",
        AuditAction::ChannelBanLifted => "channel_ban_lifted",
        AuditAction::SoundAdded => "sound_added",
        AuditAction::SoundRenamed => "sound_renamed",
        AuditAction::SoundRemoved => "sound_removed",
        AuditAction::SoundboardChanged => "soundboard_changed",
        AuditAction::RoleCreated => "role_created",
        AuditAction::RoleEdited => "role_edited",
        AuditAction::RoleDeleted => "role_deleted",
        AuditAction::RoleGiven => "role_given",
        AuditAction::RoleTaken => "role_taken",
        AuditAction::SectionCreated => "section_created",
        AuditAction::SectionRenamed => "section_renamed",
        AuditAction::SectionDeleted => "section_deleted",
        AuditAction::ChannelMoved => "channel_moved",
        AuditAction::LookChanged => "look_changed",
        AuditAction::LookRemoved => "look_removed",
        AuditAction::LookAllowed => "look_allowed",
        AuditAction::WorkspaceRenamed => "workspace_renamed",
        AuditAction::NameRemoved => "name_removed",
        AuditAction::ChannelAccessChanged => "channel_access_changed",
        AuditAction::ChannelClosed => "channel_closed",
        AuditAction::PanelAdded => "panel_added",
        AuditAction::PanelShown => "panel_shown",
        AuditAction::PanelRemoved => "panel_removed",
        AuditAction::PanelLinesOpened => "panel_lines_opened",
        AuditAction::PanelLinesClosed => "panel_lines_closed",
        AuditAction::GamesEnabled => "games_enabled",
        AuditAction::GamesDisabled => "games_disabled",
        AuditAction::DocAdded => "doc_added",
        AuditAction::DocChanged => "doc_changed",
        AuditAction::DocDeleted => "doc_deleted",
        AuditAction::DocMoved => "doc_moved",
        AuditAction::DocAccessChanged => "doc_access_changed",
        AuditAction::DocRestored => "doc_restored",
        AuditAction::AgentAdded => "agent_added",
        AuditAction::AgentLetIn => "agent_let_in",
        AuditAction::AgentTakenOut => "agent_taken_out",
        AuditAction::AgentsStopped => "agents_stopped",
        AuditAction::AgentsTurnedOn => "agents_turned_on",
        AuditAction::DocCommentDeleted => "doc_comment_deleted",
        AuditAction::AppVoiceAllowed => "app_voice_allowed",
        AuditAction::AppVoiceStopped => "app_voice_stopped",
        AuditAction::AskAnswered => "ask_answered",
        AuditAction::Unknown => "unknown",
    }
}

/// Which entries of the audit log to read (beta slice 5a): every filter given must hold.
#[derive(Debug, Clone, Default)]
pub struct AuditFilter {
    pub actor: Option<UserId>,
    /// Any of these; all when empty.
    pub actions: Vec<AuditAction>,
    pub target: Option<UserId>,
    pub since: Option<OffsetDateTime>,
    pub until: Option<OffsetDateTime>,
    /// Older than this entry.
    pub before: Option<i64>,
}

impl AuditFilter {
    /// Read `actions` as comma-separated stored names: `InvalidRequest` for one this
    /// server doesn't record, for a time that can't be told in UTC, and for `since` after
    /// `until`.
    pub fn new(
        actions: Option<&str>,
        since: Option<OffsetDateTime>,
        until: Option<OffsetDateTime>,
    ) -> Result<AuditFilter, AppError> {
        let actions = actions
            .into_iter()
            .flat_map(|a| a.split(','))
            .filter(|a| !a.is_empty())
            .map(|a| match parse_action(a) {
                AuditAction::Unknown => Err(AppError::InvalidRequest(format!(
                    "no audit action is called {a:?}"
                ))),
                known => Ok(known),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let in_utc = |at: Option<OffsetDateTime>, name: &str| match at.map(calendar::in_utc) {
            Some(None) => Err(AppError::InvalidRequest(format!(
                "{name}: a time that can be told in UTC"
            ))),
            told => Ok(told.flatten()),
        };
        let (since, until) = (in_utc(since, "since")?, in_utc(until, "until")?);
        if let (Some(since), Some(until)) = (since, until)
            && since > until
        {
            return Err(AppError::InvalidRequest("since is after until".into()));
        }
        Ok(AuditFilter {
            actions,
            since,
            until,
            ..AuditFilter::default()
        })
    }
}

fn parse_action(stored: &str) -> AuditAction {
    serde_json::from_value(serde_json::Value::String(stored.to_owned()))
        .unwrap_or(AuditAction::Unknown)
}

/// Record a moderator's action, in the transaction that made it.
pub(crate) async fn record(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    actor: UserId,
    action: AuditAction,
    target: Option<UserId>,
    detail: &str,
) -> Result<(), AppError> {
    insert(db, workspace, Some(actor), action, target, detail, &[]).await
}

/// [`record`] something done in `channel`: only those who may read the channel, or
/// manage channels, see it in the log ([`audit_log`]; who was in a voice room, only the
/// former).
pub(crate) async fn record_in_channel(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    actor: UserId,
    action: AuditAction,
    target: Option<UserId>,
    detail: &str,
    channel: ChannelId,
) -> Result<(), AppError> {
    let channels = &[channel];
    insert(db, workspace, Some(actor), action, target, detail, channels).await
}

/// [`record`] `actor` moving `target` between two voice rooms: only those who may read
/// both see it. To anyone else, even that `target` left the one they can read would say
/// that there is another.
pub(crate) async fn record_move(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    actor: UserId,
    target: UserId,
    detail: &str,
    (from, to): (ChannelId, ChannelId),
) -> Result<(), AppError> {
    let moved = AuditAction::VoiceMoved;
    let (actor, target, rooms) = (Some(actor), Some(target), &[from, to]);
    insert(db, workspace, actor, moved, target, detail, rooms).await
}

/// [`record`] something done to `doc`: only those who see the doc, admins and the owner see it in
/// the log ([`audit_log`]).
pub(crate) async fn record_doc(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    actor: UserId,
    action: AuditAction,
    detail: &str,
    doc: DocId,
) -> Result<(), AppError> {
    insert_doc(db, workspace, actor, action, None, detail, doc).await
}

/// [`record_doc`] `actor` deleting a comment that `author` wrote on `doc`, which is called
/// `title`. No author: their account was deleted.
pub(crate) async fn record_doc_comment_deleted(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    actor: UserId,
    author: Option<UserId>,
    title: &str,
    doc: DocId,
) -> Result<(), AppError> {
    let action = AuditAction::DocCommentDeleted;
    insert_doc(db, workspace, actor, action, author, title, doc).await
}

async fn insert_doc(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    actor: UserId,
    action: AuditAction,
    target: Option<UserId>,
    detail: &str,
    doc: DocId,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO audit_log (workspace_id, actor_id, action, target_user_id, detail, doc_id) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(workspace.as_uuid())
    .bind(actor.as_uuid())
    .bind(action_name(action))
    .bind(target.map(|user| user.as_uuid()))
    .bind(detail)
    .bind(doc.as_uuid())
    .execute(db)
    .await?;
    Ok(())
}

/// What an entry calls `channel`: `#name`, or that it's a private room, whose name is for
/// those in it.
pub(crate) async fn name_in_log(
    db: &mut PgConnection,
    channel: ChannelId,
) -> Result<String, AppError> {
    let (name, private_room): (String, bool) =
        sqlx::query_as("SELECT name, is_room AND kind <> 'public' FROM channels WHERE id = $1")
            .bind(channel.as_uuid())
            .fetch_one(db)
            .await?;
    Ok(match private_room {
        true => A_PRIVATE_ROOM.to_owned(),
        false => format!("#{name}"),
    })
}

/// Record something no one in the workspace did, such as an app's developer uploading a
/// version (they may not be a member): the entry has no actor.
pub(crate) async fn record_without_actor(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    action: AuditAction,
    target: Option<UserId>,
    detail: &str,
) -> Result<(), AppError> {
    insert(db, workspace, None, action, target, detail, &[]).await
}

/// `channels`: where it was done, if somewhere; both rooms for a move.
async fn insert(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    actor: Option<UserId>,
    action: AuditAction,
    target: Option<UserId>,
    detail: &str,
    channels: &[ChannelId],
) -> Result<(), AppError> {
    let channel = |i: usize| channels.get(i).map(|c| c.as_uuid());
    sqlx::query(
        "INSERT INTO audit_log (workspace_id, actor_id, action, target_user_id, detail, \
         channel_id, to_channel_id) VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(workspace.as_uuid())
    .bind(actor.map(|a| a.as_uuid()))
    .bind(action_name(action))
    .bind(target.map(|t| t.as_uuid()))
    .bind(detail)
    .bind(channel(0))
    .bind(channel(1))
    .execute(db)
    .await?;
    Ok(())
}

/// Has `user` written in any of `workspace`'s channels (they may since have left)?
async fn wrote_in(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    user: UserId,
) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM messages m JOIN channels c ON c.id = m.channel_id \
         WHERE c.workspace_id = $1 AND m.author_id = $2)",
    )
    .bind(workspace.as_uuid())
    .bind(user.as_uuid())
    .fetch_one(db)
    .await?)
}

pub(crate) enum BanLock {
    /// Joining: read the bans, and hold off any ban until this transaction ends.
    Check,
    /// Banning: wait out joins in progress, and hold off new ones.
    Change,
}

/// Serialize bans with joins in one workspace, so a join that checked for a ban can't
/// commit after a ban that removed nobody (the person wasn't in yet). Joins only wait on
/// bans, not on each other.
pub(crate) async fn lock_bans(
    db: &mut PgConnection,
    workspace: WorkspaceId,
    how: BanLock,
) -> Result<(), AppError> {
    let sql = match how {
        BanLock::Check => "SELECT 1 FROM workspaces WHERE id = $1 FOR SHARE",
        BanLock::Change => "SELECT 1 FROM workspaces WHERE id = $1 FOR NO KEY UPDATE",
    };
    sqlx::query(sql)
        .bind(workspace.as_uuid())
        .execute(db)
        .await?;
    Ok(())
}

/// Is `user` banned from `workspace`?
pub(crate) async fn is_banned(
    db: &mut PgConnection,
    workspace: Uuid,
    user: UserId,
) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM workspace_bans WHERE workspace_id = $1 AND user_id = $2)",
    )
    .bind(workspace)
    .bind(user.as_uuid())
    .fetch_one(db)
    .await?)
}

/// Ban `target` from `workspace`: remove them if they're in it, and keep them out. The
/// owner may ban anyone else, an admin only members (and people not in it). What they made that
/// works there without signing in ends: bots' tokens, codes and webhooks' addresses. The bots and
/// webhooks stay, and lifting the ban brings nothing back. The caller calls [`banned`].
pub(crate) async fn ban(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    target: UserId,
    reason: &str,
) -> Result<Banned, AppError> {
    let mut tx = pool.begin().await?;
    let changed = ban_in(&mut tx, actor, workspace, target, reason).await?;
    tx.commit().await?;
    Ok(changed)
}

/// Who was banned, and what the others are to hear of ([`banned`]).
#[derive(Debug)]
pub(crate) struct Banned {
    user: UserId,
    /// The installations whose bot has no token now.
    bots: Vec<InstallationId>,
}

/// A ban from `workspace` is committed: what they and their bots have open there ends before this
/// returns, and the others see them gone.
pub(crate) async fn banned(state: &AppState, workspace: WorkspaceId, who: &Banned) {
    state.access_changed(&[who.user]).await;
    tokens::ended(state, &who.bots).await;
    // Bots whose token they had once, which has ended already.
    crate::apps::speaking::changed(state).await;
    state.members_changed(workspace);
}

/// [`ban`] in the caller's transaction `tx`, which commits it.
pub(crate) async fn ban_in(
    tx: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    target: UserId,
    reason: &str,
) -> Result<Banned, AppError> {
    let reason = reason.trim();
    if reason.chars().count() > MAX_REASON_CHARS {
        return Err(AppError::InvalidRequest(format!(
            "a reason is at most {MAX_REASON_CHARS} characters"
        )));
    }
    lock_bans(&mut *tx, workspace, BanLock::Change).await?;
    let actor_standing = Standing::of(&mut *tx, actor, workspace).await?;
    if target == actor {
        return Err(AppError::InvalidRequest("you can't ban yourself".into()));
    }
    let target_level = standing::level_of(&mut *tx, target, workspace).await?;
    actor_standing.may_on(Power::BanMember, target_level)?;
    // Only people the moderator could know exist (a ban mustn't tell whether an id is
    // taken): someone they share a space with, or who has written here before.
    if !profiles::can_see(&mut *tx, actor, target).await?
        && !wrote_in(&mut *tx, workspace, target).await?
    {
        return Err(AppError::NotFound);
    }
    if crate::apps::is_bot(&mut *tx, target).await? {
        return Err(AppError::UninstallApp);
    }
    account::hold_for_ban(&mut *tx, target, actor).await?;
    workspaces::remove_in(&mut *tx, actor, workspace, target).await?;
    let bots = account::end_ways_in_to(&mut *tx, target, workspace, actor).await?;
    sqlx::query(
        "INSERT INTO workspace_bans (workspace_id, user_id, banned_by, reason) \
         VALUES ($1, $2, $3, $4) ON CONFLICT (workspace_id, user_id) \
         DO UPDATE SET banned_by = $3, reason = $4, created_at = now()",
    )
    .bind(workspace.as_uuid())
    .bind(target.as_uuid())
    .bind(actor.as_uuid())
    .bind(reason)
    .execute(&mut *tx)
    .await?;
    record(
        &mut *tx,
        workspace,
        actor,
        AuditAction::MemberBanned,
        Some(target),
        reason,
    )
    .await?;
    Ok(Banned { user: target, bots })
}

/// Lift a ban. Owner and admins: a moderator's ban stays until one of them lifts it.
pub async fn unban(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    target: UserId,
) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    standing::ensure_may(&mut tx, actor, workspace, Power::LiftBan).await?;
    let lifted = sqlx::query("DELETE FROM workspace_bans WHERE workspace_id = $1 AND user_id = $2")
        .bind(workspace.as_uuid())
        .bind(target.as_uuid())
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if lifted == 0 {
        return Err(AppError::NotFound);
    }
    record(
        &mut tx,
        workspace,
        actor,
        AuditAction::MemberUnbanned,
        Some(target),
        "",
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Who is banned from `workspace`, newest first. Owner, admins and moderators.
pub async fn bans(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
) -> Result<Vec<BanDto>, AppError> {
    let mut conn = pool.acquire().await?;
    standing::ensure_may_view(&mut conn, actor, workspace, Power::BanMember).await?;
    type Row = (
        Uuid,
        String,
        String,
        Option<Uuid>,
        bool,
        Option<Uuid>,
        Option<String>,
        Option<String>,
        Option<Uuid>,
        Option<bool>,
        String,
        OffsetDateTime,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT u.id, u.username, u.display_name, u.avatar_id, u.kind = 'bot', \
         m.id, m.username, m.display_name, m.avatar_id, m.kind = 'bot', b.reason, b.created_at \
         FROM workspace_bans b JOIN users u ON u.id = b.user_id \
         LEFT JOIN users m ON m.id = b.banned_by \
         WHERE b.workspace_id = $1 ORDER BY b.created_at DESC",
    )
    .bind(workspace.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, un, dn, av, bot, mid, mun, mdn, mav, mbot, reason, at)| BanDto {
                user: user_dto(id, un, dn, av, bot),
                banned_by: maybe_user(mid, mun, mdn, mav, mbot),
                reason,
                at,
            },
        )
        .collect())
}

/// SQL: the entry `l` is about an invite of the instance's whose maker, in `$maker`, isn't for
/// `$9`, who reads, to know: they'd learn who runs the server. Not if `$9` is them, or runs it
/// too (`$13`). An entry doesn't name its invite, but was written in the same transaction, so
/// it has the time in the invite's `$when`.
macro_rules! untold_maker {
    ($action:literal, $maker:literal, $when:literal) => {
        concat!(
            "(NOT $13 AND l.action = '",
            $action,
            "' AND ",
            $maker,
            " <> $9 AND EXISTS (SELECT 1 FROM invites i WHERE i.workspace_id = l.workspace_id \
               AND i.issued_as = 'instance' AND i.created_by = ",
            $maker,
            " AND i.",
            $when,
            " = l.created_at))"
        )
    };
}

/// `workspace`'s audit log, newest first, the entries `filter` picks. Those who may
/// [read it](Power::ReadAudit). Nobody is told of who runs the server by an invite of theirs,
/// nor by asking for one person's entries.
pub async fn audit_log(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    filter: &AuditFilter,
    limit: u16,
) -> Result<(Vec<AuditEntryDto>, bool), AppError> {
    let limit = i64::from(limit.clamp(1, MAX_AUDIT_PAGE));
    let runs_the_server = invites::is_instance_admin(pool, actor).await?;
    let mut conn = pool.acquire().await?;
    let standing = standing::ensure_may_view(&mut conn, actor, workspace, Power::ReadAudit).await?;
    let docs = crate::docs::access::seen_by(&mut conn, actor, workspace).await?;
    let actions: Vec<&str> = filter.actions.iter().map(|a| action_name(*a)).collect();
    type Row = (
        i64,
        String,
        Option<Uuid>,
        Option<String>,
        Option<String>,
        Option<Uuid>,
        Option<bool>,
        Option<Uuid>,
        Option<String>,
        Option<String>,
        Option<Uuid>,
        Option<bool>,
        String,
        OffsetDateTime,
    );
    let mut rows: Vec<Row> = sqlx::query_as(concat!(
        "SELECT l.id, l.action, a.id, a.username, a.display_name, a.avatar_id, \
         a.kind = 'bot', t.id, t.username, t.display_name, t.avatar_id, t.kind = 'bot', \
         l.detail, l.created_at \
         FROM audit_log l LEFT JOIN users a ON a.id = l.actor_id AND NOT ",
        untold_maker!("invite_created", "l.actor_id", "created_at"),
        " LEFT JOIN users t ON t.id = l.target_user_id AND NOT ",
        untold_maker!("invite_revoked", "l.target_user_id", "revoked_at"),
        " WHERE l.workspace_id = $1 AND ($2::bigint IS NULL OR l.id < $2) \
         AND ($4::uuid IS NULL OR (l.actor_id = $4 AND a.id IS NOT NULL)) \
         AND (cardinality($5::text[]) = 0 OR l.action = ANY($5)) \
         AND ($6::uuid IS NULL OR (l.target_user_id = $6 AND t.id IS NOT NULL)) \
         AND ($7::timestamptz IS NULL OR l.created_at >= $7) \
         AND ($8::timestamptz IS NULL OR l.created_at <= $8) \
         AND (l.action NOT IN ('channel_ban_added', 'channel_ban_lifted') \
           OR l.target_user_id IS DISTINCT FROM $9) \
         AND (($10 AND (l.action NOT IN ('voice_moved', 'voice_disconnected', 'channel_moved', \
               'channel_access_changed', 'channel_closed', 'channel_repository_changed', \
               'app_voice_allowed', 'app_voice_stopped') \
             OR (l.action = 'channel_closed' AND EXISTS (SELECT 1 FROM memberships m \
               WHERE m.workspace_id = l.workspace_id AND m.user_id = $9 \
                 AND m.created_at <= l.created_at))) \
             AND EXISTS (SELECT 1 FROM channels c WHERE c.id = l.channel_id AND ",
        crate::authz::kept_out_predicate!("$9"),
        ") IS NOT TRUE) \
           OR (l.channel_id IS NULL AND l.action NOT IN ('message_deleted', \
             'webhook_created', 'webhook_regenerated', 'webhook_deleted', \
             'webhook_ended') AND ($11 \
             OR l.action NOT IN ('section_created', 'section_renamed', 'section_deleted'))) \
           OR EXISTS (SELECT 1 FROM channels c WHERE c.id = l.channel_id AND ",
        crate::authz::readable_predicate!("$9"),
        ")) AND (l.to_channel_id IS NULL \
           OR EXISTS (SELECT 1 FROM channels c WHERE c.id = l.to_channel_id AND ",
        crate::authz::readable_predicate!("$9"),
        ")) AND ($10 OR l.doc_id IS NULL OR l.doc_id = ANY($12)) \
         ORDER BY l.id DESC LIMIT $3"
    ))
    .bind(workspace.as_uuid())
    .bind(filter.before)
    .bind(limit + 1)
    .bind(filter.actor.map(|a| a.as_uuid()))
    .bind(&actions)
    .bind(filter.target.map(|t| t.as_uuid()))
    .bind(filter.since)
    .bind(filter.until)
    .bind(actor.as_uuid())
    // Admins and the owner see every channel's name here. Others, whatever a role of theirs
    // turns on, see an entry made in a channel only if they can read it; a deleted
    // message's or a webhook's from before entries kept their channel names it only in its
    // text, so it stays hidden. Who was in
    // a voice room is for those who can read it, whatever they manage; a move, for those
    // who can read both. Nobody reads of a channel they're kept out of, nor, then or
    // later, who kept them out or why. Nor of the repository of a channel they can't read.
    // Nor of who sees a channel they can't, but for admins
    // who were here when it closed: they knew it until then, and are told that it did, in the
    // words of that moment.
    .bind(standing.level().is_at_least(Level::Admin))
    // A section can be one the reader isn't shown, for the channels in it: its entries are
    // for those who manage channels, who see all sections, and a channel's move into one,
    // which they may not see happen, for those who can read it.
    .bind(standing.who().may(Power::ManageChannels))
    // Whose title an entry about a doc says is for those who see the doc.
    .bind(docs)
    .bind(runs_the_server)
    .fetch_all(&mut *conn)
    .await?;
    let has_more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    let entries = rows
        .into_iter()
        .map(
            |(id, action, aid, aun, adn, aav, abot, tid, tun, tdn, tav, tbot, detail, at)| {
                AuditEntryDto {
                    id,
                    action: parse_action(&action),
                    actor: maybe_user(aid, aun, adn, aav, abot),
                    target: maybe_user(tid, tun, tdn, tav, tbot),
                    detail,
                    at,
                }
            },
        )
        .collect();
    Ok((entries, has_more))
}

/// A user from a `LEFT JOIN`: none when there was no one to join.
pub(crate) fn maybe_user(
    id: Option<Uuid>,
    username: Option<String>,
    display_name: Option<String>,
    avatar: Option<Uuid>,
    bot: Option<bool>,
) -> Option<UserDto> {
    Some(user_dto(id?, username?, display_name?, avatar, bot?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_actions_round_trip_and_unknown_ones_are_tolerated() {
        for a in [
            AuditAction::MemberRemoved,
            AuditAction::MemberBanned,
            AuditAction::MemberUnbanned,
            AuditAction::RoleChanged,
            AuditAction::MessageDeleted,
            AuditAction::InviteCreated,
            AuditAction::InviteRevoked,
        ] {
            assert_eq!(parse_action(action_name(a)), a);
        }
        assert_eq!(parse_action("something_new"), AuditAction::Unknown);
    }
}
