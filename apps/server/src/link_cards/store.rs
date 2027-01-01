//! GitHub's items as stored, and the links to them and to videos
//! ([`super::youtube::store`]): each once in a workspace, whatever messages there link to
//! it. Workspaces share nothing, so none learns what another looked at. What a message
//! shows is always read through its channel's workspace and compared with its text, so a
//! switch turned off, a link taken out, a deleted message or a hidden card is gone at the
//! next read.

use std::collections::HashMap;

use sqlx::types::Json;
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;
use yapp_domain::{ChannelId, MessageId, Repository, UserId, WorkspaceId};
use yapp_protocol::link_cards::LinkCardDto;

use super::Cause;
use super::budget::Need;
use super::links::{Item, ItemKind, Link, links};
use super::youtube::store as videos;

/// An answer isn't asked for again within this.
const FRESH: Duration = Duration::HOUR;
/// Nor within this for what seldom changes any more (merged, closed, finished), or what
/// GitHub shows nobody: mistyped, private or gone.
const SETTLED: Duration = Duration::DAY;
/// Looks without an answer before an item waits for someone to need it again.
const MAX_FAILURES: i16 = 5;
/// The most messages told live when an item changes: the newest. The others have it by
/// their revision, the next time an app connects.
const MAX_TOLD: i64 = 100;
/// How far back a channel someone opens is looked at again.
const REFRESHED: i64 = 50;

/// A message as its links are read, in a workspace's channel.
pub(super) struct Linking {
    /// The cards the workspace has on. Its links are kept up to date either way.
    pub(super) on: On,
    pub(super) author: UserId,
    pub(super) workspace: WorkspaceId,
    pub(super) links: Vec<Link>,
}

/// Which sites' links get cards in a workspace: its switches.
#[derive(Debug, Clone, Copy)]
pub(super) struct On {
    pub(super) github: bool,
    pub(super) youtube: bool,
}

/// The ids of what's linked to, by where it's from.
#[derive(Debug, Default)]
pub(super) struct Held {
    pub(super) items: Vec<Uuid>,
    pub(super) videos: Vec<Uuid>,
}

impl Held {
    /// Those from the sites whose cards are `on`.
    pub(super) fn only(self, on: On) -> Held {
        Held {
            items: if on.github { self.items } else { Vec::new() },
            videos: if on.youtube { self.videos } else { Vec::new() },
        }
    }
}

/// The switches of the workspace `channel` is in; none in a conversation.
pub(super) async fn on_in(
    conn: &mut PgConnection,
    channel: ChannelId,
) -> Result<Option<On>, sqlx::Error> {
    let on: Option<(bool, bool)> = sqlx::query_as(
        "SELECT w.link_cards, w.youtube_cards FROM channels c \
         JOIN workspaces w ON w.id = c.workspace_id WHERE c.id = $1",
    )
    .bind(channel.as_uuid())
    .fetch_optional(conn)
    .await?;
    Ok(on.map(|(github, youtube)| On { github, youtube }))
}

/// What `message` links to now, if it can have cards: not a bot's or a deleted one, nor
/// one in a conversation (it has no workspace).
pub(super) async fn linking(
    conn: &mut PgConnection,
    message: MessageId,
) -> Result<Option<Linking>, sqlx::Error> {
    let row: Option<(Uuid, Uuid, bool, bool, String)> = sqlx::query_as(
        "SELECT m.author_id, w.id, w.link_cards, w.youtube_cards, m.body FROM messages m \
         JOIN users u ON u.id = m.author_id AND u.kind <> 'bot' \
         JOIN channels c ON c.id = m.channel_id \
         JOIN workspaces w ON w.id = c.workspace_id \
         WHERE m.id = $1 AND m.deleted_at IS NULL",
    )
    .bind(message.as_uuid())
    .fetch_optional(conn)
    .await?;
    Ok(
        row.map(|(author, workspace, github, youtube, body)| Linking {
            on: On { github, youtube },
            author: UserId::from_uuid(author),
            workspace: WorkspaceId::from_uuid(workspace),
            links: links(&body),
        }),
    )
}

