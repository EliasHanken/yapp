//! Temporary voice rooms (docs/plans/2026-12-22-temporary-rooms.md): a voice channel any
//! member may make, one at a time, which ends with everything in it once nobody has been
//! in it for a while ([`ending`]).
//!
//! A room is a channel with a row in `temporary_rooms`: who reads it, joins it and writes
//! in it is a channel's business ([`crate::authz`], [`crate::voice`]). What's here is who
//! may make one ([`start`]) and what its maker may do with it.

mod ending;
pub mod http;

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use yapp_domain::{
    ChannelId, ChannelKind, ChannelMedium, ChannelName, Power, RoomMakers, UserId, WorkspaceId,
    room_name,
};
use yapp_protocol::http::{AuditAction, ChannelDto};
use yapp_protocol::rooms::{EMPTY_FOR_MINUTES, MAX_MAX_OPEN, RoomDto, RoomSettingsDto};

use crate::app::AppState;
use crate::authz;
use crate::blocks;
use crate::channel_settings;
use crate::error::AppError;
use crate::moderation;
use crate::peace;
use crate::standing::{self, Standing};
use crate::word_filter;
use crate::workspaces::{self, NewChannel};

pub use ending::{DEFAULT_EMPTY_FOR, LOOK_EVERY, spawn_keeper};

/// What a new room's topic says: every app shows a channel's topic, older ones too, so
/// nobody writes there without having been told.
fn topic() -> String {
    format!(
        "A room for now. {EMPTY_FOR_MINUTES} minutes after everyone has left it, it ends and \
         its messages are deleted."
    )
}

/// A room as its maker and moderators act on it.
struct Room {
    workspace: WorkspaceId,
    made_by: Option<UserId>,
    name: String,
    public: bool,
}

/// The room `channel`, if it is one `actor` can read; `NotFound` otherwise.
async fn find(
    conn: &mut PgConnection,
    actor: UserId,
    channel: ChannelId,
) -> Result<Room, AppError> {
    if !authz::can_read(conn, actor, channel).await? {
        return Err(AppError::NotFound);
    }
    let found: Option<(Uuid, Option<Uuid>, String, bool)> = sqlx::query_as(
        "SELECT r.workspace_id, r.made_by, c.name, c.kind = 'public' \
         FROM temporary_rooms r JOIN channels c ON c.id = r.channel_id WHERE r.channel_id = $1",
    )
    .bind(channel.as_uuid())
    .fetch_optional(conn)
    .await?;
    let (workspace, made_by, name, public) = found.ok_or(AppError::NotFound)?;
    Ok(Room {
        workspace: WorkspaceId::from_uuid(workspace),
        made_by: made_by.map(UserId::from_uuid),
        name,
        public,
    })
}

/// `actor` may change `room` now: it's theirs, or their role has `power`.
async fn ensure_runs(
    conn: &mut PgConnection,
    actor: UserId,
    room: &Room,
    power: Power,
) -> Result<(), AppError> {
    if room.made_by == Some(actor) {
        return Standing::of(conn, actor, room.workspace).await?.may_act();
    }
    standing::ensure_may(conn, actor, room.workspace, power).await?;
    Ok(())
}

/// A room to join: made just now, with who can see it to tell them, or the maker's own
/// from before.
pub(crate) struct Started {
    pub channel: ChannelDto,
    pub told: Vec<UserId>,
}

