//! Videos as stored: each once in a workspace, whatever messages there link to it, and gone
//! 30 days after YouTube last said so. The links to them are GitHub's items' too
//! (`message_links`, [`crate::link_cards::store`]).

use sqlx::types::Json;
use sqlx::{PgConnection, PgPool};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;
use yapp_domain::{LinkPictureId, MessageId, UserId, WorkspaceId};
use yapp_protocol::link_cards::{LinkCardDto, YOUTUBE_KEPT_DAYS};

use super::Found;
use super::links::Video;
use crate::link_cards::Cause;
use crate::link_cards::budget::Need;
use crate::link_cards::store::{locked_with_its_channels, renew_showing};

/// An answer isn't asked for again within this.
const FRESH: Duration = Duration::days(7);
/// Nor within this for a video YouTube shows nobody, or without its picture.
const MISSING: Duration = Duration::DAY;
/// How long YouTube's rules let us keep what it said without asking again.
const KEPT: Duration = Duration::days(YOUTUBE_KEPT_DAYS);
/// Looks without an answer before a video waits for someone to need it again.
const MAX_FAILURES: i16 = 5;

/// The id `video` is held under in `workspace`, held from now on if it wasn't. The row is
/// locked until the transaction ends.
pub(in crate::link_cards) async fn hold(
    conn: &mut PgConnection,
    workspace: WorkspaceId,
    video: &Video,
) -> Result<Uuid, sqlx::Error> {
    // An update that changes nothing, so the row is locked and answers its id.
    sqlx::query_scalar(
        "INSERT INTO site_items (id, workspace_id, site, key) VALUES ($1, $2, 'youtube', $3) \
         ON CONFLICT (workspace_id, site, key) DO UPDATE SET key = excluded.key \
         RETURNING id",
    )
    .bind(Uuid::now_v7())
    .bind(workspace.as_uuid())
    .bind(&video.id)
    .fetch_one(conn)
    .await
}

/// `card` as a message whose `linked` videos lead to it shows it: with that link's own start.
/// None if its text doesn't link to the video `key` any more, or the answer is too old.
pub(in crate::link_cards) fn shown<'a>(
    card: LinkCardDto,
    key: &str,
    mut linked: impl Iterator<Item = &'a Video>,
    now: OffsetDateTime,
) -> Option<LinkCardDto> {
    let link = linked.find(|video| video.id == key)?;
    (now - card.as_of < KEPT).then(|| LinkCardDto {
        url: link.page(),
        ..card
    })
}

/// Those of `videos` whose last answer is too old, or that have none.
pub(in crate::link_cards) async fn due(
    conn: &mut PgConnection,
    videos: &[Uuid],
    now: OffsetDateTime,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM site_items WHERE id = ANY ($1) AND (looked_at IS NULL \
             OR looked_at <= CASE WHEN picture_id IS NULL THEN $2 ELSE $3 END)",
    )
    .bind(videos)
    .bind(now - MISSING)
    .bind(now - FRESH)
    .fetch_all(conn)
    .await
}

/// Queue `videos` to be looked at, for what `person` did. One that waits already stays as it
/// is, but a new link takes over what a visit asked for.
pub(super) async fn want(
    conn: &mut PgConnection,
    videos: &[Uuid],
    person: UserId,
    cause: Cause,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE site_items SET wanted_by = $2, wanted_for = $3, \
         failures = CASE WHEN wanted_at IS NULL THEN 0 ELSE failures END, \
         wanted_at = coalesce(wanted_at, now()) \
         WHERE id = ANY ($1) \
             AND (wanted_at IS NULL OR (wanted_for = 'visit' AND $3 = 'link'))",
    )
    .bind(videos)
    .bind(person.as_uuid())
    .bind(cause.as_str())
    .execute(conn)
    .await?;
    Ok(())
}

/// A video to look at now, and what for.
pub(super) struct Wanted {
    pub(super) id: Uuid,
    pub(super) video: Video,
    pub(super) cause: Cause,
    pub(super) person: UserId,
    pub(super) workspace: WorkspaceId,
    never_looked_at: bool,
}

impl Wanted {
    pub(super) fn need(&self) -> Need {
        match self.cause {
            Cause::Link if self.never_looked_at => Need::New,
            _ => Need::Again,
        }
    }
}

