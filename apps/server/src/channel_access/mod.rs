//! Who can see and use a channel, per role (`channel.access.v1`,
//! docs/plans/2026-12-22-roles-and-permissions.md, slice 7, T105): set by those who manage
//! channels, in a channel they can read themselves. What it comes to for a person is
//! [`crate::authz`]'s, which every list and every push asks. The rules here:
//! - a private channel is opened to a role by someone who reads it, and such a role is given
//!   only by someone who does ([`reach`]), so running a workspace is still no way in;
//! - whoever closes a channel stays in it, and nobody changes it so that they no longer see
//!   it themselves, or so that someone above them doesn't;
//! - a channel opens to everyone only if nothing happened in it since it was closed: what
//!   people said among themselves stays with them;
//! - one change at a time in a workspace, on the version its maker saw.

pub mod http;
pub(crate) mod reach;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Instant;

use sqlx::{FromRow, PgConnection, PgPool};
use uuid::Uuid;
use yapp_domain::{
    ChannelId, ChannelKind, ChannelMedium, ChannelUse, Level, MAX_ROLES_PER_USE, Power, RoleId,
    UserId, WorkspaceId,
};
use yapp_protocol::channel_access::{
    ChannelAccessDto, ChannelAccessResponse, LimitDto, LimitedTo, NamedRoleDto,
    SetChannelAccessRequest,
};
use yapp_protocol::http::{AuditAction, UserDto};

use self::reach::Moved;
use crate::app::AppState;
use crate::apps::panels::jobs;
use crate::authz;
use crate::error::AppError;
use crate::moderation::{name_in_log, record_in_channel};
use crate::profiles::user_dto;
use crate::standing::{self, Standing};
use crate::{channel_bans, rooms};

/// How `channel_roles` spells that a role sees the channel. No [`ChannelUse`]: those are for
/// who sees it already.
const SEE: &str = "see";

/// How many of those a change would shut out are named; the rest are counted.
const NAMED_AT_MOST: usize = 3;

/// A channel's access as stored.
#[derive(FromRow)]
struct Stored {
    kind: String,
    medium: String,
    limited: Vec<String>,
    version: i32,
    /// It was closed, and nothing happened in it since: no message, edit, reaction or answer.
    may_open: bool,
}

impl Stored {
    fn everyone(&self) -> bool {
        self.kind == ChannelKind::Public.as_str()
    }
}

/// The roles listed on a channel, by use; [`SEE`] among them.
type Listed = BTreeMap<String, BTreeSet<Uuid>>;

/// Whose apps a change is to be told, and how.
pub(crate) struct Done {
    moved: Moved,
    /// Those who read it before and after.
    stayed: Vec<UserId>,
}

impl Done {
    /// Make it count at once: in open apps, in the channel's call, for people and for bots that
    /// play there, in its games, and for agents that say what they do there.
    async fn take_hold(self, state: &AppState, channel: ChannelId, as_of: Instant) {
        self.moved.for_them(state, as_of).await;
        self.moved.count_events(state).await;
        // Who sees it by a role and what's limited is in everybody's list.
        state.hub.directory_changed_in_turns(self.stayed);
        let seats = state.hub.voice_seats().into_iter();
        let seated = seats.filter(|s| s.1 == channel).map(|s| s.0);
        let seated = seated.chain(state.hub.players_in(channel));
        let seated = seated.chain(state.hub.speakers_in(channel));
        // And those who can't write there any more.
        let seated: Vec<UserId> = seated.chain(state.hub.agents_doing_in(channel)).collect();
        state.recheck_seats(&seated).await;
        crate::apps::speaking::seen_by_others(state, channel).await;
    }
}

/// `channel`'s access, for `viewer`, who manages channels and can read it.
async fn get(
    pool: &PgPool,
    viewer: UserId,
    channel: ChannelId,
) -> Result<ChannelAccessResponse, AppError> {
    let mut conn = pool.acquire().await?;
    let workspace = workspace_of(&mut conn, viewer, channel).await?;
    standing::ensure_may_view(&mut conn, viewer, workspace, Power::ManageChannels).await?;
    response(&mut conn, viewer, channel).await
}

