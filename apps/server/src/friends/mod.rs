//! Friends (docs/plans/2026-12-20-friends.md, slice 1b): friend requests by exact
//! username, and friendships. Slice 1c adds what friendship grants (profiles, presence,
//! the people picker and conversations); nothing here grants anything yet.
//!
//! A request is one row per direction ([`friend_requests`]). Its `state` is what the
//! recipient sees: `pending` (listed), `declined`, or `hidden` (never delivered: they
//! blocked the sender, declined them in the last 90 days, or have 500 waiting). To the
//! sender all three are the same "sent", for 30 days; nothing they can see (answers,
//! lists, frames, the export) ever says which. Finding someone is an exact,
//! case-insensitive match on the whole username; a name nobody has, a bot, a deleted
//! account and a setting that refuses the sender all get one answer
//! ([`AppError::FriendRequestRefused`]), and every send counts against the
//! `friend_requests` limit before the lookup.
//!
//! A friendship is one row with the pair in a fixed order, so half of one can't exist.
//! A block either way ends it and every request between the two ([`blocked`]).
//!
//! [`friend_requests`]: ../../migrations/0062_friends.sql

pub mod http;
pub mod waves;

use std::collections::BTreeSet;

use serde::Serialize;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{
    FRIEND_REQUEST_COOL_DOWN_DAYS, FRIEND_REQUEST_NOTIFY_DAYS, FriendRequestId, FriendRequestsFrom,
    MAX_FRIENDS, MAX_INCOMING_FRIEND_REQUESTS, MAX_OUTGOING_FRIEND_REQUESTS, UserId,
};
use yapp_protocol::friends::{
    FriendDto, FriendRequestOutcome, FriendsResponse, IncomingFriendRequestDto,
    OutgoingFriendRequestDto,
};
use yapp_protocol::gateway::ServerFrame;

use crate::app::AppState;
use crate::error::AppError;
use crate::hub::Audience;
use crate::profiles::user_dto;

/// A request row aliased `$r` was sent in the last 30 days
/// ([`yapp_domain::FRIEND_REQUEST_DAYS`]).
macro_rules! recent {
    ($r:literal) => {
        concat!("(", $r, ".sent_at > now() - interval '30 days')")
    };
}
pub(crate) use recent;

/// A request row aliased `$r` is live: [`recent`] and not cancelled. Only live requests
/// are listed, answered or counted; the sweep deletes the rest in time.
macro_rules! live_request {
    ($r:literal) => {
        concat!(
            "(NOT ",
            $r,
            ".withdrawn AND ",
            $crate::friends::recent!($r),
            ")"
        )
    };
}
pub(crate) use live_request;

/// `$a` and `$b` are friends, with no block between them either way: what every grant
/// of friendship asks (profiles, the people picker, reaching someone in a conversation,
/// "Who can message me", time-outs). A block ends a friendship as it lands, so the
/// second half only matters for one racing it.
macro_rules! friends {
    ($a:literal, $b:literal) => {
        concat!(
            "(EXISTS (SELECT 1 FROM friendships fz WHERE fz.user_lo = least(", $a, ", ", $b,
            ") AND fz.user_hi = greatest(", $a, ", ", $b, ")) \
             AND NOT EXISTS (SELECT 1 FROM user_blocks fzb WHERE (fzb.blocker_id = ", $a,
            " AND fzb.blocked_id = ", $b, ") OR (fzb.blocker_id = ", $b, " AND fzb.blocked_id = ",
            $a, ")))"
        )
    };
}
pub(crate) use friends;

/// The longest name looked up; anything longer is nobody's.
const MAX_NAME_BYTES: usize = 128;

/// Whom a request goes to.
#[derive(Debug, Clone, Copy)]
pub enum Target<'a> {
    /// Their exact username, any case.
    Username(&'a str),
    /// Someone the sender can already see.
    User(UserId),
}

/// Whose lists a change touched: their devices hear `friends.changed` once it commits.
/// And the friendships it began or ended, for the hub to show or hide the two to each
/// other ([`crate::hub::Hub::friendship_changed`]).
#[derive(Debug, Default)]
pub struct Changed {
    users: BTreeSet<UserId>,
    friendships: Vec<Friendship>,
}