/// Whether `message` is held as linking to anything.
pub(super) async fn has_links(
    conn: &mut PgConnection,
    message: MessageId,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM message_links WHERE message_id = $1)")
        .bind(message.as_uuid())
        .fetch_one(conn)
        .await
}

/// The id `item` is held under in `workspace`, held from now on if it wasn't. The row is
/// locked until the transaction ends.
async fn hold(
    conn: &mut PgConnection,
    workspace: WorkspaceId,
    item: &Item,
) -> Result<Uuid, sqlx::Error> {
    // An update that changes nothing, so the row is locked and answers its id.
    sqlx::query_scalar(
        "INSERT INTO github_items (id, workspace_id, kind, owner, repo, number, name) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) \
         ON CONFLICT (workspace_id, kind, owner, repo, number, name) \
             DO UPDATE SET number = excluded.number \
         RETURNING id",
    )
    .bind(Uuid::now_v7())
    .bind(workspace.as_uuid())
    .bind(item.kind.as_str())
    .bind(&item.owner)
    .bind(&item.repo)
    .bind(item.number)
    .bind(&item.name)
    .fetch_one(conn)
    .await
}

/// Hold `links` as what `message` links to, in place of what was held. What was hidden is
/// held on to, so a link taken out and put back stays hidden.
pub(super) async fn set_links(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    channel: ChannelId,
    message: MessageId,
    links: &[Link],
) -> Result<Held, sqlx::Error> {
    let mut held = Held::default();
    let mut places: [Vec<i16>; 2] = Default::default();
    for (place, link) in (0..).zip(links) {
        match link {
            Link::GitHub(item) => {
                held.items.push(hold(&mut *tx, workspace, item).await?);
                places[0].push(place);
            }
            Link::Video(video) => {
                (held.videos).push(videos::hold(&mut *tx, workspace, video).await?);
                places[1].push(place);
            }
        }
    }
    sqlx::query(
        "DELETE FROM message_links WHERE message_id = $1 AND NOT hidden \
             AND coalesce(item_id, site_item_id) <> ALL ($2 || $3)",
    )
    .bind(message.as_uuid())
    .bind(&held.items)
    .bind(&held.videos)
    .execute(&mut *tx)
    .await?;
    for (insert, ids, places) in [
        (
            "INSERT INTO message_links (message_id, item_id, channel_id, position) \
             SELECT $1, u.id, $2, u.place FROM unnest($3::uuid[], $4::smallint[]) AS u(id, place) \
             ON CONFLICT (message_id, item_id) DO UPDATE SET position = excluded.position",
            &held.items,
            &places[0],
        ),
        (
            "INSERT INTO message_links (message_id, site_item_id, channel_id, position) \
             SELECT $1, u.id, $2, u.place FROM unnest($3::uuid[], $4::smallint[]) AS u(id, place) \
             ON CONFLICT (message_id, site_item_id) DO UPDATE SET position = excluded.position",
            &held.videos,
            &places[1],
        ),
    ] {
        sqlx::query(insert)
            .bind(message.as_uuid())
            .bind(channel.as_uuid())
            .bind(ids)
            .bind(places)
            .execute(&mut *tx)
            .await?;
    }
    Ok(held)
}

/// Hold nothing `message` linked to but what was hidden: it's gone.
pub(super) async fn forget_links(
    tx: &mut PgConnection,
    message: MessageId,
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM message_links WHERE message_id = $1 AND NOT hidden")
        .bind(message.as_uuid())
        .execute(tx)
        .await?;
    Ok(())
}

