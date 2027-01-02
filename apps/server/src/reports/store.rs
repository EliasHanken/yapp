//! Reports in the database: making one (with its snapshot), reading a queue, closing a
//! group, and forgetting snapshots 90 days after they close.

use std::collections::HashMap;

use sqlx::types::Json;
use sqlx::{FromRow, PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{ChannelId, Level, MessageId, Power, ReportId, UserId, WorkspaceId};
use yapp_protocol::asks::{AskCard, AskCardDto};
use yapp_protocol::http::AuditAction;
use yapp_protocol::interactions::ComponentDto;
use yapp_protocol::reports::{
    MAX_REPORT_NOTE_CHARS, MAX_REPORTS_PAGE, ReportEntryDto, ReportGroupDto, ReportReason,
    ReportRequest, ReportSnapshotDto, ReportStatus, ResolveAction, SeenLookDto, SnapshotFileDto,
};

use crate::apps::components;
use crate::authz;
use crate::db;
use crate::error::AppError;
use crate::looks;
use crate::moderation::{self, BanLock, maybe_user};
use crate::standing::{self, Standing};
use crate::workspaces::role_of;

/// How long a snapshot is kept once its report closes.
pub const KEEP_CLOSED: time::Duration = time::Duration::days(90);

/// Whose queue a report is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Queue {
    Workspace(WorkspaceId),
    /// The server's admins.
    Instance,
}

impl Queue {
    fn workspace(self) -> Option<Uuid> {
        match self {
            Queue::Workspace(ws) => Some(ws.as_uuid()),
            Queue::Instance => None,
        }
    }
}

/// File `req` as `reporter`'s report. Returns the queue it went into if it's new, or
/// `None` for a duplicate of one still open, which records nothing.
pub async fn file(
    pool: &PgPool,
    reporter: UserId,
    req: &ReportRequest,
) -> Result<Option<Queue>, AppError> {
    let note = req.note.trim();
    if note.chars().count() > MAX_REPORT_NOTE_CHARS {
        return Err(AppError::InvalidRequest(format!(
            "a note is at most {MAX_REPORT_NOTE_CHARS} characters"
        )));
    }
    let mut tx = pool.begin().await?;
    let id = ReportId::new();
    let filed = match (&req.message, &req.user, &req.friend_request, &req.look) {
        (Some(m), None, None, None) => {
            let found = reported_message(&mut tx, reporter, m.channel_id, m.message_id).await?;
            if found.author == reporter.as_uuid() {
                return Err(AppError::InvalidRequest(
                    "you can't report your own message".into(),
                ));
            }
            // A direct conversation has no moderators: its reports go to the server's.
            let queue = match found.workspace {
                Some(ws) if !req.to_instance => Queue::Workspace(WorkspaceId::from_uuid(ws)),
                _ => Queue::Instance,
            };
            let queue = above_everyone(&mut tx, queue, UserId::from_uuid(found.author)).await?;
            let inserted = insert(
                &mut tx,
                id,
                queue,
                reporter,
                m.message_id.as_uuid(),
                Some(found.author),
                Some(m.channel_id),
                Some(m.message_id),
                req.reason,
                note,
            )
            .await?;
            if inserted {
                snapshot(&mut tx, id, m.message_id, &found).await?;
            }
            inserted.then_some(queue)
        }
        (None, Some(u), None, None) => {
            if u.user_id == reporter {
                return Err(AppError::InvalidRequest("you can't report yourself".into()));
            }
            // Only someone you share the workspace with: otherwise it isn't there.
            if role_of(&mut tx, reporter, u.workspace_id).await?.is_none()
                || role_of(&mut tx, u.user_id, u.workspace_id).await?.is_none()
            {
                return Err(AppError::NotFound);
            }
            let queue = if req.to_instance {
                Queue::Instance
            } else {
                Queue::Workspace(u.workspace_id)
            };
            let queue = above_everyone(&mut tx, queue, u.user_id).await?;
            let inserted = insert(
                &mut tx,
                id,
                queue,
                reporter,
                u.user_id.as_uuid(),
                Some(u.user_id.as_uuid()),
                None,
                None,
                req.reason,
                note,
            )
            .await?;
            inserted.then_some(queue)
        }
        (None, None, Some(f), None) => {
            // Only a request waiting on you, and reporting it declines it. There may be
            // no workspace in common, so it goes to the server's admins.
            let sent_at = crate::friends::decline_in(&mut tx, reporter, f.user_id).await?;
            let queue = Queue::Instance;
            let inserted = insert(
                &mut tx,
                id,
                queue,
                reporter,
                f.user_id.as_uuid(),
                Some(f.user_id.as_uuid()),
                None,
                None,
                req.reason,
                note,
            )
            .await?;
            if inserted {
                sqlx::query("UPDATE reports SET friend_request_sent_at = $2 WHERE id = $1")
                    .bind(id.as_uuid())
                    .bind(sent_at)
                    .execute(&mut *tx)
                    .await?;
            }
            inserted.then_some(queue)
        }
        (None, None, None, Some(l)) => {
            // Whoever runs the workspace may have chosen it, so it goes past them.
            let queue = Queue::Instance;
            if role_of(&mut tx, reporter, l.workspace_id).await?.is_none() {
                return Err(AppError::NotFound);
            }
            // It keeps looking so until the report has kept it.
            moderation::lock_bans(&mut tx, l.workspace_id, BanLock::Check).await?;
            let subject = l.workspace_id.as_uuid();
            let inserted = insert(
                &mut tx, id, queue, reporter, subject, None, None, None, req.reason, note,
            )
            .await?;
            if inserted {
                sqlx::query("UPDATE reports SET look_of = $2 WHERE id = $1")
                    .bind(id.as_uuid())
                    .bind(subject)
                    .execute(&mut *tx)
                    .await?;
            }
            // Reported again: what it looks like by now is kept too.
            looks::reported::note_down(&mut tx, reporter, l.workspace_id).await?;
            inserted.then_some(queue)
        }
        _ => {
            return Err(AppError::InvalidRequest(
                "report a message, a person, a friend request or a look: one of them".into(),
            ));
        }
    };
    tx.commit().await?;
    Ok(filed)
}