/// A friendship that began (`on`) or ended; `share` is whether the two share something
/// else, as read in the change's transaction.
#[derive(Debug)]
struct Friendship {
    a: UserId,
    b: UserId,
    on: bool,
    share: bool,
}

impl Changed {
    fn tell(&mut self, users: impl IntoIterator<Item = UserId>) {
        self.users.extend(users);
    }

    /// `a` and `b` became friends (`on`) or stopped being friends: both lists change,
    /// and what each sees of the other.
    fn friendship(&mut self, a: UserId, b: UserId, on: bool, share: bool) {
        self.tell([a, b]);
        self.friendships.push(Friendship { a, b, on, share });
    }

    /// Tell everyone whose list changed, and show or hide new and former friends.
    pub fn announce(&self, state: &AppState) {
        changed(state, self.users.iter().copied());
        for f in &self.friendships {
            state.hub.friendship_changed(f.a, f.b, f.on, f.share);
        }
    }
}

/// Tell `users`' devices that speak friends that their lists changed.
pub(crate) fn changed(state: &AppState, users: impl IntoIterator<Item = UserId>) {
    for user in users {
        state
            .hub
            .send_to_user_as(user, &ServerFrame::FriendsChanged, Audience::Friends);
    }
}

/// Who can send `user` friend requests.
pub async fn requests_from(pool: &PgPool, user: UserId) -> Result<FriendRequestsFrom, AppError> {
    let from: String = sqlx::query_scalar("SELECT friend_requests_from FROM users WHERE id = $1")
        .bind(user.as_uuid())
        .fetch_one(pool)
        .await?;
    stored(&from)
}

/// `user` chooses who can send them requests. Requests already waiting stay.
pub async fn set_requests_from(
    pool: &PgPool,
    user: UserId,
    from: FriendRequestsFrom,
) -> Result<(), AppError> {
    if !yapp_domain::Known::is_known(&from) {
        return Err(AppError::InvalidRequest(
            "that choice isn't one this server knows".into(),
        ));
    }
    sqlx::query("UPDATE users SET friend_requests_from = $2 WHERE id = $1")
        .bind(user.as_uuid())
        .bind(from.as_str())
        .execute(pool)
        .await?;
    Ok(())
}

/// A stored choice; a CHECK keeps out anything else.
fn stored(from: &str) -> Result<FriendRequestsFrom, AppError> {
    FriendRequestsFrom::parse(from).ok_or_else(|| {
        AppError::Internal(anyhow::anyhow!(
            "unknown friend_requests_from stored: {from}"
        ))
    })
}

/// The two in a friendship row's order.
fn pair(a: UserId, b: UserId) -> (Uuid, Uuid) {
    let (a, b) = (a.as_uuid(), b.as_uuid());
    if a < b { (a, b) } else { (b, a) }
}

/// Hold `a` and `b` for the rest of `tx`, in a fixed order: two changes between the same
/// people (two requests crossing, an accept and a block) run one after the other, and the
/// caps can't be passed by changes at once.
async fn lock(tx: &mut PgConnection, a: UserId, b: UserId) -> Result<(), AppError> {
    let (lo, hi) = pair(a, b);
    sqlx::query("SELECT 1 FROM users WHERE id = ANY($1) ORDER BY id FOR NO KEY UPDATE")
        .bind([lo, hi].as_slice())
        .fetch_all(&mut *tx)
        .await?;
    Ok(())
}

async fn friends_of(tx: &mut PgConnection, user: UserId) -> Result<u32, AppError> {
    let n: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM friendships WHERE user_lo = $1) \
              + (SELECT count(*) FROM friendships WHERE user_hi = $1)",
    )
    .bind(user.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    Ok(u32::try_from(n).unwrap_or(u32::MAX))
}

/// Refused unless both `me` and `other` may have another friend.
async fn ensure_room(tx: &mut PgConnection, me: UserId, other: UserId) -> Result<(), AppError> {
    if friends_of(tx, me).await? >= MAX_FRIENDS {
        return Err(AppError::FriendsFull(
            "you have 1,000 friends, as many as anyone may: remove some first",
        ));
    }
    if friends_of(tx, other).await? >= MAX_FRIENDS {
        return Err(AppError::FriendsFull(
            "they have as many friends as anyone may",
        ));
    }
    Ok(())
}