/// Show only the links on `message`. Whether that changed anything.
pub(super) async fn hide(tx: &mut PgConnection, message: MessageId) -> Result<bool, sqlx::Error> {
    let hidden =
        sqlx::query("UPDATE message_links SET hidden = true WHERE message_id = $1 AND NOT hidden")
            .bind(message.as_uuid())
            .execute(tx)
            .await?;
    Ok(hidden.rows_affected() > 0)
}

/// The cards each of `messages` shows, in its links' order: none for one without, or
/// where they're off, and nothing said of one in a conversation. A link its text doesn't
/// have shows none, also when the edit that took it out was never noticed.
pub(super) async fn cards(
    conn: &mut PgConnection,
    messages: &[Uuid],
) -> Result<HashMap<Uuid, Vec<LinkCardDto>>, sqlx::Error> {
    type Row = (
        Uuid,
        Option<String>,
        Option<Json<LinkCardDto>>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<i64>,
        Option<String>,
        Option<String>,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT m.id, CASE WHEN coalesce(i.card, s.card) IS NOT NULL THEN m.body END, \
         coalesce(i.card, s.card), i.kind, i.owner, i.repo, i.number, i.name, s.key \
         FROM messages m \
         JOIN channels c ON c.id = m.channel_id \
         JOIN workspaces w ON w.id = c.workspace_id \
         LEFT JOIN message_links l ON l.message_id = m.id AND NOT l.hidden \
             AND m.deleted_at IS NULL \
             AND CASE WHEN l.site_item_id IS NULL THEN w.link_cards ELSE w.youtube_cards END \
         LEFT JOIN github_items i ON i.id = l.item_id \
         LEFT JOIN site_items s ON s.id = l.site_item_id \
         WHERE m.id = ANY ($1) ORDER BY m.id, l.position",
    )
    .bind(messages)
    .fetch_all(conn)
    .await?;
    let now = OffsetDateTime::now_utc();
    let mut shown: HashMap<Uuid, Vec<LinkCardDto>> = HashMap::new();
    for (message, body, card, kind, owner, repo, number, name, video) in rows {
        let cards = shown.entry(message).or_default();
        let (Some(body), Some(Json(card))) = (body, card) else {
            continue;
        };
        let links = links(&body);
        match video {
            Some(key) => {
                let linked = links.iter().filter_map(|link| match link {
                    Link::Video(video) => Some(video),
                    Link::GitHub(_) => None,
                });
                cards.extend(videos::shown(card, &key, linked, now));
            }
            None => {
                let item = held_item(kind, owner, repo, number, name).map(Link::GitHub);
                cards.extend(item.filter(|i| links.contains(i)).map(|_| card));
            }
        }
    }
    Ok(shown)
}

/// An item from its columns; none if any is missing or no kind we know.
fn held_item(
    kind: Option<String>,
    owner: Option<String>,
    repo: Option<String>,
    number: Option<i64>,
    name: Option<String>,
) -> Option<Item> {
    Some(Item {
        kind: ItemKind::parse(&kind?)?,
        owner: owner?,
        repo: repo?,
        number: number?,
        name: name?,
    })
}

/// Those of `items` whose last answer is too old, or that have none.
pub(super) async fn due(
    conn: &mut PgConnection,
    items: &[Uuid],
    now: OffsetDateTime,
) -> Result<Vec<Uuid>, sqlx::Error> {
    let rows: Vec<(Uuid, Option<Json<LinkCardDto>>, Option<OffsetDateTime>)> =
        sqlx::query_as("SELECT id, card, looked_at FROM github_items WHERE id = ANY ($1)")
            .bind(items)
            .fetch_all(conn)
            .await?;
    Ok(rows
        .into_iter()
        .filter(|(_, card, looked_at)| {
            let may_change = card.as_ref().is_some_and(|c| !c.state.is_settled());
            let good_for = if may_change { FRESH } else { SETTLED };
            looked_at.is_none_or(|at| now - at >= good_for)
        })
        .map(|(id, ..)| id)
        .collect())
}

