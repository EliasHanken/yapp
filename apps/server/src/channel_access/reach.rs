//! What a change to roles does to who reads what: the private channels a role opens, for the
//! people it's about, before and after. Asked of the one rule ([`authz::readable_predicate!`]),
//! so a ban or another way in counts as it does everywhere.
//!
//! [`authz::readable_predicate!`]: crate::authz

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use yapp_domain::{ChannelId, Role, RoleId, UserId, WorkspaceId};

use crate::app::AppState;
use crate::apps::panels::jobs;
use crate::authz;
use crate::channel_events;
use crate::error::AppError;
use crate::inbox;

/// Of the channels a role opens in a workspace, which each of `people` read then.
pub(crate) struct Reach {
    people: Vec<Uuid>,
    channels: Vec<Uuid>,
    read: BTreeSet<(Uuid, Uuid)>,
}

impl Reach {
    /// As it is now, before the change `tx` is about to make.
    pub(crate) async fn of(
        tx: &mut PgConnection,
        workspace: WorkspaceId,
        people: &[UserId],
    ) -> Result<Reach, AppError> {
        let channels: Vec<Uuid> = sqlx::query_scalar(
            "SELECT DISTINCT channel_id FROM channel_roles WHERE workspace_id = $1 AND use = 'see'",
        )
        .bind(workspace.as_uuid())
        .fetch_all(&mut *tx)
        .await?;
        let people: Vec<Uuid> = people.iter().map(|p| p.as_uuid()).collect();
        let read = reading(tx, &people, &channels).await?;
        Ok(Reach {
            people,
            channels,
            read,
        })
    }

    /// What the change `tx` made did to it.
    pub(crate) async fn moved(self, tx: &mut PgConnection) -> Result<Moved, AppError> {
        let after = reading(tx, &self.people, &self.channels).await?;
        let moved = Moved {
            gained: grouped(after.difference(&self.read)),
            lost: grouped(self.read.difference(&after)),
        };
        for (people, channels) in &moved.lost {
            jobs::left(tx, people, channels).await?;
        }
        Ok(moved)
    }
}

async fn reading(
    tx: &mut PgConnection,
    people: &[Uuid],
    channels: &[Uuid],
) -> Result<BTreeSet<(Uuid, Uuid)>, AppError> {
    if people.is_empty() || channels.is_empty() {
        return Ok(BTreeSet::new());
    }
    const SQL: &str = concat!(
        "SELECT p.id, c.id FROM unnest($1::uuid[]) AS p(id) CROSS JOIN channels c \
         WHERE c.id = ANY($2) AND ",
        authz::readable_predicate!("p.id")
    );
    let pairs: Vec<(Uuid, Uuid)> = sqlx::query_as(SQL)
        .bind(people)
        .bind(channels)
        .fetch_all(tx)
        .await?;
    Ok(pairs.into_iter().collect())
}

/// People, and the channels they all came to read, or no longer do.
type Groups = Vec<(Vec<UserId>, Vec<ChannelId>)>;

/// The pairs, by person first, as those who have the same channels.
fn grouped<'a>(pairs: impl Iterator<Item = &'a (Uuid, Uuid)>) -> Groups {
    let mut of_each: BTreeMap<Uuid, Vec<ChannelId>> = BTreeMap::new();
    for (user, channel) in pairs {
        let channels = of_each.entry(*user).or_default();
        channels.push(ChannelId::from_uuid(*channel));
    }
    let mut groups: BTreeMap<Vec<ChannelId>, Vec<UserId>> = BTreeMap::new();
    for (user, channels) in of_each {
        groups
            .entry(channels)
            .or_default()
            .push(UserId::from_uuid(user));
    }
    groups.into_iter().map(|(c, u)| (u, c)).collect()
}

/// Who came to read which channels, and who no longer does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Moved {
    gained: Groups,
    lost: Groups,
}

impl Moved {
    pub(crate) fn in_one(channel: ChannelId, gained: Vec<UserId>, lost: Vec<UserId>) -> Moved {
        let group = |users: Vec<UserId>| match users.is_empty() {
            true => Vec::new(),
            false => vec![(users, vec![channel])],
        };
        Moved {
            gained: group(gained),
            lost: group(lost),
        }
    }

    /// Make it count at once in open apps: for those it's about, and for the others in those
    /// channels. `as_of` was taken before the change.
    pub(crate) async fn take_hold(&self, state: &AppState, as_of: Instant) {
        self.for_them(state, as_of).await;
        self.for_the_others(state).await;
    }