/// Make a room in `workspace` as its member `me`, if the workspace lets them; the one
/// they have open there already, if they do.
pub(crate) async fn start(
    pool: &PgPool,
    me: UserId,
    workspace: WorkspaceId,
    private: bool,
) -> Result<Started, AppError> {
    let kind = match private {
        true => ChannelKind::Private,
        false => ChannelKind::Public,
    };
    let mut tx = pool.begin().await?;
    let standing = Standing::of(&mut tx, me, workspace).await?;
    standing.may_act()?;
    // Serialize rooms per workspace, so the limits hold under concurrency.
    let settings = settings_of(&mut tx, workspace, true).await?;
    if let Some(channel) = open_already(&mut tx, me, workspace, kind).await? {
        return Ok(Started {
            channel,
            told: Vec::new(),
        });
    }
    if !settings.who.include(standing.who()) {
        return Err(AppError::Forbidden);
    }
    let open: i64 =
        sqlx::query_scalar("SELECT count(*) FROM temporary_rooms WHERE workspace_id = $1")
            .bind(workspace.as_uuid())
            .fetch_one(&mut *tx)
            .await?;
    if open >= i64::from(settings.max_open) {
        return Err(AppError::Conflict(
            "this workspace has as many rooms open as it may: wait until one ends",
        ));
    }
    let started = open_room(&mut tx, me, workspace, kind).await?;
    // The gate answers for someone in a channel, so it's asked about this one before
    // anything is kept: lockdowns and rules not agreed to hold here as they do for posts.
    peace::ensure_may_act(&mut tx, me, started.channel.id).await?;
    tx.commit().await?;
    Ok(started)
}

/// The room `maker` has open in `workspace`, if any: `Conflict` when it isn't of `kind`,
/// since nobody should end up in an open room having asked for a private one.
async fn open_already(
    tx: &mut PgConnection,
    maker: UserId,
    workspace: WorkspaceId,
    kind: ChannelKind,
) -> Result<Option<ChannelDto>, AppError> {
    let id: Option<Uuid> = sqlx::query_scalar(
        "SELECT channel_id FROM temporary_rooms WHERE workspace_id = $1 AND made_by = $2",
    )
    .bind(workspace.as_uuid())
    .bind(maker.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(id) = id.map(ChannelId::from_uuid) else {
        return Ok(None);
    };
    let row: Option<(String, String, String, i64, i32)> = sqlx::query_as(
        "SELECT name, kind, topic, last_seq, slow_mode_s FROM channels WHERE id = $1",
    )
    .bind(id.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    // It ended since the line before.
    let Some((name, stored, topic, last_seq, slow)) = row else {
        return Ok(None);
    };
    // They may have left it, or been taken out, while others stayed.
    if !authz::can_read(tx, maker, id).await? {
        return Err(AppError::Conflict(
            "you left the private room you made, and it's still open: wait until it ends",
        ));
    }
    if stored != kind.as_str() {
        return Err(AppError::Conflict(
            "you have a room open here already: end it first",
        ));
    }
    Ok(Some(ChannelDto {
        id,
        workspace_id: workspace,
        name,
        kind,
        medium: ChannelMedium::Voice,
        latest_seq: yapp_domain::Seq::try_from(last_seq)
            .map_err(|e| AppError::Internal(e.into()))?,
        last_read_seq: yapp_domain::Seq::ZERO,
        topic,
        muted: false,
        muted_until: None,
        slow_mode_s: u32::try_from(slow).unwrap_or(0),
        room: Some(RoomDto {
            made_by: Some(maker),
        }),
        access: Default::default(),
        repository: None,
    }))
}

/// Make a room in `workspace` for `maker`, named after them, in the caller's transaction.
/// The caller has decided that they may: a bot's right to will be its own, asked before
/// this.
async fn open_room(
    tx: &mut PgConnection,
    maker: UserId,
    workspace: WorkspaceId,
    kind: ChannelKind,
) -> Result<Started, AppError> {
    let display_name: String = sqlx::query_scalar("SELECT display_name FROM users WHERE id = $1")
        .bind(maker.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
    // A name the word filter blocks isn't a reason to refuse: the room goes without it.
    let theirs = named_after(&display_name)?;
    let texts = [display_name.as_str(), &words(&theirs)];
    let name = match word_filter::screen_name(tx, maker, workspace, &texts).await {
        Ok(()) => theirs,
        Err(AppError::Filtered(_)) => named_after("")?,
        Err(e) => return Err(e),
    };
    let new = NewChannel {
        name: &name,
        kind,
        medium: ChannelMedium::Voice,
        is_room: true,
    };
    let (mut channel, told) = workspaces::insert_channel(tx, maker, workspace, new).await?;
    sqlx::query(
        "INSERT INTO temporary_rooms (channel_id, workspace_id, made_by) VALUES ($1, $2, $3)",
    )
    .bind(channel.id.as_uuid())
    .bind(workspace.as_uuid())
    .bind(maker.as_uuid())
    .execute(&mut *tx)
    .await?;
    channel.topic = topic();
    sqlx::query("UPDATE channels SET topic = $2 WHERE id = $1")
        .bind(channel.id.as_uuid())
        .bind(&channel.topic)
        .execute(&mut *tx)
        .await?;
    channel.room = Some(RoomDto {
        made_by: Some(maker),
    });
    Ok(Started { channel, told })
}

/// What `owner`'s room is called; '' for nobody's.
fn named_after(owner: &str) -> Result<ChannelName, AppError> {
    room_name(owner).ok_or_else(|| AppError::Internal(anyhow::anyhow!("no name for a room")))
}

/// The words of `name`, as the word filter reads them.
fn words(name: &ChannelName) -> String {
    name.as_str().replace(['-', '_'], " ")
}

/// Rename the room `channel` as `actor`: its maker, or someone who manages channels.
/// Returns who can see it, to tell them.
pub(crate) async fn rename(
    pool: &PgPool,
    actor: UserId,
    channel: ChannelId,
    name: &ChannelName,
) -> Result<Vec<UserId>, AppError> {
    let mut tx = pool.begin().await?;
    let room = find(&mut tx, actor, channel).await?;
    ensure_runs(&mut tx, actor, &room, Power::ManageChannels).await?;
    // A name is something everyone reads, so it stops when posting does.
    peace::ensure_may_act(&mut tx, actor, channel).await?;
    word_filter::screen_name(&mut tx, actor, room.workspace, &[&words(name)]).await?;
    channel_settings::set_name(&mut tx, channel, name).await?;
    let can_see = authz::readers_of(&mut tx, channel).await?;
    tx.commit().await?;
    Ok(can_see)
}

/// Whether `channel` is a temporary room.
pub(crate) async fn is_room(conn: &mut PgConnection, channel: ChannelId) -> Result<bool, AppError> {
    Ok(
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM temporary_rooms WHERE channel_id = $1)")
            .bind(channel.as_uuid())
            .fetch_one(conn)
            .await?,
    )
}

/// Whether `channel` is a room `user` made.
pub(crate) async fn is_theirs(
    conn: &mut PgConnection,
    user: UserId,
    channel: ChannelId,
) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM temporary_rooms WHERE channel_id = $1 AND made_by = $2)",
    )
    .bind(channel.as_uuid())
    .bind(user.as_uuid())
    .fetch_one(conn)
    .await?)
}