/// What's linked in `channel`'s newest messages with links that still show.
pub(super) async fn linked_in(
    conn: &mut PgConnection,
    channel: ChannelId,
) -> Result<Held, sqlx::Error> {
    let rows: Vec<(Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
        "SELECT DISTINCT newest.item_id, newest.site_item_id FROM \
         (SELECT l.item_id, l.site_item_id FROM message_links l \
          WHERE l.channel_id = $1 AND NOT l.hidden \
          ORDER BY l.message_id DESC LIMIT $2) newest",
    )
    .bind(channel.as_uuid())
    .bind(REFRESHED)
    .fetch_all(conn)
    .await?;
    let (items, videos): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
    Ok(Held {
        items: items.into_iter().flatten().collect(),
        videos: videos.into_iter().flatten().collect(),
    })
}

/// Queue `items` to be looked at, for what `person` did. One that waits already stays as it
/// is, but a new link takes over what waits for less, and a number what a visit asked for.
pub(super) async fn want(
    conn: &mut PgConnection,
    items: &[Uuid],
    person: UserId,
    cause: Cause,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE github_items SET wanted_by = $2, wanted_for = $3, \
         failures = CASE WHEN wanted_at IS NULL THEN 0 ELSE failures END, \
         wanted_at = coalesce(wanted_at, now()) \
         WHERE id = ANY ($1) \
             AND (wanted_at IS NULL OR (wanted_for <> 'link' AND $3 = 'link') \
                 OR (wanted_for = 'visit' AND $3 = 'number'))",
    )
    .bind(items)
    .bind(person.as_uuid())
    .bind(cause.as_str())
    .execute(conn)
    .await?;
    Ok(())
}

/// Don't look at `wanted` until someone needs it again, unless someone's link took it
/// over meanwhile. Who wanted it is forgotten.
pub(super) async fn give_up(pool: &PgPool, wanted: &Wanted) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE github_items SET wanted_at = NULL, wanted_by = NULL, wanted_for = NULL, \
         failures = 0 WHERE id = $1 AND wanted_for = $2",
    )
    .bind(wanted.id)
    .bind(wanted.cause.as_str())
    .execute(pool)
    .await?;
    Ok(())
}

