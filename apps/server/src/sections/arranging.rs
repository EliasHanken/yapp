//! A workspace's channels and sections, put in order in one step (`sections.arrange.v1`): every
//! move the routes for one thing at a time make, in one transaction, or none of them.
//!
//! - It's refused once what its maker sees isn't what they began from, so that nobody's work
//!   is undone unseen.
//! - As few channels move as can be, each as by [`super::place_channel`]: before one its maker
//!   sees. So channels they can't see keep their places, and only those who read one that
//!   moved are told (T110). Nothing here says that there are others: what's named and isn't
//!   among those they see is answered the same, whether or not it's there.

use std::collections::{BTreeMap, BTreeSet};

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;
use yapp_domain::{ChannelId, Power, SectionId, UserId, WorkspaceId};
use yapp_protocol::sections::{
    ArrangeRequest, ArrangedChannel, ListedOrder, MAX_SECTIONS, SectionDto,
};

use super::{moved, put_channels_in_order, put_sections_in_order, who_sees};
use crate::error::AppError;
use crate::standing;
use crate::workspaces::MAX_CHANNELS;

const CHANGED: AppError = AppError::Conflict(
    "the channels here changed since you began: look at them again, nothing was saved",
);

fn refused(why: impl Into<String>) -> AppError {
    AppError::InvalidRequest(why.into())
}

/// Every list of channels in `req`, those in no section first.
fn groups(req: &ArrangeRequest) -> Vec<&[ArrangedChannel]> {
    let sections = req.sections.iter().map(|s| s.channels.as_slice());
    std::iter::once(req.channels.as_slice())
        .chain(sections)
        .collect()
}

/// `req` names no more than there can be, before anything is looked up.
pub(super) fn ensure_fits(req: &ArrangeRequest) -> Result<(), AppError> {
    let channels: usize = groups(req).iter().map(|g| g.len()).sum();
    match channels > MAX_CHANNELS as usize || req.sections.len() > MAX_SECTIONS {
        true => Err(refused(format!(
            "a workspace can have at most {MAX_CHANNELS} channels and {MAX_SECTIONS} sections"
        ))),
        false => Ok(()),
    }
}

/// What there is before the change.
struct Now {
    /// As its maker sees it.
    listed: ListedOrder,
    /// Every channel by section, in order, whoever sees it.
    order: BTreeMap<Option<Uuid>, Vec<Uuid>>,
    /// Those its maker sees.
    seen: BTreeSet<Uuid>,
}

impl Now {
    async fn of(
        conn: &mut PgConnection,
        viewer: UserId,
        workspace: WorkspaceId,
    ) -> Result<Now, AppError> {
        let rows: Vec<(Uuid, Option<Uuid>, bool)> = sqlx::query_as(concat!(
            "SELECT c.id, p.section_id, (",
            crate::authz::readable_predicate!("$2"),
            ") IS TRUE FROM channels c LEFT JOIN channel_places p ON p.channel_id = c.id \
             WHERE c.workspace_id = $1 AND NOT c.is_room \
             ORDER BY p.position NULLS LAST, c.created_at, c.name",
        ))
        .bind(workspace.as_uuid())
        .bind(viewer.as_uuid())
        .fetch_all(&mut *conn)
        .await?;
        let sections: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT id, name FROM channel_sections WHERE workspace_id = $1 ORDER BY position, id",
        )
        .bind(workspace.as_uuid())
        .fetch_all(conn)
        .await?;
        let theirs = |section: Option<Uuid>| {
            let here = rows.iter().filter(move |r| r.1 == section && r.2);
            here.map(|r| ChannelId::from_uuid(r.0)).collect()
        };
        // Who manages channels is listed every section, empty or not.
        let sections = sections.into_iter().map(|(id, name)| SectionDto {
            id: SectionId::from_uuid(id),
            name,
            channels: theirs(Some(id)),
        });
        let listed = ListedOrder {
            channels: theirs(None),
            sections: sections.collect(),
        };
        let mut order: BTreeMap<_, Vec<Uuid>> = BTreeMap::new();
        for (id, section, _) in &rows {
            order.entry(*section).or_default().push(*id);
        }
        Ok(Now {
            listed,
            order,
            seen: rows.iter().filter(|r| r.2).map(|r| r.0).collect(),
        })
    }

    /// `req` says where each channel and section its maker sees goes, once.
    fn ensure_all_of(&self, req: &ArrangeRequest) -> Result<(), AppError> {
        let ids = groups(req).into_iter().flatten();
        let mut named: Vec<Uuid> = ids.map(|ArrangedChannel::Id(id)| id.as_uuid()).collect();
        let mut sections: Vec<_> = req.sections.iter().map(|s| s.id).collect();
        let mut listed: Vec<_> = self.listed.sections.iter().map(|s| s.id).collect();
        named.sort_unstable();
        sections.sort_unstable();
        listed.sort_unstable();
        match named.iter().eq(&self.seen) && sections == listed {
            true => Ok(()),
            false => Err(refused(
                "say once where each section and channel you see goes: none is deleted this way",
            )),
        }
    }
}

