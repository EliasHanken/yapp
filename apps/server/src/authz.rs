//! Server-side authorization. The single source of the "who may see a channel" rule.
//!
//! Rule: for a workspace channel, the user is a member of its workspace, and the channel
//! is public or the user is an explicit member of the (private) channel; and nobody keeps
//! them out of it ([`crate::channel_bans`]), which beats all of that. A direct-message
//! conversation has no workspace: the user must be one of its members, and accepted. A
//! conversation that waits on someone (a message request, DM safety) isn't theirs to read
//! yet: it reaches none of their devices, lists or counts, and they can't act in it. They
//! may read its history to decide ([`can_read_history`]).

use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, DmRequest, Seq, UserId, WorkspaceId};
use yapp_protocol::voice_host::HeldBackBy;

use crate::error::AppError;

/// SQL predicate over a `channels c` row: the user bound at parameter `$u` belongs there,
/// whether or not someone keeps them out: they may know of it, and read it again after.
/// Whoever asks what someone may read now asks [`readable_predicate`].
/// A macro so every query stays a `&'static str` literal (sqlx `SqlSafeStr`).
macro_rules! belongs_predicate {
    ($u:literal) => {
        concat!(
            "((c.kind = 'direct' AND EXISTS (SELECT 1 FROM channel_members cm WHERE cm.channel_id = c.id AND cm.user_id = ", $u, " AND cm.request IS NULL)) ",
            "OR (c.kind <> 'direct' ",
            "AND EXISTS (SELECT 1 FROM memberships m WHERE m.workspace_id = c.workspace_id AND m.user_id = ", $u, ") ",
            "AND (c.kind = 'public' OR EXISTS (SELECT 1 FROM channel_members cm WHERE cm.channel_id = c.id AND cm.user_id = ", $u, "))))"
        )
    };
}
pub(crate) use belongs_predicate;

/// SQL predicate over a `channels c` row: someone keeps the user `$u` out of it now
/// ([`crate::channel_bans`]), or, of a bot, whoever gets what it reads or speaks through it
/// (the `bot_keepers` view: who holds its token, its app's developer).
macro_rules! kept_out_predicate {
    ($u:literal) => {
        concat!(
            "(EXISTS (SELECT 1 FROM channel_bans kb WHERE kb.channel_id = c.id ",
            "AND kb.user_id = ",
            $u,
            " AND (kb.until IS NULL OR kb.until > now())) ",
            "OR EXISTS (SELECT 1 FROM bot_keepers bk JOIN channel_bans kb ",
            "ON kb.user_id = bk.user_id WHERE bk.bot_id = ",
            $u,
            " AND kb.channel_id = c.id AND (kb.until IS NULL OR kb.until > now())))"
        )
    };
}
pub(crate) use kept_out_predicate;

/// SQL predicate over a `channels c` row: the user bound at parameter `$u` may read it.
/// They belong there, and nobody keeps them out ([`kept_out_predicate`]).
///
/// `IS NOT TRUE` rather than `NOT`: Postgres would make that into a join with every
/// message a search finds, where this is asked once a channel (docs/benchmarks/access.md).
macro_rules! readable_predicate {
    ($u:literal) => {
        concat!(
            "(",
            $crate::authz::belongs_predicate!($u),
            " AND ",
            $crate::authz::kept_out_predicate!($u),
            " IS NOT TRUE)"
        )
    };
}
pub(crate) use readable_predicate;

/// SQL query: the `user_id`s of those who may read channel `$channel` now. Everyone who
/// might is asked about with [`readable_predicate`], so a list of readers can't miss a
/// rule. `OFFSET 0` keeps that to a look at the one channel for each, instead of reading
/// the members of every channel there is.
macro_rules! readers {
    ($channel:literal) => {
        concat!(
            "SELECT r.user_id FROM (SELECT wm.user_id FROM memberships wm ",
            "JOIN channels k ON k.workspace_id = wm.workspace_id WHERE k.id = ",
            $channel,
            " UNION SELECT mem.user_id FROM channel_members mem WHERE mem.channel_id = ",
            $channel,
            ") r WHERE EXISTS (SELECT 1 FROM channels c WHERE c.id = ",
            $channel,
            " AND ",
            $crate::authz::readable_predicate!("r.user_id"),
            " OFFSET 0)"
        )
    };
}
pub(crate) use readers;