/// Nobody waits with the pointer on a number until GitHub answers again: forget those that
/// were asked about.
pub(super) async fn give_up_numbers(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE github_items SET wanted_at = NULL, wanted_by = NULL, wanted_for = NULL, \
         failures = 0 WHERE wanted_at IS NOT NULL AND wanted_for = 'number'",
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The id of what `#number` in `channel` means, held from now on; none in a channel without
/// a repository, or where cards are off.
pub(super) async fn numbered(
    conn: &mut PgConnection,
    channel: ChannelId,
    number: u32,
) -> Result<Option<Uuid>, sqlx::Error> {
    let row: Option<(Uuid, String, String)> = sqlx::query_as(
        "SELECT w.id, r.owner, r.repo FROM channel_repositories r \
         JOIN channels c ON c.id = r.channel_id \
         JOIN workspaces w ON w.id = c.workspace_id AND w.link_cards \
         WHERE r.channel_id = $1",
    )
    .bind(channel.as_uuid())
    .fetch_optional(&mut *conn)
    .await?;
    let Some((workspace, owner, repo)) = row else {
        return Ok(None);
    };
    // Only checked names are stored (a CHECK).
    let Some(repository) = Repository::of(&owner, &repo) else {
        return Ok(None);
    };
    let item = Item::numbered(&repository, number);
    let id = hold(conn, WorkspaceId::from_uuid(workspace), &item).await?;
    Ok(Some(id))
}

/// Whether `item` waits to be looked at now, and what's held of it until then.
pub(super) async fn held(
    pool: &PgPool,
    item: Uuid,
) -> Result<(bool, Option<LinkCardDto>), sqlx::Error> {
    let row: Option<(bool, Option<Json<LinkCardDto>>)> = sqlx::query_as(
        "SELECT coalesce(wanted_at <= now(), false), card FROM github_items WHERE id = $1",
    )
    .bind(item)
    .fetch_optional(pool)
    .await?;
    Ok(row.map_or((false, None), |(waits, card)| {
        (waits, card.map(|Json(c)| c))
    }))
}

/// Have `channel`'s repository be `repository`, or none. Whether that changed anything.
pub(super) async fn choose(
    tx: &mut PgConnection,
    channel: ChannelId,
    repository: Option<&Repository>,
) -> Result<bool, sqlx::Error> {
    let changed = match repository {
        Some(r) => {
            sqlx::query(
                "INSERT INTO channel_repositories AS r (channel_id, owner, repo) \
                 VALUES ($1, $2, $3) ON CONFLICT (channel_id) \
                     DO UPDATE SET owner = excluded.owner, repo = excluded.repo \
                     WHERE (r.owner, r.repo) <> (excluded.owner, excluded.repo)",
            )
            .bind(channel.as_uuid())
            .bind(r.owner())
            .bind(r.name())
            .execute(tx)
            .await?
        }
        None => {
            sqlx::query("DELETE FROM channel_repositories WHERE channel_id = $1")
                .bind(channel.as_uuid())
                .execute(tx)
                .await?
        }
    };
    Ok(changed.rows_affected() > 0)
}

/// An item to look at now, and what for.
pub(super) struct Wanted {
    pub(super) id: Uuid,
    pub(super) item: Item,
    /// What someone did that asked for it, and where.
    pub(super) cause: Cause,
    pub(super) person: UserId,
    pub(super) workspace: WorkspaceId,
    never_looked_at: bool,
}

impl Wanted {
    /// What's kept for new links is only for them, never for a visit to an old one that
    /// was passed over.
    pub(super) fn need(&self) -> Need {
        match self.cause {
            Cause::Link if self.never_looked_at => Need::New,
            Cause::Link | Cause::Number | Cause::Visit => Need::Again,
        }
    }
}

/// The next item to look at: new links first, then numbers, as someone waits, then other
/// links, then what visits ask for, cards before links without one. One that nothing shows
/// any more (its messages deleted or hidden, no channel with that repository, or the switch
/// turned off) isn't asked about.
pub(super) async fn next_wanted(pool: &PgPool) -> Result<Option<Wanted>, sqlx::Error> {
    type Row = (
        Uuid,
        String,
        String,
        String,
        i64,
        String,
        bool,
        Uuid,
        Uuid,
        String,
    );
    let row: Option<Row> = sqlx::query_as(
        "SELECT i.id, i.kind, i.owner, i.repo, i.number, i.name, i.looked_at IS NULL, \
         i.wanted_by, i.workspace_id, i.wanted_for FROM github_items i \
         WHERE i.wanted_at <= now() AND (EXISTS (SELECT 1 FROM message_links l \
             JOIN messages m ON m.id = l.message_id AND m.deleted_at IS NULL \
             JOIN channels c ON c.id = l.channel_id \
             JOIN workspaces w ON w.id = c.workspace_id AND w.link_cards \
             WHERE l.item_id = i.id AND NOT l.hidden) \
           OR i.wanted_for = 'number' AND EXISTS (SELECT 1 FROM channel_repositories r \
             JOIN channels c ON c.id = r.channel_id AND c.workspace_id = i.workspace_id \
             JOIN workspaces w ON w.id = c.workspace_id AND w.link_cards \
             WHERE lower(r.owner) = i.owner AND lower(r.repo) = i.repo)) \
         ORDER BY (i.wanted_for = 'link' AND i.looked_at IS NULL) DESC, \
             i.wanted_for = 'number' DESC, i.wanted_for = 'link' DESC, \
             i.card IS NULL, i.wanted_at, i.id LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(
        |(id, kind, owner, repo, number, name, new, by, place, cause)| {
            Some(Wanted {
                id,
                item: Item {
                    kind: ItemKind::parse(&kind)?,
                    owner,
                    repo,
                    number,
                    name,
                },
                never_looked_at: new,
                cause: Cause::parse(&cause)?,
                person: UserId::from_uuid(by),
                workspace: WorkspaceId::from_uuid(place),
            })
        },
    ))
}