/// `a` and `b` become friends: the friendship is stored, and the requests between them
/// go.
async fn befriend(tx: &mut PgConnection, a: UserId, b: UserId) -> Result<(), AppError> {
    let (lo, hi) = pair(a, b);
    sqlx::query(
        "INSERT INTO friendships (user_lo, user_hi) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(lo)
    .bind(hi)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM friend_requests WHERE (from_id = $1 AND to_id = $2) \
         OR (from_id = $2 AND to_id = $1)",
    )
    .bind(a.as_uuid())
    .bind(b.as_uuid())
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// The account a request names, if any. Whether it takes requests is read again under
/// the pair's lock ([`takes_from`]): an account can be emptied or close its setting
/// meanwhile.
async fn find(
    tx: &mut PgConnection,
    me: UserId,
    target: Target<'_>,
) -> Result<Option<UserId>, AppError> {
    let row: Option<Uuid> = match target {
        Target::Username(name) => {
            if name.len() > MAX_NAME_BYTES {
                return Ok(None);
            }
            // The unique index on lower(username): an exact match, never a pattern.
            sqlx::query_scalar("SELECT id FROM users WHERE lower(username) = lower($1)")
                .bind(name)
                .fetch_optional(&mut *tx)
                .await?
        }
        Target::User(id) => {
            // By id, only someone you could know exists: an id mustn't tell whether it's
            // taken.
            if id != me && !crate::profiles::can_see(tx, me, id).await? {
                return Err(AppError::NotFound);
            }
            sqlx::query_scalar("SELECT id FROM users WHERE id = $1")
                .bind(id.as_uuid())
                .fetch_optional(&mut *tx)
                .await?
        }
    };
    Ok(row.map(UserId::from_uuid))
}

/// Would `them` take a request from `me` now, and under what name: a person, not
/// deleted, whose setting lets `me` ask. Read under the pair's lock, so it's what the
/// request is stored against.
async fn takes_from(
    tx: &mut PgConnection,
    me: UserId,
    them: UserId,
) -> Result<Option<String>, AppError> {
    let row: Option<(bool, String, String)> = sqlx::query_as(
        "SELECT kind = 'person' AND deleted_at IS NULL, friend_requests_from, username \
         FROM users WHERE id = $1",
    )
    .bind(them.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let Some((person, from, username)) = row else {
        return Ok(None);
    };
    let takes = person
        && match stored(&from)? {
            FriendRequestsFrom::Everyone => true,
            FriendRequestsFrom::Workspaces => share_a_workspace(tx, me, them).await?,
            FriendRequestsFrom::Nobody | FriendRequestsFrom::Unknown => false,
        };
    Ok(takes.then_some(username))
}

/// Does `a`'s block of `b` exist?
async fn has_blocked(tx: &mut PgConnection, a: UserId, b: UserId) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM user_blocks WHERE blocker_id = $1 AND blocked_id = $2)",
    )
    .bind(a.as_uuid())
    .bind(b.as_uuid())
    .fetch_one(&mut *tx)
    .await?)
}

/// What the request from `from` to `to` is now, if anything.
struct Existing {
    live: bool,
    cooling: bool,
}

async fn existing(
    tx: &mut PgConnection,
    from: UserId,
    to: UserId,
) -> Result<Option<Existing>, AppError> {
    let row: Option<(bool, bool)> = sqlx::query_as(concat!(
        "SELECT ",
        live_request!("r"),
        ", coalesce(r.declined_at > now() - make_interval(days => $3), false) \
         FROM friend_requests r WHERE r.from_id = $1 AND r.to_id = $2 FOR UPDATE"
    ))
    .bind(from.as_uuid())
    .bind(to.as_uuid())
    .bind(FRIEND_REQUEST_COOL_DOWN_DAYS)
    .fetch_optional(&mut *tx)
    .await?;
    Ok(row.map(|(live, cooling)| Existing { live, cooling }))
}