/// `queue`, unless it is a workspace's and `target` owns it: nobody there outranks
/// them, so the server's admins get it instead.
async fn above_everyone(
    db: &mut PgConnection,
    queue: Queue,
    target: UserId,
) -> Result<Queue, AppError> {
    Ok(match queue {
        Queue::Workspace(ws) if standing::level_of(db, target, ws).await? == Some(Level::Owner) => {
            Queue::Instance
        }
        queue => queue,
    })
}

#[derive(FromRow)]
struct Reported {
    author: Uuid,
    body: String,
    components: Option<Json<Vec<ComponentDto>>>,
    /// What its event is about; the text above names it.
    about: Option<String>,
    /// What it asks a yes for, of which the text says nothing.
    ask: Option<Json<AskCard>>,
    sent_at: OffsetDateTime,
    workspace: Option<Uuid>,
}

impl Reported {
    fn components(&self) -> &[ComponentDto] {
        self.components.as_ref().map_or(&[], |c| &c.0)
    }

    /// Everything it said: its text, and under it the words on its card, what its event is
    /// about, or what it asks a yes for.
    fn words(&self) -> String {
        let card = components::card_words(self.components());
        let ask = (self.ask.as_ref()).and_then(|ask| ask.0.known().map(AskCardDto::words));
        [Some(self.body.clone()), card, self.about.clone(), ask]
            .into_iter()
            .flatten()
            .enumerate()
            .filter(|(i, words)| *i == 0 || !words.is_empty())
            .map(|(_, words)| words)
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

/// The message `reporter` reports, if they can read it and it's still there: `NotFound`
/// otherwise, never `Forbidden`, so a report can't tell what exists.
async fn reported_message(
    db: &mut PgConnection,
    reporter: UserId,
    channel: ChannelId,
    message: MessageId,
) -> Result<Reported, AppError> {
    // Someone a conversation waits on reads it to decide, and may report what they read.
    if !authz::can_read_history(db, reporter, channel).await? {
        return Err(AppError::NotFound);
    }
    sqlx::query_as(
        "SELECT m.author_id AS author, m.body, m.components, m.created_at AS sent_at, \
         c.workspace_id AS workspace, \
         (SELECT e.text FROM channel_events e WHERE e.message_id = m.id) AS about, \
         (SELECT k.card FROM app_asks k WHERE k.message_id = m.id) AS ask \
         FROM messages m JOIN channels c ON c.id = m.channel_id \
         WHERE m.id = $1 AND m.channel_id = $2 AND m.deleted_at IS NULL",
    )
    .bind(message.as_uuid())
    .bind(channel.as_uuid())
    .fetch_optional(db)
    .await?
    .ok_or(AppError::NotFound)
}

/// `subject` is what it's about, for grouping: the message, the person or the workspace.
#[allow(clippy::too_many_arguments)]
async fn insert(
    db: &mut PgConnection,
    id: ReportId,
    queue: Queue,
    reporter: UserId,
    subject: Uuid,
    target: Option<Uuid>,
    channel: Option<ChannelId>,
    message: Option<MessageId>,
    reason: ReportReason,
    note: &str,
) -> Result<bool, AppError> {
    let done = sqlx::query(
        "INSERT INTO reports (id, workspace_id, reporter_id, target_user_id, channel_id, \
         message_id, reason, note, subject) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
         ON CONFLICT DO NOTHING",
    )
    .bind(id.as_uuid())
    .bind(queue.workspace())
    .bind(reporter.as_uuid())
    .bind(target)
    .bind(channel.map(|c| c.as_uuid()))
    .bind(message.map(|m| m.as_uuid()))
    .bind(reason.as_str())
    .bind(note)
    .bind(subject)
    .execute(db)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Keep what `message` says now, the ids its card names, and its files' names and sizes
/// (never their bytes).
async fn snapshot(
    db: &mut PgConnection,
    report: ReportId,
    message: MessageId,
    found: &Reported,
) -> Result<(), AppError> {
    let named = components::card_names(found.components());
    sqlx::query(
        "INSERT INTO report_snapshots \
         (report_id, author_id, body, attachments, sent_at, people, channels) \
         SELECT $1, $2, $3, coalesce(jsonb_agg(jsonb_build_object('name', a.name, \
         'size', a.size) ORDER BY a.position) FILTER (WHERE a.id IS NOT NULL), '[]'), $5, $6, $7 \
         FROM (SELECT 1) one LEFT JOIN attachments a ON a.message_id = $4",
    )
    .bind(report.as_uuid())
    .bind(found.author)
    .bind(found.words())
    .bind(message.as_uuid())
    .bind(found.sent_at)
    .bind((named.people.iter().map(|id| id.as_uuid())).collect::<Vec<_>>())
    .bind((named.channels.iter().map(|id| id.as_uuid())).collect::<Vec<_>>())
    .execute(db)
    .await?;
    Ok(())
}

/// Someone working a queue, and so which of its reports they see.
#[derive(Debug, Clone, Copy)]
pub struct Worker {
    pub user: UserId,
    /// An admin or the owner: they also see a message report from a channel no
    /// moderator can read.
    pub above_staff: bool,
}

/// Whether report `r`'s target is someone moderators outrank: a member, or no longer
/// in the workspace (or their account is gone).
macro_rules! about_a_member {
    () => {
        concat!(
            "NOT EXISTS (SELECT 1 FROM memberships tm WHERE tm.workspace_id = r.workspace_id ",
            "AND tm.user_id = r.target_user_id AND ",
            $crate::standing::is_staff!("tm"),
            ")"
        )
    };
}

/// Whether report `r` is shown to the worker bound at `$v`, an admin or the owner if the
/// boolean bound at `$s` holds. The server's own queue shows everything to its admins.
/// In a workspace:
/// - never a report about the worker themselves;
/// - to moderators only reports about members (whom they outrank); the rest go to the
///   admins and the owner;
/// - a report about a message only to those who can read its channel, or, when no
///   moderator is shown it, to the admins and the owner, except one kept out of it.
///   That's looked for only in a private channel: a public one is read by whoever works
///   the queue.
macro_rules! shown_to {
    ($v:literal, $s:literal) => {
        concat!(
            "(r.workspace_id IS NULL OR (r.target_user_id IS DISTINCT FROM ",
            $v,
            " AND (",
            $s,
            "::boolean OR ",
            about_a_member!(),
            ") AND (r.message_id IS NULL ",
            "OR EXISTS (SELECT 1 FROM channels c WHERE c.id = r.channel_id AND ",
            crate::authz::readable_predicate!($v),
            ") OR (",
            $s,
            "::boolean AND NOT (",
            about_a_member!(),
            " AND EXISTS (SELECT 1 FROM channels c ",
            "JOIN memberships mo ON mo.workspace_id = c.workspace_id ",
            "WHERE c.id = r.channel_id AND c.kind = 'private' AND ",
            $crate::standing::holds!("mo", "'handle_reports'"),
            " AND mo.role NOT IN ('owner', 'admin') AND ",
            crate::authz::readable_predicate!("mo.user_id"),
            ")) AND EXISTS (SELECT 1 FROM channels c WHERE c.id = r.channel_id AND ",
            crate::authz::kept_out_predicate!($v),
            ") IS NOT TRUE))))"
        )
    };
}

/// `actor` working `queue`, if they may: anyone else is told it isn't there.
pub async fn ensure_works(
    db: &mut PgConnection,
    actor: UserId,
    queue: Queue,
) -> Result<Worker, AppError> {
    match queue {
        Queue::Workspace(ws) => {
            let standing = standing::ensure_may_view(db, actor, ws, Power::WorkReports).await?;
            Ok(worker(actor, standing.level()))
        }
        Queue::Instance => {
            let admin: Option<bool> =
                sqlx::query_scalar("SELECT instance_admin FROM users WHERE id = $1")
                    .bind(actor.as_uuid())
                    .fetch_optional(db)
                    .await?;
            if admin == Some(true) {
                Ok(Worker {
                    user: actor,
                    above_staff: true,
                })
            } else {
                Err(AppError::Forbidden)
            }
        }
    }
}

#[derive(FromRow)]
struct EntryRow {
    id: Uuid,
    subject: Uuid,
    message_id: Option<Uuid>,
    channel_id: Option<Uuid>,
    target_id: Option<Uuid>,
    target_username: Option<String>,
    target_display_name: Option<String>,
    target_avatar: Option<Uuid>,
    target_bot: Option<bool>,
    reporter_id: Option<Uuid>,
    reporter_username: Option<String>,
    reporter_display_name: Option<String>,
    reporter_avatar: Option<Uuid>,
    reporter_bot: Option<bool>,
    reason: String,
    note: String,
    status: String,
    created_at: OffsetDateTime,
    friend_request_sent_at: Option<OffsetDateTime>,
    look_of: Option<Uuid>,
}

#[derive(FromRow)]
struct SnapshotRow {
    message_id: Uuid,
    author_id: Option<Uuid>,
    author_username: Option<String>,
    author_display_name: Option<String>,
    author_avatar: Option<Uuid>,
    author_bot: Option<bool>,
    body: String,
    attachments: sqlx::types::Json<Vec<SnapshotFileDto>>,
    people: Vec<Uuid>,
    channels: Vec<Uuid>,
    sent_at: OffsetDateTime,
    deleted_since: bool,
}

/// A page of `queue`: its open groups, or its closed ones, newest first; given `before`
/// (the newest report of the last group shown), those whose newest report is older. `actor` must [work it](ensure_works).
pub async fn queue(
    pool: &PgPool,
    actor: UserId,
    queue: Queue,
    open: bool,
    before: Option<ReportId>,
) -> Result<Vec<ReportGroupDto>, AppError> {
    let mut conn = pool.acquire().await?;
    let worker = ensure_works(&mut conn, actor, queue).await?;
    let rows: Vec<EntryRow> = sqlx::query_as(concat!(
        "WITH g AS ( \
           SELECT r.subject, max(r.created_at) AS latest FROM reports r \
           WHERE r.workspace_id IS NOT DISTINCT FROM $1 AND (r.status = 'open') = $2 AND ",
        shown_to!("$5", "$6"),
        " GROUP BY r.subject \
           HAVING $3::uuid IS NULL \
             OR max(created_at) < (SELECT created_at FROM reports WHERE id = $3) \
           ORDER BY latest DESC LIMIT $4) \
         SELECT r.id, r.subject, r.message_id, r.channel_id, \
           t.id AS target_id, t.username AS target_username, \
           t.display_name AS target_display_name, t.avatar_id AS target_avatar, \
           t.kind = 'bot' AS target_bot, \
           u.id AS reporter_id, u.username AS reporter_username, \
           u.display_name AS reporter_display_name, u.avatar_id AS reporter_avatar, \
           u.kind = 'bot' AS reporter_bot, \
           r.reason, r.note, r.status, r.created_at, r.friend_request_sent_at, \
           r.look_of \
         FROM reports r JOIN g ON r.subject = g.subject \
         LEFT JOIN users t ON t.id = r.target_user_id \
         LEFT JOIN users u ON u.id = r.reporter_id \
         WHERE r.workspace_id IS NOT DISTINCT FROM $1 AND (r.status = 'open') = $2 \
         ORDER BY g.latest DESC, r.created_at, r.id"
    ))
    .bind(queue.workspace())
    .bind(open)
    .bind(before.map(|b| b.as_uuid()))
    .bind(MAX_REPORTS_PAGE as i64)
    .bind(worker.user.as_uuid())
    .bind(worker.above_staff)
    .fetch_all(&mut *conn)
    .await?;
    let messages: Vec<Uuid> = rows.iter().filter_map(|r| r.message_id).collect();
    let snapshots: Vec<SnapshotRow> = sqlx::query_as(
        "SELECT DISTINCT ON (r.message_id) r.message_id, s.author_id, \
           a.username AS author_username, a.display_name AS author_display_name, \
           a.avatar_id AS author_avatar, a.kind = 'bot' AS author_bot, \
           s.body, s.attachments, s.people, s.channels, s.sent_at, \
           (m.id IS NULL OR m.deleted_at IS NOT NULL) AS deleted_since \
         FROM report_snapshots s JOIN reports r ON r.id = s.report_id \
         LEFT JOIN users a ON a.id = s.author_id \
         LEFT JOIN messages m ON m.id = r.message_id \
         WHERE r.message_id = ANY($1) AND r.workspace_id IS NOT DISTINCT FROM $2 \
           AND (r.status = 'open') = $3 \
         ORDER BY r.message_id, r.created_at",
    )
    .bind(&messages)
    .bind(queue.workspace())
    .bind(open)
    .fetch_all(&mut *conn)
    .await?;
    let mut snapshots: HashMap<Uuid, ReportSnapshotDto> = snapshots
        .into_iter()
        .map(|s| {
            let dto = ReportSnapshotDto {
                author: s.author_id.and_then(|id| {
                    maybe_user(
                        Some(id),
                        s.author_username,
                        s.author_display_name,
                        s.author_avatar,
                        s.author_bot,
                    )
                }),
                body: s.body,
                files: s.attachments.0,
                people: s.people.into_iter().map(UserId::from_uuid).collect(),
                channels: s.channels.into_iter().map(ChannelId::from_uuid).collect(),
                sent_at: s.sent_at,
                deleted_since: s.deleted_since,
            };
            (s.message_id, dto)
        })
        .collect();
    let about_looks = || rows.iter().filter_map(|r| Some((r.id, r.look_of?)));
    let (reports, workspaces): (Vec<Uuid>, Vec<Uuid>) = about_looks().unzip();
    let looks = looks::reported::now(&mut conn, &workspaces).await?;
    let mut seen = looks::reported::seen(&mut conn, &reports).await?;
    Ok(group(rows, queue, &mut snapshots, &looks, &mut seen))
}

/// Rows already in group order into groups.
fn group(
    rows: Vec<EntryRow>,
    queue: Queue,
    snapshots: &mut HashMap<Uuid, ReportSnapshotDto>,
    looks: &HashMap<Uuid, looks::reported::Now>,
    seen: &mut HashMap<Uuid, Vec<SeenLookDto>>,
) -> Vec<ReportGroupDto> {
    let mut groups: Vec<ReportGroupDto> = Vec::new();
    let mut last_subject = None;
    for r in rows {
        let same = last_subject == Some(r.subject);
        last_subject = Some(r.subject);
        let status = match r.status.as_str() {
            "open" => ReportStatus::Open,
            "actioned" => ReportStatus::Actioned,
            "dismissed" => ReportStatus::Dismissed,
            _ => ReportStatus::Unknown,
        };
        let entry = ReportEntryDto {
            id: ReportId::from_uuid(r.id),
            reporter: maybe_user(
                r.reporter_id,
                r.reporter_username,
                r.reporter_display_name,
                r.reporter_avatar,
                r.reporter_bot,
            ),
            reason: parse_reason(&r.reason),
            note: r.note,
            at: r.created_at,
            friend_request_sent_at: r.friend_request_sent_at,
            seen: seen.remove(&r.id).unwrap_or_default(),
        };
        if !same {
            groups.push(ReportGroupDto {
                workspace_id: match queue {
                    Queue::Workspace(ws) => Some(ws),
                    Queue::Instance => None,
                },
                channel_id: r.channel_id.map(ChannelId::from_uuid),
                message_id: r.message_id.map(MessageId::from_uuid),
                target: maybe_user(
                    r.target_id,
                    r.target_username,
                    r.target_display_name,
                    r.target_avatar,
                    r.target_bot,
                ),
                status,
                reports: Vec::new(),
                snapshot: r.message_id.and_then(|m| snapshots.remove(&m)),
                look: r
                    .look_of
                    .and_then(|ws| Some(looks.get(&ws)?.dto(ws, &entry.seen))),
            });
        }
        if let Some(g) = groups.last_mut() {
            // A closed group reads as its newest report's outcome.
            g.status = status;
            g.reports.push(entry);
        }
    }
    groups
}

fn parse_reason(stored: &str) -> ReportReason {
    serde_json::from_value(serde_json::Value::String(stored.to_owned()))
        .unwrap_or(ReportReason::Unknown)
}

/// An open report, read to act on it.
#[derive(Debug, Clone, Copy)]
pub struct OpenReport {
    pub queue: Queue,
    pub channel: Option<ChannelId>,
    pub message: Option<MessageId>,
    pub target: Option<UserId>,
    /// The workspace whose look it's about.
    pub look_of: Option<WorkspaceId>,
}

#[derive(FromRow)]
struct OpenRow {
    workspace_id: Option<Uuid>,
    channel_id: Option<Uuid>,
    target_user_id: Option<Uuid>,
    look_of: Option<Uuid>,
    subject: Uuid,
}

/// A report's group, locked by one worker while they act on it: nobody else can
/// resolve it until [`finish`] closes it, or until this is dropped (the action failed),
/// which leaves it open. The action runs in the same transaction ([`Claim::conn`]), so
/// resolving needs one database connection, and it all commits together or not at all.
pub struct Claim {
    tx: sqlx::Transaction<'static, sqlx::Postgres>,
    pub report: OpenReport,
    /// The open reports of the group, shown to the worker, that finishing closes.
    ids: Vec<Uuid>,
}

#[derive(FromRow)]
struct GroupRow {
    id: Uuid,
    status: String,
    channel_id: Option<Uuid>,
    message_id: Option<Uuid>,
}

/// Lock report `id`'s group (every report on the same message, person or look) for
/// `actor` to resolve. A second worker resolving it meanwhile waits, then gets
/// `Conflict`. `NotFound` unless `actor` works its queue and is shown it, so ids can't
/// be probed.
pub async fn claim(pool: &PgPool, actor: UserId, id: ReportId) -> Result<Claim, AppError> {
    let mut tx = pool.begin().await?;
    let row: OpenRow = sqlx::query_as(
        "SELECT workspace_id, channel_id, target_user_id, look_of, subject, status \
         FROM reports WHERE id = $1",
    )
    .bind(id.as_uuid())
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AppError::NotFound)?;
    let queue = match row.workspace_id {
        Some(ws) => Queue::Workspace(WorkspaceId::from_uuid(ws)),
        None => Queue::Instance,
    };
    let worker = ensure_works(&mut tx, actor, queue)
        .await
        .map_err(|_| AppError::NotFound)?;
    // A moderator who is timed out reads the queue, but doesn't act on it (beta slice 5b).
    if let Queue::Workspace(ws) = queue {
        Standing::of(&mut tx, actor, ws).await?.may_act()?;
    }
    if !shown(&mut tx, worker, id).await? {
        return Err(AppError::NotFound);
    }
    // Its workspace first, as a ban takes it, which this may end in; or taking its look away.
    let look_of = row.look_of.map(WorkspaceId::from_uuid);
    let workspace = match queue {
        Queue::Workspace(ws) => Some(ws),
        Queue::Instance => look_of,
    };
    if let Some(ws) = workspace {
        moderation::lock_bans(&mut tx, ws, BanLock::Change).await?;
    }
    // Then its channel: resolving may delete the message, and an ending room deletes both
    // and lets the reports go on without them, so what they're about is read again below.
    if let Some(channel) = row.channel_id {
        db::lock_channel(&mut tx, ChannelId::from_uuid(channel)).await?;
    }
    // In id order, so two claims of one group never deadlock.
    let group: Vec<GroupRow> = sqlx::query_as(
        "SELECT id, status, channel_id, message_id FROM reports \
         WHERE workspace_id IS NOT DISTINCT FROM $1 \
         AND subject = $2 ORDER BY id FOR UPDATE",
    )
    .bind(queue.workspace())
    .bind(row.subject)
    .fetch_all(&mut *tx)
    .await?;
    let claimed = group
        .iter()
        .find(|r| r.id == id.as_uuid() && r.status == "open")
        .ok_or(AppError::Conflict("this report was closed already"))?;
    let open: Vec<Uuid> = group
        .iter()
        .filter(|r| r.status == "open")
        .map(|r| r.id)
        .collect();
    let ids: Vec<Uuid> = sqlx::query_scalar(concat!(
        "SELECT r.id FROM reports r WHERE r.id = ANY($1) AND ",
        shown_to!("$2", "$3")
    ))
    .bind(&open)
    .bind(worker.user.as_uuid())
    .bind(worker.above_staff)
    .fetch_all(&mut *tx)
    .await?;
    Ok(Claim {
        tx,
        report: OpenReport {
            queue,
            channel: claimed.channel_id.map(ChannelId::from_uuid),
            message: claimed.message_id.map(MessageId::from_uuid),
            target: row.target_user_id.map(UserId::from_uuid),
            look_of,
        },
        ids,
    })
}

impl Claim {
    /// The claim's transaction, for the action to run in.
    pub fn conn(&mut self) -> &mut PgConnection {
        &mut self.tx
    }
}

/// Close `claim`'s reports as `actor` resolving them with `action`, start their
/// snapshots' 90 days, and audit it, then commit with the action: closed only with its
/// audit entry.
pub async fn finish(claim: Claim, actor: UserId, action: ResolveAction) -> Result<(), AppError> {
    let Claim {
        mut tx,
        report,
        ids,
    } = claim;
    let outcome = outcome(action);
    let status = match action {
        ResolveAction::Dismiss | ResolveAction::Unknown => "dismissed",
        _ => "actioned",
    };
    sqlx::query(
        "UPDATE reports SET status = $2, handled_by = $3, handled_at = now(), outcome = $4 \
         WHERE id = ANY($1)",
    )
    .bind(&ids)
    .bind(status)
    .bind(actor.as_uuid())
    .bind(outcome)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE report_snapshots SET delete_after = now() + $2 WHERE report_id = ANY($1)")
        .bind(&ids)
        .bind(KEEP_CLOSED)
        .execute(&mut *tx)
        .await?;
    if let Queue::Workspace(ws) = report.queue {
        match report.channel.filter(|_| report.message.is_some()) {
            Some(channel) => {
                moderation::record_in_channel(
                    &mut tx,
                    ws,
                    actor,
                    AuditAction::ReportResolved,
                    report.target,
                    outcome,
                    channel,
                )
                .await?
            }
            None => {
                moderation::record(
                    &mut tx,
                    ws,
                    actor,
                    AuditAction::ReportResolved,
                    report.target,
                    outcome,
                )
                .await?
            }
        }
    }
    tx.commit().await?;
    Ok(())
}

/// Succeeds if `actor` outranks whom `report` is about, as closing it needs (the
/// server's admins close their own queue's).
pub async fn ensure_outranks(
    db: &mut PgConnection,
    actor: UserId,
    report: &OpenReport,
) -> Result<(), AppError> {
    let Queue::Workspace(workspace) = report.queue else {
        return Ok(());
    };
    let level = standing::level_of(&mut *db, actor, workspace).await?;
    let target_level = match report.target {
        Some(target) => standing::level_of(&mut *db, target, workspace).await?,
        None => None,
    };
    if level.is_some_and(|l| l.outranks(target_level)) {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

/// What resolving did, as the audit log and the report record it.
pub fn outcome(action: ResolveAction) -> &'static str {
    match action {
        ResolveAction::DeleteMessage => "message_deleted",
        ResolveAction::Remove => "removed",
        ResolveAction::Ban => "banned",
        ResolveAction::TakeLookAway => "look_removed",
        ResolveAction::Dismiss | ResolveAction::Unknown => "dismissed",
    }
}

/// Whether report `id` is [shown to](shown_to) `worker`.
async fn shown(db: &mut PgConnection, worker: Worker, id: ReportId) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar(concat!(
        "SELECT EXISTS (SELECT 1 FROM reports r WHERE r.id = $1 AND ",
        shown_to!("$2", "$3"),
        ")"
    ))
    .bind(id.as_uuid())
    .bind(worker.user.as_uuid())
    .bind(worker.above_staff)
    .fetch_one(db)
    .await?)
}

/// How many groups wait in `queue` that `worker` is shown.
pub async fn open_groups(pool: &PgPool, queue: Queue, worker: Worker) -> Result<u32, AppError> {
    let n: i64 = sqlx::query_scalar(concat!(
        "SELECT count(*) FROM (SELECT DISTINCT r.subject FROM reports r \
         WHERE r.workspace_id IS NOT DISTINCT FROM $1 AND r.status = 'open' AND ",
        shown_to!("$2", "$3"),
        ") g"
    ))
    .bind(queue.workspace())
    .bind(worker.user.as_uuid())
    .bind(worker.above_staff)
    .fetch_one(pool)
    .await?;
    Ok(u32::try_from(n).unwrap_or(u32::MAX))
}

fn worker(user: UserId, level: Level) -> Worker {
    Worker {
        user,
        above_staff: level.above(Level::Staff),
    }
}

/// The people who work `workspace`'s reports.
pub async fn workers(pool: &PgPool, workspace: WorkspaceId) -> Result<Vec<Worker>, AppError> {
    let holders = standing::holders(pool, workspace, Power::WorkReports).await?;
    Ok(holders
        .into_iter()
        .map(|(user, who)| worker(user, who.level()))
        .collect())
}

/// The workspaces whose reports `user` works, with them as their worker.
pub async fn queues_of(
    pool: &PgPool,
    user: UserId,
) -> Result<Vec<(WorkspaceId, Worker)>, AppError> {
    let held = standing::held_by(pool, user, Power::WorkReports).await?;
    Ok(held
        .into_iter()
        .map(|(ws, who)| (ws, worker(user, who.level())))
        .collect())
}

/// Forget reported messages and looks whose 90 days ran out by `now`. Returns how many.
pub async fn sweep_snapshots(pool: &PgPool, now: OffsetDateTime) -> Result<u64, AppError> {
    let messages = sqlx::query("DELETE FROM report_snapshots WHERE delete_after <= $1")
        .bind(now)
        .execute(pool)
        .await?;
    let looks = looks::reported::forget(pool, now - KEEP_CLOSED).await?;
    Ok(messages.rows_affected() + looks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_reasons_round_trip() {
        for r in [
            ReportReason::Spam,
            ReportReason::Harassment,
            ReportReason::Hate,
            ReportReason::Sexual,
            ReportReason::Violence,
            ReportReason::SelfHarm,
            ReportReason::Illegal,
            ReportReason::Other,
        ] {
            assert_eq!(parse_reason(r.as_str()), r);
        }
        assert_eq!(parse_reason("new"), ReportReason::Unknown);
    }
}