/// Arrange `workspace` as `req` says, as `actor`: all of it or nothing. Returns whose list
/// changed.
pub(super) async fn save(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    req: &ArrangeRequest,
) -> Result<Vec<UserId>, AppError> {
    let mut tx = pool.begin().await?;
    standing::take_turn(&mut tx, actor, workspace, Power::ManageChannels).await?;
    let now = Now::of(&mut tx, actor, workspace).await?;
    if now.listed != req.from {
        return Err(CHANGED);
    }
    now.ensure_all_of(req)?;
    let changed_sections = put_sections(&mut tx, &now, req).await?;
    let sections = req.sections.iter().map(|s| Some(s.id));
    let mut changed = Vec::new();
    for (section, channels) in std::iter::once(None).chain(sections).zip(groups(req)) {
        let ids = channels.iter().map(|ArrangedChannel::Id(id)| id.as_uuid());
        let ids: Vec<Uuid> = ids.collect();
        changed.extend(put_channels(&mut tx, &now, section, &ids).await?);
        log_moves(&mut tx, (workspace, actor), &now, section, &ids).await?;
    }
    if changed.is_empty() && changed_sections.is_empty() {
        return Ok(Vec::new());
    }
    let told = who_sees(&mut tx, workspace, &changed, &changed_sections).await?;
    tx.commit().await?;
    Ok(told)
}

/// Put the sections in the order `req` has. Returns those that moved.
async fn put_sections(
    tx: &mut PgConnection,
    now: &Now,
    req: &ArrangeRequest,
) -> Result<Vec<Uuid>, AppError> {
    let was: Vec<Uuid> = now.listed.sections.iter().map(|s| s.id.as_uuid()).collect();
    let order: Vec<Uuid> = req.sections.iter().map(|s| s.id.as_uuid()).collect();
    let moving = to_move(&was, &order);
    if !moving.is_empty() {
        put_sections_in_order(tx, &order).await?;
    }
    Ok(moving.into_iter().collect())
}

/// Have `section` hold `wanted`, in that order, among those the maker can't see. Returns those
/// that moved.
async fn put_channels(
    tx: &mut PgConnection,
    now: &Now,
    section: Option<SectionId>,
    wanted: &[Uuid],
) -> Result<BTreeSet<Uuid>, AppError> {
    let here = now.order.get(&section.map(|s| s.as_uuid()));
    let mut here = here.cloned().unwrap_or_default();
    // What goes elsewhere leaves; what its maker can't see stays.
    here.retain(|id| !now.seen.contains(id) || wanted.contains(id));
    let moving = to_move(&here, wanted);
    // From the last, so that the one each goes before is in its place.
    let mut before = None;
    for id in wanted.iter().rev() {
        if moving.contains(id) {
            here = moved(&here, *id, before).ok_or(AppError::NotFound)?;
        }
        before = Some(*id);
    }
    if !moving.is_empty() {
        put_channels_in_order(tx, section, &here).await?;
    }
    Ok(moving)
}

/// Say in the audit log which of `channels`, now in the section `to`, came from another.
async fn log_moves(
    tx: &mut PgConnection,
    by: (WorkspaceId, UserId),
    now: &Now,
    to: Option<SectionId>,
    channels: &[Uuid],
) -> Result<(), AppError> {
    let sections = &now.listed.sections;
    let name = sections.iter().find(|s| Some(s.id) == to);
    let name = name.map(|s| s.name.as_str());
    for id in channels.iter().filter(|id| now.seen.contains(id)) {
        let channel = ChannelId::from_uuid(*id);
        let from = sections.iter().find(|s| s.channels.contains(&channel));
        if from.map(|s| s.id) != to {
            let from = from.map(|s| s.name.as_str());
            super::log_move(tx, by, channel, from, name).await?;
        }
    }
    Ok(())
}

/// Of `wanted`, as few as can be to move for those of `now` to be in that order, and all that
/// aren't in `now`.
fn to_move(now: &[Uuid], wanted: &[Uuid]) -> BTreeSet<Uuid> {
    let at: BTreeMap<Uuid, usize> = now.iter().enumerate().map(|(n, id)| (*id, n)).collect();
    let there: Vec<(usize, Uuid)> =
        (wanted.iter().filter_map(|id| Some((*at.get(id)?, *id)))).collect();
    // The longest run that is in order already stays: for each, how long the one that ends
    // with it is, and the one before it there.
    let mut runs: Vec<(usize, Option<usize>)> = Vec::new();
    for (n, (place, _)) in there.iter().enumerate() {
        let earlier = (0..n).filter(|e| there[*e].0 < *place);
        let best = earlier.max_by_key(|e| runs[*e].0);
        runs.push((best.map_or(1, |e| runs[e].0 + 1), best));
    }
    let mut moving: BTreeSet<Uuid> = wanted.iter().copied().collect();
    let mut stays = (0..runs.len()).max_by_key(|n| runs[*n].0);
    while let Some(n) = stays {
        moving.remove(&there[n].1);
        stays = runs[n].1;
    }
    moving
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_few_move_as_can_be() {
        let [a, b, c, d, new] = std::array::from_fn(|n| Uuid::from_u128(n as u128));
        let moving = |now: &[Uuid], wanted: &[Uuid]| Vec::from_iter(to_move(now, wanted));
        assert_eq!(moving(&[a, b, c, d], &[a, b, c, d]), []);
        assert_eq!(moving(&[a, b, c, d], &[d, a, b, c]), [d]);
        assert_eq!(moving(&[a, b, c, d], &[b, c, d, a]), [a]);
        assert_eq!(moving(&[a, b, c, d], &[a, new, b, c, d]), [new]);
        assert_eq!(
            moving(&[a, b, c, d], &[a, d]),
            [],
            "the rest went elsewhere"
        );
        assert_eq!(moving(&[a, b, c, d], &[c, d, a, b]).len(), 2);
        assert_eq!(moving(&[], &[a]), [a]);
    }
}