/// `me` asks `target` to be friends. If they had asked `me`, this accepts theirs.
/// Counted against the `friend_requests` limit by the caller, before this looks anyone
/// up.
///
/// The order is what keeps names private: everything that tells an account exists (your
/// caps, a request of yours already waiting) comes after the checks that answer like a
/// name nobody has (no such account, a bot, a deleted one, a setting that refuses you).
pub async fn send(
    pool: &PgPool,
    me: UserId,
    target: Target<'_>,
) -> Result<(FriendRequestOutcome, Changed), AppError> {
    let mut tx = pool.begin().await?;
    let Some(them) = find(&mut tx, me, target).await? else {
        return Err(AppError::FriendRequestRefused);
    };
    if them == me {
        return Err(AppError::InvalidRequest(
            "you can't send yourself a friend request".into(),
        ));
    }
    lock(&mut tx, me, them).await?;
    // Your own block is yours to know: unblock first.
    if has_blocked(&mut tx, me, them).await? {
        return Err(AppError::YouBlockedThem);
    }
    let (lo, hi) = pair(me, them);
    let friends: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM friendships WHERE user_lo = $1 AND user_hi = $2)",
    )
    .bind(lo)
    .bind(hi)
    .fetch_one(&mut *tx)
    .await?;
    if friends {
        return Err(AppError::AlreadyFriends);
    }
    let mut changed = Changed::default();

    // They asked you (and still think so): saying yes back is consent both ways, whatever
    // became of theirs on your side. Unless a block stands between you: then this is
    // only a request, held back like any other.
    if existing(&mut tx, them, me).await?.is_some_and(|r| r.live)
        && !crate::blocks::any_between(&mut tx, me, &[them.as_uuid()]).await?
    {
        ensure_room(&mut tx, me, them).await?;
        let share = crate::presence::shares(&mut tx, me, them).await?;
        befriend(&mut tx, me, them).await?;
        tx.commit().await?;
        changed.friendship(me, them, true, share);
        return Ok((FriendRequestOutcome::Friends, changed));
    }

    // Their setting, then (below) a block: someone blocked gets the answer anyone else
    // the setting refuses gets, so a block can't be told from a closed setting, and
    // neither from a name nobody has.
    let Some(current_name) = takes_from(&mut tx, me, them).await? else {
        return Err(AppError::FriendRequestRefused);
    };
    let mine = existing(&mut tx, me, them).await?;
    // Asking again while it waits changes nothing, for anyone.
    if mine.as_ref().is_some_and(|r| r.live) {
        tx.commit().await?;
        return Ok((FriendRequestOutcome::Sent, changed));
    }
    if friends_of(&mut tx, me).await? >= MAX_FRIENDS {
        return Err(AppError::FriendsFull(
            "you have 1,000 friends, as many as anyone may: remove some first",
        ));
    }
    let out: i64 = sqlx::query_scalar(concat!(
        "SELECT count(*) FROM friend_requests r WHERE r.from_id = $1 AND ",
        live_request!("r")
    ))
    .bind(me.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    if out >= i64::from(MAX_OUTGOING_FRIEND_REQUESTS) {
        return Err(AppError::TooManyRequestsOut);
    }

    let waiting: i64 = sqlx::query_scalar(concat!(
        "SELECT count(*) FROM friend_requests r WHERE r.to_id = $1 AND r.state = 'pending' AND ",
        live_request!("r")
    ))
    .bind(them.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    let hidden = has_blocked(&mut tx, them, me).await?
        || mine.as_ref().is_some_and(|r| r.cooling)
        || waiting >= i64::from(MAX_INCOMING_FRIEND_REQUESTS);
    let state = if hidden { "hidden" } else { "pending" };
    // Your list shows the name you asked for, not theirs as it changes: asked by id, it's
    // the one they had (you could see them anyway).
    let asked_as = match target {
        Target::Username(name) => name.to_owned(),
        Target::User(_) => current_name,
    };
    // A cancelled or expired request of yours comes back as this one, keeping when its
    // recipient was last told and when they declined.
    let notify: bool = sqlx::query_scalar(
        "INSERT INTO friend_requests AS r (id, from_id, to_id, state, notified_at, asked_as) \
         VALUES ($6, $1, $2, $3, CASE WHEN $3 = 'pending' THEN now() END, $5) \
         ON CONFLICT (from_id, to_id) DO UPDATE SET state = $3, sent_at = now(), \
             withdrawn = false, asked_as = $5, \
             notified_at = CASE WHEN $3 = 'pending' AND (r.notified_at IS NULL \
                 OR r.notified_at <= now() - make_interval(days => $4)) \
                 THEN now() ELSE r.notified_at END \
         RETURNING r.notified_at IS NOT DISTINCT FROM now()",
    )
    .bind(me.as_uuid())
    .bind(them.as_uuid())
    .bind(state)
    .bind(FRIEND_REQUEST_NOTIFY_DAYS)
    .bind(asked_as)
    .bind(FriendRequestId::new().as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    changed.tell([me]);
    if notify {
        changed.tell([them]);
    }
    Ok((FriendRequestOutcome::Sent, changed))
}

async fn share_a_workspace(tx: &mut PgConnection, a: UserId, b: UserId) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM memberships a JOIN memberships b \
         ON b.workspace_id = a.workspace_id WHERE a.user_id = $1 AND b.user_id = $2)",
    )
    .bind(a.as_uuid())
    .bind(b.as_uuid())
    .fetch_one(&mut *tx)
    .await?)
}