/// Those who may read `channel` now.
pub(crate) async fn readers_of(
    conn: &mut PgConnection,
    channel: ChannelId,
) -> Result<Vec<UserId>, sqlx::Error> {
    let readers: Vec<uuid::Uuid> = sqlx::query_scalar(readers!("$1"))
        .bind(channel.as_uuid())
        .fetch_all(conn)
        .await?;
    Ok(readers.into_iter().map(UserId::from_uuid).collect())
}

/// What a personal AI token reaches (ADR-0020 §4): [`readable_predicate`] for the token's
/// person `$u`, narrowed, never widened, to channels of the token's workspace `$w`
/// (which leaves out every conversation: they have no workspace, 0006's CHECK), public
/// ones always and private ones only when `$private` is true and the person is an
/// accepted member (`request IS NULL`, so a later use of requests outside conversations
/// can't widen it). Every MCP tool's SQL holds it, search's included.
macro_rules! mcp_reach {
    ($u:literal, $w:literal, $private:literal) => {
        concat!(
            "(",
            $crate::authz::readable_predicate!($u),
            " AND c.workspace_id = ",
            $w,
            " AND (c.kind = 'public' OR (",
            $private,
            " AND c.kind = 'private' ",
            "AND EXISTS (SELECT 1 FROM channel_members cm WHERE cm.channel_id = c.id ",
            "AND cm.user_id = ",
            $u,
            " AND cm.request IS NULL))))"
        )
    };
}
pub(crate) use mcp_reach;

/// No block between `$u` and `$author`, either way (ADR-0020 §4): an AI token's answers
/// leave out the words of anyone its person blocked or was blocked by, though the app
/// still shows them folded. Search's SQL holds it; [`crate::blocks::either_way`] is the
/// same rule as a list, for history and threads.
macro_rules! mcp_unblocked {
    ($u:literal, $author:literal) => {
        concat!(
            "NOT EXISTS (SELECT 1 FROM user_blocks b WHERE (b.blocker_id = ",
            $u,
            " AND b.blocked_id = ",
            $author,
            ") OR (b.blocked_id = ",
            $u,
            " AND b.blocker_id = ",
            $author,
            "))"
        )
    };
}
pub(crate) use mcp_unblocked;

/// May `user` read `channel`? False for nonexistent channels too.
pub async fn can_read(
    conn: &mut PgConnection,
    user: UserId,
    channel: ChannelId,
) -> Result<bool, sqlx::Error> {
    const SQL: &str = concat!(
        "SELECT EXISTS (SELECT 1 FROM channels c WHERE c.id = $1 AND ",
        readable_predicate!("$2"),
        ")"
    );
    sqlx::query_scalar(SQL)
        .bind(channel.as_uuid())
        .bind(user.as_uuid())
        .fetch_one(conn)
        .await
}

/// Where `channel` waits on `user`, if it's a conversation that does (a message request
/// pending or ignored); `None` for an accepted member and for anyone else.
pub async fn request_of(
    conn: &mut PgConnection,
    user: UserId,
    channel: ChannelId,
) -> Result<Option<DmRequest>, sqlx::Error> {
    let request: Option<String> = sqlx::query_scalar(
        "SELECT request FROM channel_members WHERE channel_id = $1 AND user_id = $2 \
         AND request IS NOT NULL",
    )
    .bind(channel.as_uuid())
    .bind(user.as_uuid())
    .fetch_optional(conn)
    .await?;
    // An unknown spelling can't be stored (a CHECK); reading it as ignored fails closed.
    Ok(request.map(|r| DmRequest::parse(&r).unwrap_or(DmRequest::Ignored)))
}