/// `actor` may add `target` to the private `channel`: always, unless it's a room and
/// there's a block, either way, between `target` and `actor` or the room's maker. Anyone
/// makes a room, so adding someone to one mustn't be a way to reach a person who blocked
/// you. `NotFound`, as for someone who isn't in the workspace: not that there's a block.
pub(crate) async fn ensure_may_add(
    conn: &mut PgConnection,
    actor: UserId,
    channel: ChannelId,
    target: UserId,
) -> Result<(), AppError> {
    let maker: Option<Option<Uuid>> =
        sqlx::query_scalar("SELECT made_by FROM temporary_rooms WHERE channel_id = $1")
            .bind(channel.as_uuid())
            .fetch_optional(&mut *conn)
            .await?;
    let Some(maker) = maker else {
        return Ok(());
    };
    let hosts: Vec<Uuid> = maker.into_iter().chain([actor.as_uuid()]).collect();
    match blocks::any_between(conn, target, &hosts).await? {
        true => Err(AppError::NotFound),
        false => Ok(()),
    }
}

/// Count `actor` moving `target` in or out of the private `channel` against the limits.
/// Leaving a channel makes a person's apps connect again, and anyone may make a room, so
/// there one may do it to the same person only a few times. `NotFound` before anything
/// that depends on the channel: someone taken out isn't told that it's still open.
pub(crate) async fn limit_moving(
    state: &AppState,
    actor: UserId,
    channel: ChannelId,
    target: UserId,
) -> Result<(), AppError> {
    state.limit_change(actor)?;
    let mut conn = state.pool.acquire().await?;
    if !authz::can_read(&mut conn, actor, channel).await? {
        return Err(AppError::NotFound);
    }
    if target == actor || !is_room(&mut conn, channel).await? {
        return Ok(());
    }
    let pair = format!("{actor}:{target}");
    (state.room_people_limiter.check(&pair)).map_err(|r| AppError::RateLimited {
        retry_after_s: r.0,
        limit: None,
    })
}