/// Is `from`'s request waiting on `me`? Asked before the pair's lock, so answering a
/// request that isn't there can't hold anyone's row (and again under it, to act on).
async fn waiting_on(tx: &mut PgConnection, me: UserId, from: UserId) -> Result<bool, AppError> {
    if from == me {
        return Ok(false);
    }
    Ok(sqlx::query_scalar(concat!(
        "SELECT EXISTS (SELECT 1 FROM friend_requests r WHERE r.from_id = $1 AND r.to_id = $2 \
         AND r.state = 'pending' AND ",
        live_request!("r"),
        ")"
    ))
    .bind(from.as_uuid())
    .bind(me.as_uuid())
    .fetch_one(&mut *tx)
    .await?)
}

/// `me` accepts `from`'s request. Anything that isn't a request waiting on `me` is
/// `NotFound`.
pub async fn accept(pool: &PgPool, me: UserId, from: UserId) -> Result<Changed, AppError> {
    let mut tx = pool.begin().await?;
    if !waiting_on(&mut tx, me, from).await? {
        return Err(AppError::NotFound);
    }
    lock(&mut tx, me, from).await?;
    // A cancel, a decline or a block may have come first; a block hides a request as it
    // lands, and the check is for one racing it.
    if !waiting_on(&mut tx, me, from).await?
        || crate::blocks::any_between(&mut tx, me, &[from.as_uuid()]).await?
    {
        return Err(AppError::NotFound);
    }
    ensure_room(&mut tx, me, from).await?;
    let share = crate::presence::shares(&mut tx, me, from).await?;
    befriend(&mut tx, me, from).await?;
    tx.commit().await?;
    let mut changed = Changed::default();
    changed.friendship(me, from, true, share);
    Ok(changed)
}

/// `me` declines `from`'s request: it's listed nowhere from now on, their requests are
/// held back for 90 days, and they're never told. `NotFound` for anything that isn't a
/// request waiting on `me`.
pub async fn decline(pool: &PgPool, me: UserId, from: UserId) -> Result<Changed, AppError> {
    let mut tx = pool.begin().await?;
    decline_in(&mut tx, me, from).await?;
    tx.commit().await?;
    let mut changed = Changed::default();
    changed.tell([me]);
    Ok(changed)
}

/// [`decline`] in `tx`, returning when the request was sent (for a report of it).
pub(crate) async fn decline_in(
    tx: &mut PgConnection,
    me: UserId,
    from: UserId,
) -> Result<OffsetDateTime, AppError> {
    if !waiting_on(tx, me, from).await? {
        return Err(AppError::NotFound);
    }
    lock(tx, me, from).await?;
    sqlx::query_scalar(concat!(
        "UPDATE friend_requests r SET state = 'declined', declined_at = now() \
         WHERE r.from_id = $1 AND r.to_id = $2 AND r.state = 'pending' AND ",
        live_request!("r"),
        " RETURNING r.sent_at"
    ))
    .bind(from.as_uuid())
    .bind(me.as_uuid())
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AppError::NotFound)
}