    /// What someone lost is cut from their connections and they leave its call; what they
    /// gained is in their list.
    pub(super) async fn for_them(&self, state: &AppState, as_of: Instant) {
        for (users, channels) in &self.lost {
            state.hub.channels_lost(users, channels);
            // For one who was joining its call, or a game there, meanwhile.
            state.recheck_seats(users).await;
        }
        for (users, channels) in &self.gained {
            state.access_grew(users, channels, as_of);
        }
        for (users, _) in self.groups() {
            inbox::announce(state, users);
        }
    }

    /// Who reads the channels is others than before, for those who read them before and after:
    /// their apps ask for the lists of people again, and hear who's going to what's ahead.
    pub(crate) async fn for_the_others(&self, state: &AppState) {
        self.count_events(state).await;
        match self.others(&state.pool).await {
            Ok(others) => state.hub.directory_changed_in_turns(others),
            Err(e) => tracing::warn!(error = %e, "telling who reads a channel now failed"),
        }
    }

    pub(super) async fn count_events(&self, state: &AppState) {
        for (users, channels) in self.groups() {
            channel_events::count_again(state, users, channels).await;
        }
    }

    async fn others(&self, pool: &PgPool) -> Result<Vec<UserId>, AppError> {
        let channels: BTreeSet<ChannelId> = self.groups().flat_map(|(_, c)| c).copied().collect();
        let mut others = BTreeSet::new();
        if !channels.is_empty() {
            let mut conn = pool.acquire().await?;
            for channel in channels {
                others.extend(authz::readers_of(&mut conn, channel).await?);
            }
        }
        others.retain(|user| !self.tells(*user));
        Ok(others.into_iter().collect())
    }

    fn groups(&self) -> impl Iterator<Item = &(Vec<UserId>, Vec<ChannelId>)> {
        self.lost.iter().chain(&self.gained)
    }

    /// Whether `user` hears of it by [`Self::take_hold`].
    pub(crate) fn tells(&self, user: UserId) -> bool {
        self.groups().any(|(users, _)| users.contains(&user))
    }
}

/// `actor` may give the role `id`: not one that opens a private channel they can't read, or
/// managing roles would be a way into every one of them, for oneself or someone else.
pub(crate) async fn ensure_opens_nothing_unseen(
    tx: &mut PgConnection,
    actor: UserId,
    id: RoleId,
) -> Result<(), AppError> {
    match opening_unseen(tx, actor, &[id.as_uuid()]).await?.is_empty() {
        true => Ok(()),
        false => Err(AppError::Conflict(
            "this role opens a private channel you aren't in: someone in it has to give it",
        )),
    }
}

/// As [`ensure_opens_nothing_unseen`], for the built-in roles that come with going `from`
/// one membership role `to` another in `workspace`.
pub(crate) async fn ensure_setting_opens_nothing_unseen(
    tx: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    (from, to): (Role, Role),
) -> Result<(), AppError> {
    let newly: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM workspace_roles WHERE workspace_id = $1 \
         AND $3 = ANY(held_by) AND NOT $2 = ANY(held_by)",
    )
    .bind(workspace.as_uuid())
    .bind(from.as_str())
    .bind(to.as_str())
    .fetch_all(&mut *tx)
    .await?;
    match opening_unseen(tx, actor, &newly).await?.is_empty() {
        true => Ok(()),
        false => Err(AppError::Conflict(
            "that role opens a private channel you aren't in: someone in it has to take the \
             role off it first",
        )),
    }
}

/// Those of `roles` that open a private channel `viewer` can't read.
pub(crate) async fn opening_unseen(
    conn: &mut PgConnection,
    viewer: UserId,
    roles: &[Uuid],
) -> Result<BTreeSet<Uuid>, AppError> {
    const SQL: &str = concat!(
        "SELECT DISTINCT o.role_id FROM channel_roles o JOIN channels c ON c.id = o.channel_id \
         WHERE o.role_id = ANY($2) AND o.use = 'see' AND NOT ",
        authz::readable_predicate!("$1")
    );
    let found: Vec<Uuid> = sqlx::query_scalar(SQL)
        .bind(viewer.as_uuid())
        .bind(roles)
        .fetch_all(conn)
        .await?;
    Ok(found.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_with_the_same_channels_are_told_together() {
        let [ann, bo, cy] = [1, 2, 3].map(Uuid::from_u128);
        let [plans, notes] = [8, 9].map(Uuid::from_u128);
        let pairs = [(ann, plans), (bo, plans), (cy, plans), (cy, notes)];
        let id = ChannelId::from_uuid;
        assert_eq!(
            grouped(pairs.iter()),
            [
                (
                    vec![UserId::from_uuid(ann), UserId::from_uuid(bo)],
                    vec![id(plans)]
                ),
                (vec![UserId::from_uuid(cy)], vec![id(plans), id(notes)]),
            ]
        );
    }
}