/// May `user` read `channel`'s messages? Its readers may, and so may someone it waits on
/// as a pending request: they read it to decide whether to accept.
pub async fn can_read_history(
    conn: &mut PgConnection,
    user: UserId,
    channel: ChannelId,
) -> Result<bool, sqlx::Error> {
    Ok(can_read(conn, user, channel).await?
        || request_of(conn, user, channel).await? == Some(DmRequest::Pending))
}

/// Does `user` read every channel of `workspace` that `other` reads, and belong wherever
/// `other` does? What must hold for `user` to be handed something that reads as `other`
/// does, such as a bot's token: it will read again where `other` is kept out now.
pub async fn reads_all_that(
    conn: &mut PgConnection,
    user: UserId,
    other: UserId,
    workspace: WorkspaceId,
) -> Result<bool, sqlx::Error> {
    const SQL: &str = concat!(
        "SELECT NOT EXISTS (SELECT 1 FROM channels c WHERE c.workspace_id = $3 AND ((",
        readable_predicate!("$2"),
        " AND NOT ",
        readable_predicate!("$1"),
        ") OR (",
        belongs_predicate!("$2"),
        " AND NOT ",
        belongs_predicate!("$1"),
        ")))"
    );
    sqlx::query_scalar(SQL)
        .bind(user.as_uuid())
        .bind(other.as_uuid())
        .bind(workspace.as_uuid())
        .fetch_one(conn)
        .await
}

/// The refusal for `user` acting in `channel`, where they may not: `Forbidden` for
/// someone it waits on (they know it's there, and must accept first), else `NotFound`,
/// which says nothing of what exists.
pub async fn refusal(conn: &mut PgConnection, user: UserId, channel: ChannelId) -> AppError {
    match request_of(conn, user, channel).await {
        Ok(Some(_)) => AppError::Forbidden,
        Ok(None) => AppError::NotFound,
        Err(e) => e.into(),
    }
}

/// May `user` post in `channel`? Identical to read access in M0.
pub async fn can_post(
    conn: &mut PgConnection,
    user: UserId,
    channel: ChannelId,
) -> Result<bool, sqlx::Error> {
    can_read(conn, user, channel).await
}

/// What someone may send into a voice room (M2b). Each right is its own hook, so a
/// workspace or a role can restrict one later without touching the others or the
/// protocol.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MediaRights {
    /// Be in the room at all, listening.
    pub join: bool,
    /// Be heard: send their microphone, and the sound of what they share.
    pub speak: bool,
    /// Share a window or a screen; its sound too if they may `speak`.
    pub share_screen: bool,
    /// Send their camera (`camera.v1`).
    pub camera: bool,
    /// Share a terminal (`terminal.v1`).
    pub share_terminal: bool,
    /// Watch a terminal shared there.
    pub watch_terminal: bool,
    /// What holds them back from sending anything at all, if something does.
    pub held_back: Option<HeldBack>,
    /// Muted for everyone until then (`voice.host.v1`): `speak` is off.
    pub muted_until: Option<OffsetDateTime>,
}

/// Why someone who may be in a room may only listen ([`crate::peace::Gate`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeldBack {
    TimedOut(OffsetDateTime),
    Lockdown,
    Rules,
}

impl MediaRights {
    /// Nothing held back.
    pub const ALL: MediaRights = MediaRights {
        join: true,
        speak: true,
        share_screen: true,
        camera: true,
        share_terminal: true,
        watch_terminal: true,
        held_back: None,
        muted_until: None,
    };

    /// When these change by themselves next: a time-out or a mute ends.
    pub fn until(&self) -> Option<OffsetDateTime> {
        let timed_out = match self.held_back {
            Some(HeldBack::TimedOut(until)) => Some(until),
            _ => None,
        };
        timed_out.into_iter().chain(self.muted_until).min()
    }

    /// Why they may send less than usual, and until when if known: what holds back the
    /// most comes first.
    pub fn reason(&self) -> Option<(HeldBackBy, Option<OffsetDateTime>)> {
        match (self.held_back, self.muted_until) {
            (Some(HeldBack::TimedOut(until)), _) => Some((HeldBackBy::TimeOut, Some(until))),
            (Some(HeldBack::Lockdown), _) => Some((HeldBackBy::Lockdown, None)),
            (Some(HeldBack::Rules), _) => Some((HeldBackBy::Rules, None)),
            (None, Some(until)) => Some((HeldBackBy::Mute, Some(until))),
            (None, None) => None,
        }
    }
}

