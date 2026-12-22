//! Where someone stands in a workspace (docs/plans/2026-12-22-roles-and-permissions.md):
//! how high ([`Level`]) and what they may do there. The one answer every check on the
//! server asks for.

use crate::{Power, Role};

/// How high someone stands in a workspace. Acting on someone needs to be above them, and
/// nothing else decides it: there is no order of roles to keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    Member,
    /// Keeps the peace, or runs a part of the place.
    Staff,
    Admin,
    Owner,
}

impl Level {
    /// Whether someone here may act on someone at `target` (`None`: not a member, such as
    /// someone who left or was never in): strictly above them. Members act on nobody.
    pub fn outranks(self, target: Option<Level>) -> bool {
        self > Level::Member && target.is_none_or(|t| self > t)
    }

    /// Whether someone here may move, disconnect or mute someone at `target` in a voice
    /// room (`None`: not a member any more): anyone not above them, or moderators couldn't
    /// sort out a room of moderators. What's done there is small, seen by all and easy to
    /// take back.
    pub fn reaches_in_voice(self, target: Option<Level>) -> bool {
        target.is_none_or(|t| self >= t)
    }
}

/// What someone may do in a workspace, and how high they stand there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Standing {
    role: Role,
}

impl Standing {
    /// The standing of someone holding `role`.
    pub fn new(role: Role) -> Standing {
        Standing { role }
    }

    /// Their built-in role.
    pub fn role(&self) -> Role {
        self.role
    }

    pub fn level(&self) -> Level {
        self.role.level()
    }

    /// Whether they have `power` (on someone they reach, for those that
    /// [act on someone](Power::acts_on_someone)).
    pub fn may(&self, power: Power) -> bool {
        self.role.may(power)
    }

    /// Whether they may use `power` on someone at `target`.
    pub fn may_on(&self, power: Power, target: Option<Level>) -> bool {
        self.may(power)
            && (!power.acts_on_someone() || self.level().outranks(target))
            && (!power.acts_in_voice() || self.level().reaches_in_voice(target))
    }
}