/// Have `channel` seen and used as `req` says, as `actor`. Returns what holds then, and what
/// that did, if anything.
async fn set(
    pool: &PgPool,
    actor: UserId,
    channel: ChannelId,
    req: SetChannelAccessRequest,
) -> Result<(ChannelAccessResponse, Option<Done>), AppError> {
    let mut tx = pool.begin().await?;
    let workspace = workspace_of(&mut tx, actor, channel).await?;
    let standing = standing::take_turn(&mut tx, actor, workspace, Power::ManageChannels).await?;
    // Nobody writes in it meanwhile: whether something was decides if it may be opened.
    sqlx::query("SELECT 1 FROM channels WHERE id = $1 FOR UPDATE")
        .bind(channel.as_uuid())
        .execute(&mut *tx)
        .await?;
    let now = stored(&mut tx, channel).await?;
    // They may have been kept out, or it closed to them, while they waited.
    if !authz::can_read(&mut tx, actor, channel).await? {
        return Err(AppError::NotFound);
    }
    if now.version != req.from {
        return Err(AppError::Conflict(
            "someone else changed this channel meanwhile: look at it again first",
        ));
    }
    let listed = listed(&mut tx, channel).await?;
    let wanted = wanted(&now, &listed, &req)?;
    ensure_known_roles(&mut tx, workspace, &wanted.roles).await?;
    let before = readers(&mut tx, channel).await?;
    let added = match req.everyone {
        true => {
            if !now.everyone() {
                open(&mut tx, channel, &now).await?;
            }
            Vec::new()
        }
        false => {
            let mut add: BTreeSet<UserId> = req.add.iter().copied().collect();
            for person in &add {
                ensure_may_be_added(&mut tx, &standing, (workspace, channel), *person).await?;
            }
            if now.everyone() {
                close(&mut tx, channel).await?;
                add.insert(actor);
            }
            let_in(&mut tx, channel, &add).await?
        }
    };
    if now.everyone() == req.everyone
        && added.is_empty()
        && (&now.limited, &listed) == (&wanted.limited, &wanted.roles)
    {
        return Ok((response(&mut tx, actor, channel).await?, None));
    }
    store(&mut tx, workspace, channel, &wanted).await?;
    if !authz::can_read(&mut tx, actor, channel).await? {
        return Err(AppError::Conflict(
            "you wouldn't see this channel yourself any more: add yourself to it first",
        ));
    }
    let after = readers(&mut tx, channel).await?;
    let gained = after.difference(&before).copied().collect();
    let lost: Vec<UserId> = before.difference(&after).copied().collect();
    ensure_none_above(&mut tx, workspace, standing.level(), &lost).await?;
    jobs::left(&mut tx, &lost, &[channel]).await?;
    let access = response(&mut tx, actor, channel).await?;
    let detail = in_words(&mut tx, channel, &access).await?;
    let changed = match now.everyone() && !req.everyone {
        true => AuditAction::ChannelClosed,
        false => AuditAction::ChannelAccessChanged,
    };
    record_in_channel(&mut tx, workspace, actor, changed, None, &detail, channel).await?;
    tx.commit().await?;
    let done = Done {
        moved: Moved::in_one(channel, gained, lost),
        stayed: after.intersection(&before).copied().collect(),
    };
    Ok((access, Some(done)))
}

/// What is to be stored.
struct Wanted {
    limited: Vec<String>,
    roles: Listed,
}