/// GitHub answered about `item`: hold what it shows (`None`: nothing). Whether that's
/// news, not counting when it was looked at; then every message that shows it takes a new
/// revision with it, so an app that was away, or that holds an old one, hears of it.
pub(super) async fn answered(
    pool: &PgPool,
    item: Uuid,
    card: Option<&LinkCardDto>,
) -> Result<bool, sqlx::Error> {
    let mut tx = locked_with_its_channels(pool, item).await?;
    let held: Option<Json<LinkCardDto>> =
        sqlx::query_scalar("SELECT card FROM github_items WHERE id = $1")
            .bind(item)
            .fetch_optional(&mut *tx)
            .await?
            .flatten();
    sqlx::query(
        "UPDATE github_items SET card = $2, looked_at = now(), wanted_at = NULL, \
         wanted_by = NULL, wanted_for = NULL, failures = 0 WHERE id = $1",
    )
    .bind(item)
    .bind(card.map(Json))
    .execute(&mut *tx)
    .await?;
    let news = match (held, card) {
        (Some(held), Some(card)) => !held.says_the_same(card),
        (None, None) => false,
        _ => true,
    };
    if news {
        renew_showing(&mut tx, item).await?;
    }
    tx.commit().await?;
    Ok(news)
}

/// A transaction that holds `item`, GitHub's or a video, and every channel with a message that
/// shows it, so what it shows and those messages' revisions can change together.
pub(super) async fn locked_with_its_channels(
    pool: &PgPool,
    item: Uuid,
) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
    loop {
        let mut tx = pool.begin().await?;
        // Channels before the item, as a message's links are read ([`set_links`]).
        let channels: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM channels WHERE id IN (SELECT channel_id FROM message_links \
                 WHERE (item_id = $1 OR site_item_id = $1) AND NOT hidden) \
             ORDER BY id FOR UPDATE",
        )
        .bind(item)
        .fetch_all(&mut *tx)
        .await?;
        for lock in [
            "SELECT 1 FROM github_items WHERE id = $1 FOR UPDATE",
            "SELECT 1 FROM site_items WHERE id = $1 FOR UPDATE",
        ] {
            sqlx::query(lock).bind(item).execute(&mut *tx).await?;
        }
        // Linked in one more channel meanwhile: that message showed what was held.
        let one_more: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM message_links WHERE (item_id = $1 OR site_item_id = $1) \
             AND NOT hidden AND channel_id <> ALL ($2))",
        )
        .bind(item)
        .bind(&channels)
        .fetch_one(&mut *tx)
        .await?;
        if !one_more {
            return Ok(tx);
        }
        tx.rollback().await?;
    }
}

/// Give every message that shows `item`, in channels locked by the caller, a new revision.
pub(super) async fn renew_showing(tx: &mut PgConnection, item: Uuid) -> Result<(), sqlx::Error> {
    let messages: Vec<Uuid> = sqlx::query_scalar(
        "SELECT message_id FROM message_links \
         WHERE (item_id = $1 OR site_item_id = $1) AND NOT hidden",
    )
    .bind(item)
    .fetch_all(&mut *tx)
    .await?;
    renew(tx, &messages).await
}