/// `me` cancels their request `request`. It's kept, withdrawn, until it would have
/// expired, so asking again neither notifies them again within the week nor skips a
/// cool-down. `NotFound` for anything that isn't a live request of `me`'s.
pub async fn cancel(
    pool: &PgPool,
    me: UserId,
    request: FriendRequestId,
) -> Result<Changed, AppError> {
    let mut tx = pool.begin().await?;
    let to: Uuid = sqlx::query_scalar(concat!(
        "SELECT r.to_id FROM friend_requests r WHERE r.id = $1 AND r.from_id = $2 AND ",
        live_request!("r")
    ))
    .bind(request.as_uuid())
    .bind(me.as_uuid())
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AppError::NotFound)?;
    let to = UserId::from_uuid(to);
    lock(&mut tx, me, to).await?;
    let was: Option<String> = sqlx::query_scalar(concat!(
        "UPDATE friend_requests r SET withdrawn = true \
         WHERE r.id = $1 AND r.from_id = $2 AND ",
        live_request!("r"),
        " RETURNING r.state"
    ))
    .bind(request.as_uuid())
    .bind(me.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let was = was.ok_or(AppError::NotFound)?;
    tx.commit().await?;
    let mut changed = Changed::default();
    changed.tell([me]);
    // Only a request they could see leaves their list.
    if was == "pending" {
        changed.tell([to]);
    }
    Ok(changed)
}

/// `me` ends their friendship with `other`. `NotFound` if there's none.
pub async fn remove(pool: &PgPool, me: UserId, other: UserId) -> Result<Changed, AppError> {
    let mut tx = pool.begin().await?;
    lock(&mut tx, me, other).await?;
    let (lo, hi) = pair(me, other);
    let done = sqlx::query("DELETE FROM friendships WHERE user_lo = $1 AND user_hi = $2")
        .bind(lo)
        .bind(hi)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if done == 0 {
        return Err(AppError::NotFound);
    }
    let share = crate::presence::shares(&mut tx, me, other).await?;
    tx.commit().await?;
    let mut changed = Changed::default();
    changed.friendship(me, other, false, share);
    Ok(changed)
}