/// What `req` asks, checked as far as it can be without looking anything up. What a newer
/// server stored stays: this one can't say it, so nobody asked for it to go.
fn wanted(
    now: &Stored,
    listed: &Listed,
    req: &SetChannelAccessRequest,
) -> Result<Wanted, AppError> {
    let refused = |why: &str| Err(AppError::InvalidRequest(why.to_owned()));
    if req.everyone && !(req.roles.is_empty() && req.add.is_empty()) {
        return refused("everyone sees it: there's nobody to let in");
    }
    let medium = ChannelMedium::parse(&now.medium)
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("unknown medium {:?}", now.medium)))?;
    let is_known = |name: &str| ChannelUse::parse(name).is_some();
    let mut limited: Vec<String> = Vec::new();
    let mut roles = Listed::new();
    for limit in &req.limits {
        let name = limit.what.as_str().to_owned();
        if !limit.what.is_in(medium) {
            return refused("a channel without a voice room has no such limit");
        }
        if limited.contains(&name) {
            return refused("say each limit once");
        }
        roles.insert(
            name.clone(),
            limit.roles.iter().map(|r| r.as_uuid()).collect(),
        );
        limited.push(name);
    }
    roles.insert(
        SEE.to_owned(),
        req.roles.iter().map(|r| r.as_uuid()).collect(),
    );
    if roles.values().any(|r| r.len() > MAX_ROLES_PER_USE) {
        return refused("at most 20 roles for one thing");
    }
    limited.extend(now.limited.iter().filter(|n| !is_known(n)).cloned());
    let newer = (listed.iter()).filter(|(name, _)| *name != SEE && !is_known(name));
    roles.extend(newer.map(|(name, roles)| (name.clone(), roles.clone())));
    roles.retain(|_, r| !r.is_empty());
    // In one order, so that the same is seen as the same.
    limited.sort_by_key(|n| ChannelUse::parse(n).map_or(ChannelUse::ALL.len(), |u| u as usize));
    Ok(Wanted { limited, roles })
}

/// Every role in `roles` is `workspace`'s, and none is everyone's: a channel it sees would be
/// a public one that looks private, and what it may do isn't limited.
async fn ensure_known_roles(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    roles: &Listed,
) -> Result<(), AppError> {
    let asked: BTreeSet<Uuid> = roles.values().flatten().copied().collect();
    let asked: Vec<Uuid> = asked.into_iter().collect();
    // Kept until this commits: one deleted meanwhile takes its rows here along.
    let found: Vec<bool> = sqlx::query_scalar(
        "SELECT builtin IS NOT DISTINCT FROM 'everyone' FROM workspace_roles \
         WHERE workspace_id = $1 AND id = ANY($2) FOR KEY SHARE",
    )
    .bind(workspace.as_uuid())
    .bind(&asked)
    .fetch_all(tx)
    .await?;
    if found.len() != asked.len() {
        return Err(AppError::NotFound);
    }
    match found.contains(&true) {
        true => Err(AppError::InvalidRequest(
            "that role is everyone's: say that everyone may instead".into(),
        )),
        false => Ok(()),
    }
}

/// `person` is in `workspace` and nobody keeps them out of `channel`: as for adding one
/// person ([`crate::channel_members::add`]).
async fn ensure_may_be_added(
    tx: &mut PgConnection,
    standing: &Standing,
    (workspace, channel): (WorkspaceId, ChannelId),
    person: UserId,
) -> Result<(), AppError> {
    // Their membership stays until this commits, or their place here would outlive it.
    let member: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM memberships WHERE workspace_id = $1 AND user_id = $2 FOR SHARE",
    )
    .bind(workspace.as_uuid())
    .bind(person.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    member.ok_or(AppError::NotFound)?;
    channel_bans::ensure_not_kept_out(tx, standing, person, channel).await
}

/// None of those `losing` the channel stands above `level`, whoever takes it from them: they
/// are to be let in, or do it themselves. Says who; whoever asks reads the channel as they do.
async fn ensure_none_above(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    level: Level,
    losing: &[UserId],
) -> Result<(), AppError> {
    let standings = standing::those_in(&mut *tx, workspace, Some(losing)).await?;
    let above = standings
        .into_iter()
        .filter(|(_, who)| level.is_below(Some(who.level())))
        .map(|(person, _)| person.as_uuid());
    let above: Vec<Uuid> = above.collect();
    if above.is_empty() {
        return Ok(());
    }
    let mut names: Vec<String> = sqlx::query_scalar(
        "SELECT display_name FROM users WHERE id = ANY($1) ORDER BY lower(username) LIMIT $2",
    )
    .bind(&above)
    .bind(NAMED_AT_MOST as i64)
    .fetch_all(tx)
    .await?;
    let more = above.len() - names.len();
    if more > 0 {
        names.push(format!("{more} more"));
    }
    Err(AppError::ShutsOut(and(&names)))
}

