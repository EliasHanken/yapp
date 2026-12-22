//! Where someone stands in a workspace now: what they may do there and how high they
//! stand ([`yapp_domain::Standing`]), and whether they're timed out. Every check of a
//! workspace [`Power`] comes here, so none can forget the time-out (T66): [`ensure_may`]
//! for doing something, [`ensure_may_view`] for looking at what only those with the power
//! see. Nothing else reads a role, except where a query has to: those use this module's
//! macros, which say the same.
//!
//! Acting in a channel (posting, reacting, voting, speaking) is [`crate::peace::Gate`]'s.

use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{Level, Power, Role, UserId, WorkspaceId};

use crate::error::AppError;
use crate::peace::timed_out_until;
use crate::workspaces::role_of;

/// SQL predicate over the `memberships` row `$m`: they may invite people
/// ([`Power::ManageInvites`]) and manage apps ([`Power::ManageApps`]), the powers queries
/// ask about.
macro_rules! invites_and_manages_apps {
    ($m:literal) => {
        concat!($m, ".role IN ('owner', 'admin')")
    };
}
pub(crate) use invites_and_manages_apps;

/// SQL predicate over the `memberships` row `$m`: they're staff or above
/// ([`Level::Staff`]).
macro_rules! is_staff {
    ($m:literal) => {
        concat!($m, ".role <> 'member'")
    };
}
pub(crate) use is_staff;

/// SQL predicate over the `memberships` row `$m`: they work reports
/// ([`Power::WorkReports`]) and stand below the admins.
macro_rules! works_reports_below_admins {
    ($m:literal) => {
        concat!($m, ".role = 'moderator'")
    };
}
pub(crate) use works_reports_below_admins;

/// A member's standing in one workspace, now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Standing {
    who: yapp_domain::Standing,
    timed_out_until: Option<OffsetDateTime>,
}

impl Standing {
    /// `user`'s standing in `workspace`: `NotFound` outside it, where it doesn't exist.
    pub(crate) async fn of(
        db: &mut PgConnection,
        user: UserId,
        workspace: WorkspaceId,
    ) -> Result<Standing, AppError> {
        let role = role_of(&mut *db, user, workspace).await?;
        Ok(Standing {
            who: yapp_domain::Standing::new(role.ok_or(AppError::NotFound)?),
            timed_out_until: timed_out_until(db, user, workspace).await?,
        })
    }

    /// What they may do there and how high they stand, timed out or not.
    pub(crate) fn who(&self) -> &yapp_domain::Standing {
        &self.who
    }

    pub(crate) fn level(&self) -> Level {
        self.who.level()
    }

    /// `TimedOut` while they are timed out.
    pub(crate) fn may_act(&self) -> Result<(), AppError> {
        match self.timed_out_until {
            Some(until) => Err(AppError::TimedOut(until)),
            None => Ok(()),
        }
    }

    /// They may use `power` now: `Forbidden` without it, `TimedOut` while timed out.
    pub(crate) fn may(&self, power: Power) -> Result<(), AppError> {
        self.holds(power)?;
        self.may_act()
    }

    /// [`Self::may`] on someone standing at `target` (`None`: not a member).
    pub(crate) fn may_on(&self, power: Power, target: Option<Level>) -> Result<(), AppError> {
        if !self.who.may_on(power, target) {
            return Err(AppError::Forbidden);
        }
        self.may_act()
    }

    /// They have `power`, timed out or not.
    fn holds(&self, power: Power) -> Result<(), AppError> {
        match self.who.may(power) {
            true => Ok(()),
            false => Err(AppError::Forbidden),
        }
    }
}

/// How high `user` stands in `workspace`, if they are a member.
pub(crate) async fn level_of(
    db: &mut PgConnection,
    user: UserId,
    workspace: WorkspaceId,
) -> Result<Option<Level>, AppError> {
    Ok(role_of(db, user, workspace).await?.map(Role::level))
}