/// `blocker` is blocking `blocked`, in `tx`, the block's own transaction: their
/// friendship ends (both lists change, as on a removal), `blocker`'s request to them is
/// withdrawn, and theirs to `blocker` is held back (to its sender it's still "sent").
/// Under the pair's lock, so an accept that checked for a block before this one
/// landed is undone here. Unblocking restores none of it. Idempotent: a no-op where a
/// block already did it.
pub async fn blocked(
    tx: &mut PgConnection,
    blocker: UserId,
    blocked: UserId,
) -> Result<Changed, AppError> {
    lock(tx, blocker, blocked).await?;
    let mut changed = Changed::default();
    let (lo, hi) = pair(blocker, blocked);
    let ended = sqlx::query("DELETE FROM friendships WHERE user_lo = $1 AND user_hi = $2")
        .bind(lo)
        .bind(hi)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if ended > 0 {
        // The block already hid them from each other; the hub says nothing more.
        let share = crate::presence::shares(tx, blocker, blocked).await?;
        changed.friendship(blocker, blocked, false, share);
    }
    let withdrawn: Option<(String, bool)> = sqlx::query_as(concat!(
        "UPDATE friend_requests r SET withdrawn = true \
         WHERE r.from_id = $1 AND r.to_id = $2 AND NOT r.withdrawn \
         RETURNING r.state, ",
        recent!("r")
    ))
    .bind(blocker.as_uuid())
    .bind(blocked.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((state, live)) = withdrawn
        && live
    {
        changed.tell([blocker]);
        if state == "pending" {
            changed.tell([blocked]);
        }
    }
    let hid: Option<bool> = sqlx::query_scalar(concat!(
        "UPDATE friend_requests r SET state = 'hidden' \
         WHERE r.from_id = $1 AND r.to_id = $2 AND r.state = 'pending' \
         RETURNING ",
        live_request!("r")
    ))
    .bind(blocked.as_uuid())
    .bind(blocker.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    if hid == Some(true) {
        changed.tell([blocker]);
    }
    Ok(changed)
}

/// Someone in one of `me`'s lists, with the date that goes with them, and (for a request
/// `me` sent) whether `me` could see them anyway.
#[derive(sqlx::FromRow)]
struct Listed {
    id: Uuid,
    username: String,
    display_name: String,
    avatar_id: Option<Uuid>,
    bot: bool,
    at: OffsetDateTime,
    #[sqlx(default)]
    seen: bool,
}

/// A request `me` sent: its id, the name they asked for, and whom it went to.
#[derive(sqlx::FromRow)]
struct Sent {
    request: Uuid,
    asked_as: String,
    #[sqlx(flatten)]
    to: Listed,
}

impl Listed {
    fn user(self) -> yapp_protocol::http::UserDto {
        user_dto(
            self.id,
            self.username,
            self.display_name,
            self.avatar_id,
            self.bot,
        )
    }
}

/// `me`'s friends by username, the requests waiting on them and those they sent, newest
/// first.
pub async fn list(pool: &PgPool, me: UserId) -> Result<FriendsResponse, AppError> {
    let friends: Vec<Listed> = sqlx::query_as(
        "SELECT u.id, u.username, u.display_name, u.avatar_id, u.kind = 'bot' AS bot, \
             f.created_at AS at \
         FROM friendships f \
         JOIN users u ON u.id = CASE WHEN f.user_lo = $1 THEN f.user_hi ELSE f.user_lo END \
         WHERE f.user_lo = $1 OR f.user_hi = $1 ORDER BY lower(u.username)",
    )
    .bind(me.as_uuid())
    .fetch_all(pool)
    .await?;
    let incoming: Vec<Listed> = sqlx::query_as(concat!(
        "SELECT u.id, u.username, u.display_name, u.avatar_id, u.kind = 'bot' AS bot, \
             r.sent_at AS at \
         FROM friend_requests r JOIN users u ON u.id = r.from_id \
         WHERE r.to_id = $1 AND r.state = 'pending' AND ",
        live_request!("r"),
        " ORDER BY r.sent_at DESC, u.id"
    ))
    .bind(me.as_uuid())
    .fetch_all(pool)
    .await?;
    let outgoing: Vec<Sent> = sqlx::query_as(concat!(
        "SELECT u.id, u.username, u.display_name, u.avatar_id, u.kind = 'bot' AS bot, \
             r.sent_at AS at, r.id AS request, r.asked_as, ",
        crate::profiles::visible!("$1", "u.id"),
        " AS seen FROM friend_requests r JOIN users u ON u.id = r.to_id \
         WHERE r.from_id = $1 AND ",
        live_request!("r"),
        " ORDER BY r.sent_at DESC, u.id"
    ))
    .bind(me.as_uuid())
    .fetch_all(pool)
    .await?;
    Ok(FriendsResponse {
        friends: friends
            .into_iter()
            .map(|f| FriendDto {
                since: f.at,
                user: f.user(),
            })
            .collect(),
        incoming: incoming
            .into_iter()
            .map(|r| IncomingFriendRequestDto {
                sent_at: r.at,
                user: r.user(),
            })
            .collect(),
        outgoing: outgoing
            .into_iter()
            .map(|r| OutgoingFriendRequestDto {
                id: FriendRequestId::from_uuid(r.request),
                username: r.asked_as,
                sent_at: r.to.at,
                user_id: r.to.seen.then(|| UserId::from_uuid(r.to.id)),
                user: r.to.seen.then(|| r.to.user()),
            })
            .collect(),
    })
}

/// Delete requests past their 30 days, except declined ones still in their cool-down.
/// Lists leave expired requests out already; this only forgets them.
pub async fn sweep(pool: &PgPool) -> Result<u64, AppError> {
    Ok(sqlx::query(concat!(
        "DELETE FROM friend_requests r WHERE NOT ",
        recent!("r"),
        " AND (r.declined_at IS NULL OR r.declined_at <= now() - make_interval(days => $1))"
    ))
    .bind(FRIEND_REQUEST_COOL_DOWN_DAYS)
    .execute(pool)
    .await?
    .rows_affected())
}

/// How often expired requests are swept.
const SWEEP_EVERY: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// Sweep expired requests now and then every hour, until shutdown.
pub fn spawn_sweeper(state: AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(SWEEP_EVERY);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = state.shutdown.cancelled() => return,
            }
            match sweep(&state.pool).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(swept = n, "forgot expired friend requests"),
                Err(e) => tracing::warn!(error = %e, "sweeping friend requests failed"),
            }
        }
    });
}