/// "Ann", "Ann and Bo", "Ann, Bo and Cy".
fn and(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// Only those let in see `channel` from now on. The bots of its webhooks stay: they were made
/// to post there.
async fn close(tx: &mut PgConnection, channel: ChannelId) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE channels SET kind = 'private', closed_at_seq = last_seq, closed_at_rev = last_rev \
         WHERE id = $1",
    )
    .bind(channel.as_uuid())
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO channel_members (channel_id, user_id) \
         SELECT channel_id, bot_id FROM webhooks WHERE channel_id = $1 ON CONFLICT DO NOTHING",
    )
    .bind(channel.as_uuid())
    .execute(tx)
    .await?;
    Ok(())
}

/// The revision `rev`, which `channel` is about to take, is nothing anyone did in it: if it
/// could be opened again before, it still can. `tx` has the channel locked.
pub(crate) async fn nothing_happened(
    tx: &mut PgConnection,
    channel: ChannelId,
    rev: i64,
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE channels SET closed_at_rev = $2 WHERE id = $1 AND closed_at_rev = last_rev",
    )
    .bind(channel.as_uuid())
    .bind(rev)
    .execute(tx)
    .await?;
    Ok(())
}

/// Everyone sees `channel` from now on; who was added to it is forgotten.
async fn open(tx: &mut PgConnection, channel: ChannelId, now: &Stored) -> Result<(), AppError> {
    if !now.may_open {
        return Err(AppError::Conflict(
            "something has happened in this channel while it was private: it stays that way",
        ));
    }
    sqlx::query(
        "UPDATE channels SET kind = 'public', closed_at_seq = NULL, closed_at_rev = NULL \
         WHERE id = $1",
    )
    .bind(channel.as_uuid())
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM channel_members WHERE channel_id = $1")
        .bind(channel.as_uuid())
        .execute(tx)
        .await?;
    Ok(())
}

/// Add `people` to the private `channel`. Returns those who weren't in it.
async fn let_in(
    tx: &mut PgConnection,
    channel: ChannelId,
    people: &BTreeSet<UserId>,
) -> Result<Vec<Uuid>, AppError> {
    let people: Vec<Uuid> = people.iter().map(|p| p.as_uuid()).collect();
    crate::apps::agents::ensure_none(&mut *tx, &people).await?;
    Ok(sqlx::query_scalar(
        "INSERT INTO channel_members (channel_id, user_id) SELECT $1, unnest($2::uuid[]) \
         ON CONFLICT DO NOTHING RETURNING user_id",
    )
    .bind(channel.as_uuid())
    .bind(people)
    .fetch_all(tx)
    .await?)
}

async fn store(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    channel: ChannelId,
    wanted: &Wanted,
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE channels SET limited = $2, access_version = access_version + 1 WHERE id = $1",
    )
    .bind(channel.as_uuid())
    .bind(&wanted.limited)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM channel_roles WHERE channel_id = $1")
        .bind(channel.as_uuid())
        .execute(&mut *tx)
        .await?;
    let pairs = (wanted.roles.iter())
        .flat_map(|(name, roles)| roles.iter().map(|role| (name.clone(), *role)));
    let (uses, roles): (Vec<String>, Vec<Uuid>) = pairs.unzip();
    sqlx::query(
        "INSERT INTO channel_roles (workspace_id, channel_id, use, role_id) \
         SELECT $1, $2, * FROM unnest($3::text[], $4::uuid[])",
    )
    .bind(workspace.as_uuid())
    .bind(channel.as_uuid())
    .bind(uses)
    .bind(roles)
    .execute(tx)
    .await?;
    Ok(())
}

async fn stored(conn: &mut PgConnection, channel: ChannelId) -> Result<Stored, AppError> {
    sqlx::query_as(
        "SELECT kind, medium, limited, access_version AS version, \
         kind = 'private' AND (closed_at_seq, closed_at_rev) IS NOT DISTINCT FROM \
             (last_seq, last_rev) AS may_open \
         FROM channels WHERE id = $1",
    )
    .bind(channel.as_uuid())
    .fetch_optional(conn)
    .await?
    .ok_or(AppError::NotFound)
}

