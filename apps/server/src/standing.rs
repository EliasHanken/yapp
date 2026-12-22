//! Where someone stands in a workspace now: their role there, and whether they're timed
//! out. Every check of a workspace [`Power`] comes here, so none can forget the time-out
//! (T66): [`ensure_may`] for doing something, [`ensure_may_view`] for looking at what
//! only those with the power see.
//!
//! Acting in a channel (posting, reacting, voting, speaking) is [`crate::peace::Gate`]'s.

use sqlx::PgConnection;
use time::OffsetDateTime;
use yapp_domain::{Power, Role, UserId, WorkspaceId};

use crate::error::AppError;
use crate::peace::timed_out_until;
use crate::workspaces::role_of;

/// A member's role and time-out in one workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Standing {
    role: Role,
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
            role: role.ok_or(AppError::NotFound)?,
            timed_out_until: timed_out_until(db, user, workspace).await?,
        })
    }

    /// Their role there.
    pub(crate) fn role(&self) -> Role {
        self.role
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

    /// [`Self::may`] on someone holding `target` (`None`: not a member).
    pub(crate) fn may_on(&self, power: Power, target: Option<Role>) -> Result<(), AppError> {
        if !self.role.may_on(power, target) {
            return Err(AppError::Forbidden);
        }
        self.may_act()
    }

    /// Their role has `power`, timed out or not.
    fn holds(&self, power: Power) -> Result<(), AppError> {
        match self.role.may(power) {
            true => Ok(()),
            false => Err(AppError::Forbidden),
        }
    }
}

/// `actor` may use `power` in `workspace` now, and their role there: `NotFound` to
/// outsiders, `Forbidden` to members without it, `TimedOut` while they're timed out.
pub(crate) async fn ensure_may(
    db: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    power: Power,
) -> Result<Role, AppError> {
    let standing = Standing::of(db, actor, workspace).await?;
    standing.may(power)?;
    Ok(standing.role)
}

/// `actor` may see what `power` manages in `workspace`, which a time-out leaves them:
/// for reads only. Anything that changes something asks [`ensure_may`].
pub(crate) async fn ensure_may_view(
    db: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    power: Power,
) -> Result<Role, AppError> {
    let standing = Standing::of(db, actor, workspace).await?;
    standing.holds(power)?;
    Ok(standing.role)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn standing(role: Role, timed_out: bool) -> Standing {
        Standing {
            role,
            timed_out_until: timed_out.then_some(OffsetDateTime::UNIX_EPOCH),
        }
    }

    #[test]
    fn a_time_out_leaves_the_role_but_nothing_to_do_with_it() {
        let power = Power::RemoveMember;
        for role in [Role::Moderator, Role::Admin] {
            let (free, held) = (standing(role, false), standing(role, true));
            assert!(free.may(power).is_ok() && free.may_on(power, Some(Role::Member)).is_ok());
            assert!(matches!(held.may(power), Err(AppError::TimedOut(_))));
            assert!(matches!(
                held.may_on(power, Some(Role::Member)),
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
                moderator.may_on(Power::BanMember, Some(Role::Admin)),
                Err(AppError::Forbidden)
            ));
        }
    }
}