/// Give each of `messages`, in channels locked by the caller, its channel's next
/// revisions: their cards changed.
async fn renew(tx: &mut PgConnection, messages: &[Uuid]) -> Result<(), sqlx::Error> {
    sqlx::query(
        "WITH m AS (SELECT id, channel_id, \
                 row_number() OVER (PARTITION BY channel_id ORDER BY id) AS n \
             FROM messages WHERE id = ANY ($1) AND deleted_at IS NULL), \
         c AS (UPDATE channels SET last_rev = last_rev + k.n \
             FROM (SELECT channel_id, count(*) AS n FROM m GROUP BY channel_id) k \
             WHERE channels.id = k.channel_id RETURNING channels.id, last_rev - k.n AS before) \
         UPDATE messages SET rev = c.before + m.n FROM m JOIN c ON c.id = m.channel_id \
         WHERE messages.id = m.id",
    )
    .bind(messages)
    .execute(tx)
    .await?;
    Ok(())
}

/// Cards are on again in `workspace`: every message there with links takes a new
/// revision, since an app that read it meanwhile holds it without its cards. A channel at
/// a time, so none waits for the others; the workspace is behind until all are done.
pub(super) async fn renew_all_in(pool: &PgPool, workspace: WorkspaceId) -> Result<(), sqlx::Error> {
    let channels: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM channels WHERE workspace_id = $1 AND id IN \
             (SELECT channel_id FROM message_links WHERE NOT hidden) ORDER BY id",
    )
    .bind(workspace.as_uuid())
    .fetch_all(pool)
    .await?;
    for channel in channels {
        let mut tx = pool.begin().await?;
        sqlx::query("SELECT 1 FROM channels WHERE id = $1 FOR UPDATE")
            .bind(channel)
            .execute(&mut *tx)
            .await?;
        let messages: Vec<Uuid> = sqlx::query_scalar(
            "SELECT DISTINCT message_id FROM message_links WHERE channel_id = $1 AND NOT hidden",
        )
        .bind(channel)
        .fetch_all(&mut *tx)
        .await?;
        renew(&mut tx, &messages).await?;
        tx.commit().await?;
    }
    sqlx::query("UPDATE workspaces SET link_cards_behind = false WHERE id = $1")
        .bind(workspace.as_uuid())
        .execute(pool)
        .await?;
    Ok(())
}

/// GitHub didn't answer about `item`: try again later, a little later each time, and
/// after a few times only when someone needs it. What's held stays.
pub(super) async fn unanswered(pool: &PgPool, item: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE github_items SET failures = failures + 1, \
         wanted_at = CASE WHEN failures + 1 < $2 \
             THEN now() + (failures + 1) * interval '2 minutes' END, \
         wanted_by = CASE WHEN failures + 1 < $2 THEN wanted_by END, \
         wanted_for = CASE WHEN failures + 1 < $2 THEN wanted_for END WHERE id = $1",
    )
    .bind(item)
    .bind(MAX_FAILURES)
    .execute(pool)
    .await?;
    Ok(())
}

/// The newest messages showing `item`, and their channels.
pub(super) async fn shown_on(
    pool: &PgPool,
    item: Uuid,
) -> Result<Vec<(ChannelId, MessageId)>, sqlx::Error> {
    let rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT l.channel_id, l.message_id FROM message_links l \
         JOIN channels c ON c.id = l.channel_id \
         JOIN workspaces w ON w.id = c.workspace_id \
             AND CASE WHEN l.site_item_id IS NULL THEN w.link_cards ELSE w.youtube_cards END \
         WHERE (l.item_id = $1 OR l.site_item_id = $1) AND NOT l.hidden \
         ORDER BY l.message_id DESC LIMIT $2",
    )
    .bind(item)
    .bind(MAX_TOLD)
    .fetch_all(pool)
    .await?;
    Ok(places(rows))
}