async fn listed(conn: &mut PgConnection, channel: ChannelId) -> Result<Listed, AppError> {
    let rows: Vec<(String, Uuid)> =
        sqlx::query_as("SELECT use, role_id FROM channel_roles WHERE channel_id = $1")
            .bind(channel.as_uuid())
            .fetch_all(conn)
            .await?;
    let mut listed = Listed::new();
    for (name, role) in rows {
        listed.entry(name).or_default().insert(role);
    }
    Ok(listed)
}

async fn readers(
    conn: &mut PgConnection,
    channel: ChannelId,
) -> Result<BTreeSet<UserId>, AppError> {
    let readers = authz::readers_of(conn, channel).await?;
    Ok(readers.into_iter().collect())
}

async fn response(
    conn: &mut PgConnection,
    viewer: UserId,
    channel: ChannelId,
) -> Result<ChannelAccessResponse, AppError> {
    let now = stored(&mut *conn, channel).await?;
    let mut listed = listed(&mut *conn, channel).await?;
    let mut roles_for = |name: &str| -> Vec<RoleId> {
        let roles = listed.remove(name).unwrap_or_default();
        roles.into_iter().map(RoleId::from_uuid).collect()
    };
    let everyone = now.everyone();
    Ok(ChannelAccessResponse {
        version: now.version,
        everyone,
        roles: roles_for(SEE),
        limits: (now.limited.iter())
            .filter_map(|name| ChannelUse::parse(name))
            .map(|what| LimitedTo {
                what,
                roles: roles_for(what.as_str()),
            })
            .collect(),
        people: match everyone {
            true => Vec::new(),
            false => people(conn, viewer, channel).await?,
        },
        may_open: now.may_open,
    })
}

/// Those added to the private `channel` by name, whom `viewer` may know of.
async fn people(
    conn: &mut PgConnection,
    viewer: UserId,
    channel: ChannelId,
) -> Result<Vec<UserDto>, AppError> {
    let rows: Vec<(Uuid, String, String, Option<Uuid>, bool)> = sqlx::query_as(concat!(
        "SELECT u.id, u.username, u.display_name, u.avatar_id, u.kind = 'bot' \
         FROM channel_members cm JOIN users u ON u.id = cm.user_id \
         WHERE cm.channel_id = $1 AND ",
        crate::apps::live::known_to!("u.id", "$2"),
        " ORDER BY lower(u.username)",
    ))
    .bind(channel.as_uuid())
    .bind(viewer.as_uuid())
    .fetch_all(conn)
    .await?;
    let dto = |(id, username, name, avatar, bot)| user_dto(id, username, name, avatar, bot);
    Ok(rows.into_iter().map(dto).collect())
}