/// The next video to look at: new links first, then other links, then what visits ask for.
/// One that nothing shows any more (its messages deleted or hidden, or the switch turned off)
/// isn't asked about.
pub(super) async fn next_wanted(pool: &PgPool) -> Result<Option<Wanted>, sqlx::Error> {
    type Row = (Uuid, String, bool, Uuid, Uuid, String);
    let row: Option<Row> = sqlx::query_as(
        "SELECT i.id, i.key, i.looked_at IS NULL, i.wanted_by, i.workspace_id, i.wanted_for \
         FROM site_items i \
         WHERE i.wanted_at <= now() AND EXISTS (SELECT 1 FROM message_links l \
             JOIN messages m ON m.id = l.message_id AND m.deleted_at IS NULL \
             JOIN channels c ON c.id = l.channel_id \
             JOIN workspaces w ON w.id = c.workspace_id AND w.youtube_cards \
             WHERE l.site_item_id = i.id AND NOT l.hidden) \
         ORDER BY (i.wanted_for = 'link' AND i.looked_at IS NULL) DESC, \
             i.wanted_for = 'link' DESC, i.wanted_at, i.id LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(|(id, key, new, by, place, cause)| {
        Some(Wanted {
            id,
            video: Video::of(&key)?,
            never_looked_at: new,
            cause: Cause::parse(&cause)?,
            person: UserId::from_uuid(by),
            workspace: WorkspaceId::from_uuid(place),
        })
    }))
}

/// Don't look at `wanted` until someone needs it again, unless someone's link took it over
/// meanwhile. Who wanted it is forgotten.
pub(super) async fn give_up(pool: &PgPool, wanted: &Wanted) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE site_items SET wanted_at = NULL, wanted_by = NULL, wanted_for = NULL, \
         failures = 0 WHERE id = $1 AND wanted_for = $2",
    )
    .bind(wanted.id)
    .bind(wanted.cause.as_str())
    .execute(pool)
    .await?;
    Ok(())
}

/// YouTube answered about `video`: hold what it shows (`None`: nothing). Whether any message
/// shows something else than before; then each takes a new revision. An answer that says the
/// same is news too: it may be kept longer, which an app that was away has to hear.
pub(super) async fn answered(
    pool: &PgPool,
    video: Uuid,
    found: Option<&Found>,
) -> Result<bool, sqlx::Error> {
    let mut tx = locked_with_its_channels(pool, video).await?;
    let held: Option<bool> =
        sqlx::query_scalar("SELECT card IS NOT NULL FROM site_items WHERE id = $1")
            .bind(video)
            .fetch_optional(&mut *tx)
            .await?;
    let picture = found.and_then(|f| f.picture.as_ref());
    sqlx::query(
        "UPDATE site_items SET card = $2, looked_at = now(), wanted_at = NULL, \
         wanted_by = NULL, wanted_for = NULL, failures = 0, picture_id = $3, picture = $4 \
         WHERE id = $1",
    )
    .bind(video)
    .bind(found.map(|f| Json(&f.card)))
    .bind(picture.map(|(id, _)| id.as_uuid()))
    .bind(picture.map(|(_, bytes)| bytes))
    .execute(&mut *tx)
    .await?;
    let news = found.is_some() || held == Some(true);
    if news {
        renew_showing(&mut tx, video).await?;
    }
    tx.commit().await?;
    Ok(news)
}

/// YouTube didn't answer about `video`: try again later, a little later each time, and after
/// a few times only when someone needs it. What's held stays.
pub(super) async fn unanswered(pool: &PgPool, video: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE site_items SET failures = failures + 1, \
         wanted_at = CASE WHEN failures + 1 < $2 \
             THEN now() + (failures + 1) * interval '2 minutes' END, \
         wanted_by = CASE WHEN failures + 1 < $2 THEN wanted_by END, \
         wanted_for = CASE WHEN failures + 1 < $2 THEN wanted_for END WHERE id = $1",
    )
    .bind(video)
    .bind(MAX_FAILURES)
    .execute(pool)
    .await?;
    Ok(())
}

/// The picture `id`, if `message` links to its video.
pub(super) async fn picture(
    conn: &mut PgConnection,
    message: MessageId,
    id: LinkPictureId,
) -> Result<Option<Vec<u8>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT i.picture FROM message_links l JOIN site_items i ON i.id = l.site_item_id \
         WHERE l.message_id = $1 AND i.picture_id = $2",
    )
    .bind(message.as_uuid())
    .bind(id.as_uuid())
    .fetch_optional(conn)
    .await
}

/// Forget what YouTube said about videos it wasn't asked about again, and the videos nothing
/// links to any more. This runs once a day, so what would be too old by the next time goes
/// now. How many videos went.
pub(in crate::link_cards) async fn sweep(pool: &PgPool) -> Result<u64, sqlx::Error> {
    sqlx::query(
        "UPDATE site_items SET card = NULL, picture_id = NULL, picture = NULL, looked_at = NULL \
         WHERE looked_at < now() - make_interval(days => $1)",
    )
    .bind(KEPT.whole_days() as i32 - 1)
    .execute(pool)
    .await?;
    let gone = sqlx::query(
        "DELETE FROM site_items i \
         WHERE NOT EXISTS (SELECT 1 FROM message_links l WHERE l.site_item_id = i.id)",
    )
    .execute(pool)
    .await?;
    Ok(gone.rows_affected())
}