/// The newest messages in `workspace` that show a card, and their channels.
pub(super) async fn shown_in(
    pool: &PgPool,
    workspace: WorkspaceId,
) -> Result<Vec<(ChannelId, MessageId)>, sqlx::Error> {
    let rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT DISTINCT l.channel_id, l.message_id FROM message_links l \
         JOIN channels c ON c.id = l.channel_id AND c.workspace_id = $1 \
         LEFT JOIN github_items i ON i.id = l.item_id \
         LEFT JOIN site_items s ON s.id = l.site_item_id \
         WHERE NOT l.hidden AND coalesce(i.card, s.card) IS NOT NULL \
         ORDER BY l.message_id DESC LIMIT $2",
    )
    .bind(workspace.as_uuid())
    .bind(MAX_TOLD)
    .fetch_all(pool)
    .await?;
    Ok(places(rows))
}

fn places(rows: Vec<(Uuid, Uuid)>) -> Vec<(ChannelId, MessageId)> {
    rows.into_iter()
        .map(|(c, m)| (ChannelId::from_uuid(c), MessageId::from_uuid(m)))
        .collect()
}

/// Forget the links of deleted messages, and the items nothing links to any more, a day
/// after their last answer: someone may have asked for one by its number. How many items
/// went.
pub(super) async fn sweep(pool: &PgPool) -> Result<u64, sqlx::Error> {
    sqlx::query(
        "DELETE FROM message_links l USING messages m \
         WHERE m.id = l.message_id AND m.deleted_at IS NOT NULL",
    )
    .execute(pool)
    .await?;
    let gone = sqlx::query(
        "DELETE FROM github_items i \
         WHERE NOT EXISTS (SELECT 1 FROM message_links l WHERE l.item_id = i.id) \
             AND (wanted_at IS NULL OR wanted_at < now() - interval '1 hour') \
             AND (looked_at IS NULL OR looked_at < now() - interval '1 day')",
    )
    .execute(pool)
    .await?;
    Ok(gone.rows_affected() + videos::sweep(pool).await?)
}

#[cfg(test)]
mod tests {
    use sqlx::PgPool;

    use super::super::youtube::Video;
    use super::*;
    use crate::testing::seed_basic;

    async fn insert_message(pool: &PgPool, channel: ChannelId, author: UserId) -> MessageId {
        let id = MessageId::new();
        sqlx::query(
            "INSERT INTO messages (id, channel_id, seq, author_id, client_message_id, body) \
             VALUES ($1, $2, (SELECT count(*) + 1 FROM messages), $3, $4, 'x')",
        )
        .bind(id.as_uuid())
        .bind(channel.as_uuid())
        .bind(author.as_uuid())
        .bind(Uuid::now_v7())
        .execute(pool)
        .await
        .unwrap();
        id
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn what_nothing_links_to_any_more_is_forgotten(pool: PgPool) {
        let s = seed_basic(&pool).await;
        let [shared, alone] = [1, 2].map(|number| {
            Link::GitHub(Item {
                kind: ItemKind::Pull,
                owner: "acme".into(),
                repo: "app".into(),
                number,
                name: String::new(),
            })
        });
        let [seen, unseen] = ["dQw4w9WgXcQ", "dQw4w9WgXcR"]
            .map(|id| Link::Video(Video::at(&format!("https://youtu.be/{id}")).unwrap()));
        let stays = insert_message(&pool, s.a_general, s.alice).await;
        let goes = insert_message(&pool, s.a_general, s.alice).await;
        let mut conn = pool.acquire().await.unwrap();
        for (message, items) in [
            (stays, vec![shared.clone(), seen.clone()]),
            (goes, vec![shared.clone(), alone, seen, unseen]),
        ] {
            set_links(&mut conn, s.ws_a, s.a_general, message, &items)
                .await
                .unwrap();
        }
        assert_eq!(sweep(&pool).await.unwrap(), 0);
        sqlx::query("UPDATE messages SET deleted_at = now() WHERE id = $1")
            .bind(goes.as_uuid())
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(sweep(&pool).await.unwrap(), 2, "those only it linked to");
        assert!(has_links(&mut conn, stays).await.unwrap());
        assert!(!has_links(&mut conn, goes).await.unwrap());
    }
}