/// What `user` may do in `channel`'s voice room. Joining needs read access and, in a
/// one-to-one conversation, no block either way (as for posting there). For now anyone
/// who may join may speak, share and turn their camera on: the founder's decision for
/// M2b, kept for camera.
pub async fn media_rights(
    conn: &mut PgConnection,
    user: UserId,
    channel: ChannelId,
) -> Result<MediaRights, AppError> {
    let rights = media_rights_of_each(conn, &[(user, channel)]).await?;
    rights.into_iter().next().ok_or(AppError::NotFound)
}

/// [`media_rights`] for each of `who`, in their order: as many queries for a whole
/// server's calls as for one person.
pub async fn media_rights_of_each(
    conn: &mut PgConnection,
    who: &[(UserId, ChannelId)],
) -> Result<Vec<MediaRights>, AppError> {
    const MAY_JOIN: &str = concat!(
        "SELECT c.id IS NOT NULL AND ",
        readable_predicate!("s.user_id"),
        " AND NOT ",
        crate::blocks::blocks_direct_predicate!("s.user_id"),
        " FROM unnest($1::uuid[], $2::uuid[]) WITH ORDINALITY AS s(user_id, channel_id, n) ",
        "LEFT JOIN channels c ON c.id = s.channel_id ORDER BY s.n"
    );
    let (users, channels): (Vec<_>, Vec<_>) =
        (who.iter().map(|(u, c)| (u.as_uuid(), c.as_uuid()))).unzip();
    let may_join: Vec<Option<bool>> = sqlx::query_scalar(MAY_JOIN)
        .bind(users)
        .bind(channels)
        .fetch_all(&mut *conn)
        .await?;
    // The gate is read here, so an answer that didn't come isn't taken for "they may not".
    let gates = crate::peace::Gate::of_each(&mut *conn, who).await?;
    let mutes = crate::voice::mutes::muted_until_each(conn, who).await?;
    let each = may_join.into_iter().zip(gates).zip(mutes);
    Ok(each
        .map(|((join, gate), muted_until)| match join {
            Some(true) => MediaRights::of(&gate, muted_until),
            _ => MediaRights::default(),
        })
        .collect())
}

impl MediaRights {
    /// For someone who may join, held back by `gate` (timed out, say, they may listen,
    /// not be heard or seen; beta slice 5b) or muted for everyone.
    fn of(gate: &crate::peace::Gate, muted_until: Option<OffsetDateTime>) -> MediaRights {
        let held_back = match gate.may_act() {
            Ok(()) => None,
            Err(AppError::TimedOut(until)) => Some(HeldBack::TimedOut(until)),
            Err(AppError::RulesNotAccepted) => Some(HeldBack::Rules),
            Err(_) => Some(HeldBack::Lockdown),
        };
        let may_act = held_back.is_none();
        MediaRights {
            join: true,
            speak: may_act && muted_until.is_none(),
            share_screen: may_act,
            camera: may_act,
            share_terminal: may_act,
            // Stricter than a shared screen, which anyone in the room may watch.
            watch_terminal: may_act,
            held_back,
            muted_until,
        }
    }
}

/// Every channel `user` may read, with its latest sequence number.
pub async fn readable_channels(
    pool: &PgPool,
    user: UserId,
) -> Result<Vec<(ChannelId, Seq)>, sqlx::Error> {
    const SQL: &str = concat!(
        "SELECT c.id, c.last_seq FROM channels c WHERE ",
        readable_predicate!("$1")
    );
    let rows: Vec<(uuid::Uuid, i64)> = sqlx::query_as(SQL)
        .bind(user.as_uuid())
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|(id, seq)| {
            (
                ChannelId::from_uuid(id),
                Seq::try_from(seq).unwrap_or(Seq::ZERO),
            )
        })
        .collect())
}