/// `user`'s friends and requests, as their export lists them. A request they sent shows
/// only as sent, with its date: its state would tell them they were declined or
/// blocked. Requests held back from them aren't listed: they'd tell who tried while
/// blocked.
#[derive(Debug, Serialize)]
pub(crate) struct Exported {
    friends: Vec<ExportedFriend>,
    incoming: Vec<ExportedRequest>,
    declined: Vec<ExportedDecline>,
    outgoing: Vec<ExportedRequest>,
}

#[derive(Debug, Serialize)]
struct ExportedFriend {
    username: String,
    #[serde(with = "time::serde::rfc3339")]
    since: OffsetDateTime,
}

#[derive(Debug, Serialize)]
struct ExportedRequest {
    username: String,
    #[serde(with = "time::serde::rfc3339")]
    sent_at: OffsetDateTime,
}

#[derive(Debug, Serialize)]
struct ExportedDecline {
    username: String,
    #[serde(with = "time::serde::rfc3339")]
    declined_at: OffsetDateTime,
}

pub(crate) async fn exported(pool: &PgPool, user: UserId) -> Result<Exported, AppError> {
    let list = list(pool, user).await?;
    let declined: Vec<(String, OffsetDateTime)> = sqlx::query_as(
        "SELECT u.username, r.declined_at FROM friend_requests r \
         JOIN users u ON u.id = r.from_id \
         WHERE r.to_id = $1 AND r.state = 'declined' ORDER BY r.declined_at DESC",
    )
    .bind(user.as_uuid())
    .fetch_all(pool)
    .await?;
    Ok(Exported {
        friends: list
            .friends
            .into_iter()
            .map(|f| ExportedFriend {
                username: f.user.username,
                since: f.since,
            })
            .collect(),
        incoming: list
            .incoming
            .into_iter()
            .map(|r| ExportedRequest {
                username: r.user.username,
                sent_at: r.sent_at,
            })
            .collect(),
        declined: declined
            .into_iter()
            .map(|(username, declined_at)| ExportedDecline {
                username,
                declined_at,
            })
            .collect(),
        outgoing: list
            .outgoing
            .into_iter()
            .map(|r| ExportedRequest {
                username: r.username,
                sent_at: r.sent_at,
            })
            .collect(),
    })
}

/// `user`'s account is being emptied, in `tx`: their friendships and requests both ways
/// go. Returns who to tell, once it commits: their friends, and everyone whose list
/// showed a request to or from them.
pub(crate) async fn forget(tx: &mut PgConnection, user: UserId) -> Result<Vec<UserId>, AppError> {
    let ex_friends: Vec<Uuid> = sqlx::query_scalar(
        "DELETE FROM friendships WHERE user_lo = $1 OR user_hi = $1 \
         RETURNING CASE WHEN user_lo = $1 THEN user_hi ELSE user_lo END",
    )
    .bind(user.as_uuid())
    .fetch_all(&mut *tx)
    .await?;
    // Senders see their live requests as sent, whatever their state; recipients only
    // the pending ones.
    let listed: Vec<Uuid> = sqlx::query_scalar(concat!(
        "DELETE FROM friend_requests r WHERE r.from_id = $1 OR r.to_id = $1 \
         RETURNING CASE WHEN r.to_id = $1 AND ",
        live_request!("r"),
        " THEN r.from_id \
              WHEN r.from_id = $1 AND r.state = 'pending' AND ",
        live_request!("r"),
        " THEN r.to_id END"
    ))
    .bind(user.as_uuid())
    .fetch_all(&mut *tx)
    .await
    .map(|ids: Vec<Option<Uuid>>| ids.into_iter().flatten().collect())?;
    let told: BTreeSet<Uuid> = ex_friends.into_iter().chain(listed).collect();
    Ok(told.into_iter().map(UserId::from_uuid).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_live_request_is_one_sent_in_the_last_30_days() {
        let days = yapp_domain::FRIEND_REQUEST_DAYS;
        assert!(recent!("r").contains(&format!("interval '{days} days'")));
        assert!(live_request!("r").contains(recent!("r")));
    }

    #[test]
    fn a_pair_is_stored_low_then_high() {
        let (a, b) = (UserId::new(), UserId::new());
        assert_eq!(pair(a, b), pair(b, a));
        let (lo, hi) = pair(a, b);
        assert!(lo < hi);
    }
}