/// Every member of `workspace` who has `power`, timed out or not, and their standing.
pub(crate) async fn holders(
    pool: &PgPool,
    workspace: WorkspaceId,
    power: Power,
) -> Result<Vec<(UserId, yapp_domain::Standing)>, AppError> {
    let rows: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT user_id, role FROM memberships WHERE workspace_id = $1")
            .bind(workspace.as_uuid())
            .fetch_all(pool)
            .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(user, role)| {
            let who = yapp_domain::Standing::new(Role::parse(&role)?);
            who.may(power).then(|| (UserId::from_uuid(user), who))
        })
        .collect())
}

/// The workspaces where `user` has `power`, timed out or not, and their standing there.
pub(crate) async fn held_by(
    pool: &PgPool,
    user: UserId,
    power: Power,
) -> Result<Vec<(WorkspaceId, yapp_domain::Standing)>, AppError> {
    let rows: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT workspace_id, role FROM memberships WHERE user_id = $1")
            .bind(user.as_uuid())
            .fetch_all(pool)
            .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(workspace, role)| {
            let who = yapp_domain::Standing::new(Role::parse(&role)?);
            who.may(power)
                .then(|| (WorkspaceId::from_uuid(workspace), who))
        })
        .collect())
}

/// `actor` may use `power` in `workspace` now, and their standing there: `NotFound` to
/// outsiders, `Forbidden` to members without it, `TimedOut` while they're timed out.
pub(crate) async fn ensure_may(
    db: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    power: Power,
) -> Result<Standing, AppError> {
    let standing = Standing::of(db, actor, workspace).await?;
    standing.may(power)?;
    Ok(standing)
}

/// `actor` may see what `power` manages in `workspace`, which a time-out leaves them:
/// for reads only. Anything that changes something asks [`ensure_may`].
pub(crate) async fn ensure_may_view(
    db: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    power: Power,
) -> Result<Standing, AppError> {
    let standing = Standing::of(db, actor, workspace).await?;
    standing.holds(power)?;
    Ok(standing)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn standing(role: Role, timed_out: bool) -> Standing {
        Standing {
            who: yapp_domain::Standing::new(role),
            timed_out_until: timed_out.then_some(OffsetDateTime::UNIX_EPOCH),
        }
    }

    #[test]
    fn a_time_out_leaves_the_role_but_nothing_to_do_with_it() {
        let power = Power::RemoveMember;
        for role in [Role::Moderator, Role::Admin] {
            let (free, held) = (standing(role, false), standing(role, true));
            assert!(free.may(power).is_ok() && free.may_on(power, Some(Level::Member)).is_ok());
            assert!(matches!(held.may(power), Err(AppError::TimedOut(_))));
            assert!(matches!(
                held.may_on(power, Some(Level::Member)),
                Err(AppError::TimedOut(_))
            ));
            assert!(held.holds(power).is_ok(), "they still see what it manages");
        }
    }

    #[test]
    fn without_the_power_the_time_out_isnt_the_reason() {
        for timed_out in [false, true] {
            let member = standing(Role::Member, timed_out);
            assert!(matches!(
                member.may(Power::ManageChannels),
                Err(AppError::Forbidden)
            ));
            let moderator = standing(Role::Moderator, timed_out);
            assert!(matches!(
                moderator.may_on(Power::BanMember, Some(Level::Admin)),
                Err(AppError::Forbidden)
            ));
        }
    }

    /// The roles written into queries are the ones the power table gives.
    #[test]
    fn queries_name_the_roles_the_table_does() {
        let named = |sql: &str| {
            [Role::Owner, Role::Admin, Role::Moderator, Role::Member].map(|role| match sql {
                "m.role <> 'member'" => role != Role::Member,
                sql => sql.contains(&format!("'{}'", role.as_str())),
            })
        };
        let roles = [Role::Owner, Role::Admin, Role::Moderator, Role::Member];
        for power in [Power::ManageInvites, Power::ManageApps] {
            assert_eq!(
                named(invites_and_manages_apps!("m")),
                roles.map(|r| r.may(power)),
                "{power:?}"
            );
        }
        assert_eq!(
            named(is_staff!("m")),
            roles.map(|r| r.level() >= Level::Staff)
        );
        assert_eq!(
            named(works_reports_below_admins!("m")),
            roles.map(|r| r.may(Power::WorkReports) && r.level() < Level::Admin)
        );
    }
}