/// `channel` and its `access`, as the audit log says it.
async fn in_words(
    conn: &mut PgConnection,
    channel: ChannelId,
    access: &ChannelAccessResponse,
) -> Result<String, AppError> {
    let mut said = name_in_log(&mut *conn, channel).await?;
    let mut ids: Vec<Uuid> = access.roles.iter().map(|r| r.as_uuid()).collect();
    ids.extend(
        access
            .limits
            .iter()
            .flat_map(|l| &l.roles)
            .map(|r| r.as_uuid()),
    );
    let names: HashMap<Uuid, String> = sqlx::query_as::<_, (Uuid, String)>(
        "SELECT id, name FROM workspace_roles WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(conn)
    .await?
    .into_iter()
    .collect();
    let named = |roles: &[RoleId]| -> Vec<String> {
        let names = roles
            .iter()
            .filter_map(|r| names.get(&r.as_uuid()).cloned());
        names.collect()
    };
    said.push_str(": seen by ");
    if access.everyone {
        said.push_str("everyone");
    } else {
        let mut by = named(&access.roles);
        by.push(match access.people.len() {
            1 => "1 person added".to_owned(),
            n => format!("{n} people added"),
        });
        said.push_str(&by.join(", "));
    }
    for limit in &access.limits {
        let roles = named(&limit.roles);
        let who = match roles.is_empty() {
            true => "only admins".to_owned(),
            false => format!("only {}", roles.join(", ")),
        };
        said.push_str(&format!("; {who} may {}", limit.what.words()));
    }
    Ok(said)
}

/// The workspace of `channel`, which `actor` can read. Conversations and temporary rooms
/// have people, not roles. Nothing is locked yet: the workspace comes first
/// ([`standing::take_turn`]).
async fn workspace_of(
    conn: &mut PgConnection,
    actor: UserId,
    channel: ChannelId,
) -> Result<WorkspaceId, AppError> {
    if !authz::can_read(conn, actor, channel).await? {
        return Err(AppError::NotFound);
    }
    let found: Option<Option<Uuid>> =
        sqlx::query_scalar("SELECT workspace_id FROM channels WHERE id = $1")
            .bind(channel.as_uuid())
            .fetch_optional(&mut *conn)
            .await?;
    let refused = |why: &str| AppError::InvalidRequest(why.to_owned());
    let workspace = found
        .ok_or(AppError::NotFound)?
        .ok_or_else(|| refused("a conversation is only its people's"))?;
    match rooms::is_room(conn, channel).await? {
        true => Err(refused("a temporary room is for who its maker lets in")),
        false => Ok(WorkspaceId::from_uuid(workspace)),
    }
}

/// What roles have to do with each channel `viewer` can read, as their app is told; those
/// where it's nothing are left out.
pub(crate) async fn of_channels_of(
    pool: &PgPool,
    viewer: UserId,
) -> Result<HashMap<Uuid, ChannelAccessDto>, AppError> {
    #[derive(FromRow)]
    struct Row {
        channel: Uuid,
        limited: Vec<String>,
        runs_it: bool,
        used: Option<String>,
        role_id: Option<Uuid>,
        name: Option<String>,
        held: Option<bool>,
    }
    const SQL: &str = concat!(
        "SELECT c.id AS channel, c.limited, m.role IN ('owner', 'admin') AS runs_it, \
         l.use AS used, r.id AS role_id, r.name, ",
        standing::holds_role!("m", "r"),
        " AS held FROM channels c \
         JOIN memberships m ON m.workspace_id = c.workspace_id AND m.user_id = $1 \
         LEFT JOIN channel_roles l ON l.channel_id = c.id \
         LEFT JOIN workspace_roles r ON r.id = l.role_id \
         WHERE (l.role_id IS NOT NULL OR c.limited <> '{}') AND ",
        authz::readable_predicate!("$1"),
        " ORDER BY lower(r.name)"
    );
    let rows: Vec<Row> = sqlx::query_as(SQL)
        .bind(viewer.as_uuid())
        .fetch_all(pool)
        .await?;
    let mut access: HashMap<Uuid, ChannelAccessDto> = HashMap::new();
    for row in rows {
        let here = access
            .entry(row.channel)
            .or_insert_with(|| ChannelAccessDto {
                opened_by: Vec::new(),
                limits: (row.limited.iter())
                    .filter_map(|name| ChannelUse::parse(name))
                    .map(|what| LimitDto {
                        what,
                        roles: Vec::new(),
                        you_may: row.runs_it,
                    })
                    .collect(),
            });
        let (Some(used), Some(id), Some(name)) = (row.used, row.role_id, row.name) else {
            continue;
        };
        let role = NamedRoleDto {
            id: RoleId::from_uuid(id),
            name,
        };
        if used == SEE {
            here.opened_by.push(role);
        } else if let Some(limit) = here.limits.iter_mut().find(|l| l.what.as_str() == used) {
            limit.roles.push(role);
            limit.you_may |= row.held == Some(true);
        }
    }
    Ok(access)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_read_as_a_sentence() {
        let names = ["Ann", "Bo", "2 more"].map(str::to_owned);
        assert_eq!(and(&names[..1]), "Ann");
        assert_eq!(and(&names[..2]), "Ann and Bo");
        assert_eq!(and(&names), "Ann, Bo and 2 more");
    }
}