/// Hold every room open in `user`'s workspaces until the transaction ends, for a change
/// that takes them out of all of them: after those workspaces and before anything in a
/// room, as [`crate::db::lock_channel`] does for one.
pub(crate) async fn lock_around(conn: &mut PgConnection, user: UserId) -> Result<(), AppError> {
    for sql in [
        "SELECT 1 FROM workspaces w JOIN memberships m ON m.workspace_id = w.id \
         WHERE m.user_id = $1 ORDER BY w.id FOR KEY SHARE OF w",
        "SELECT 1 FROM channels c JOIN temporary_rooms r ON r.channel_id = c.id \
         JOIN memberships m ON m.workspace_id = r.workspace_id \
         WHERE m.user_id = $1 ORDER BY c.id FOR UPDATE OF c",
    ] {
        sqlx::query(sql)
            .bind(user.as_uuid())
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// `workspace`'s choice, holding its row until the transaction ends when `lock`.
async fn settings_of(
    conn: &mut PgConnection,
    workspace: WorkspaceId,
    lock: bool,
) -> Result<RoomSettingsDto, AppError> {
    let sql = match lock {
        true => {
            "SELECT room_makers, max_open_rooms FROM workspaces WHERE id = $1 FOR NO KEY UPDATE"
        }
        false => "SELECT room_makers, max_open_rooms FROM workspaces WHERE id = $1",
    };
    let (who, max_open): (String, i32) = sqlx::query_as(sql)
        .bind(workspace.as_uuid())
        .fetch_one(conn)
        .await?;
    Ok(RoomSettingsDto {
        // An unknown spelling can't be stored (a CHECK); reading it as off fails closed.
        who: RoomMakers::parse(&who).unwrap_or(RoomMakers::Nobody),
        max_open: u32::try_from(max_open).unwrap_or(0),
    })
}

/// `workspace`'s choice, for those who manage its settings.
pub(crate) async fn settings(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
) -> Result<RoomSettingsDto, AppError> {
    let mut conn = pool.acquire().await?;
    standing::ensure_may_view(&mut conn, actor, workspace, Power::ManageSettings).await?;
    settings_of(&mut conn, workspace, false).await
}

/// Set `workspace`'s choice as `actor`, who manages its settings; a change is audited.
/// Rooms open already go on until they empty. Returns its members when it changed, to
/// tell them.
pub(crate) async fn set_settings(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    new: RoomSettingsDto,
) -> Result<Vec<UserId>, AppError> {
    if !(1..=MAX_MAX_OPEN).contains(&new.max_open) {
        return Err(AppError::InvalidRequest(format!(
            "between 1 and {MAX_MAX_OPEN} rooms may be open at once"
        )));
    }
    let mut tx = pool.begin().await?;
    standing::ensure_may(&mut tx, actor, workspace, Power::ManageSettings).await?;
    if settings_of(&mut tx, workspace, true).await? == new {
        return Ok(Vec::new());
    }
    sqlx::query("UPDATE workspaces SET room_makers = $2, max_open_rooms = $3 WHERE id = $1")
        .bind(workspace.as_uuid())
        .bind(new.who.as_str())
        .bind(i32::try_from(new.max_open).unwrap_or(i32::MAX))
        .execute(&mut *tx)
        .await?;
    let detail = format!("{}, at most {} open", new.who.as_str(), new.max_open);
    let action = AuditAction::RoomSettingsChanged;
    moderation::record(&mut tx, workspace, actor, action, None, &detail).await?;
    let members = workspaces::member_ids(&mut tx, workspace).await?;
    tx.commit().await?;
    Ok(members)
}
