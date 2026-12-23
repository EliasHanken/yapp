//! Where someone stands in a workspace (docs/plans/2026-12-22-roles-and-permissions.md):
//! how high ([`Level`]) and what their roles turn on. The one answer every check on the
//! server asks for.

use serde::{Deserialize, Serialize};

use crate::{Power, Role, Switch, Switches};

/// Custom roles a workspace may have.
pub const MAX_CUSTOM_ROLES: usize = 50;
/// Custom roles one person may hold in a workspace.
pub const MAX_ROLES_PER_PERSON: usize = 20;

/// How high someone stands in a workspace. Acting on someone needs to be above them, and
/// nothing else decides it: there is no order of roles to keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Member,
    /// A moderator, or someone with a role that turns on what keeps the peace or runs the
    /// place ([`Switch::makes_staff`]).
    Staff,
    Admin,
    Owner,
    /// One a newer server knows: this build acts on nobody there, and as nobody.
    #[serde(other)]
    Unknown,
}

crate::known::known_unless_unknown!(Level);

impl Level {
    /// Whether someone here may act on someone at `target` (`None`: not a member, such as
    /// someone who left or was never in): strictly above them. Members act on nobody.
    pub fn outranks(self, target: Option<Level>) -> bool {
        self.height() > 0 && target.is_none_or(|t| self.above(t))
    }

    /// Whether someone here may move, disconnect or mute someone at `target` in a voice
    /// room (`None`: not a member any more): anyone not above them, or moderators couldn't
    /// sort out a room of moderators. What's done there is small, seen by all and easy to
    /// take back.
    pub fn reaches_in_voice(self, target: Option<Level>) -> bool {
        !self.is_below(target)
    }

    /// Whether someone at `target` (`None`: not a member) stands above someone here. One a
    /// newer server knows does, to be safe.
    pub fn is_below(self, target: Option<Level>) -> bool {
        target.is_some_and(|t| t != self && !self.above(t))
    }

    /// Strictly above `other`.
    pub fn above(self, other: Level) -> bool {
        self.is_at_least(other) && self != other
    }

    /// `other` or above.
    pub fn is_at_least(self, other: Level) -> bool {
        self != Level::Unknown && other != Level::Unknown && self.height() >= other.height()
    }

    fn height(self) -> u8 {
        match self {
            Level::Owner => 3,
            Level::Admin => 2,
            Level::Staff => 1,
            Level::Member | Level::Unknown => 0,
        }
    }
}

/// What someone may do in a workspace, and how high they stand there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Standing {
    role: Role,
    level: Level,
    /// What the roles they were given turn on.
    given: Switches,
    /// What every member has.
    everyone: Switches,
}

impl Standing {
    /// The standing of someone holding the built-in `role`, and with it the custom roles
    /// that turn on `given`, in a workspace whose members all have `everyone`. A
    /// moderator's switches are among `given`: a workspace may change them. An admin's and
    /// the owner's never change, whatever they are given besides.
    ///
    /// Roles only add, so more in `given` or `everyone` never makes a yes a no.
    pub fn new(role: Role, given: Switches, everyone: Switches) -> Standing {
        let level = match role.level() {
            Level::Member if given.make_staff() => Level::Staff,
            level => level,
        };
        let given = match role {
            Role::Owner | Role::Admin => role.switches(),
            _ => given,
        };
        Standing {
            role,
            level,
            given,
            everyone,
        }
    }

    /// The standing of someone holding `role` in a workspace that changed no role.
    pub fn built_in(role: Role) -> Standing {
        Standing::new(role, role.switches(), Switches::NONE)
    }

    /// The standing of someone whose server says how high they are and all that's on for
    /// them, as an app hears it. What's theirs only because every member has it isn't told
    /// apart there, and nothing in an app asks.
    pub fn said(role: Role, level: Level, switches: Switches) -> Standing {
        Standing {
            role,
            level,
            given: switches,
            everyone: Switches::NONE,
        }
    }

    /// The standing of someone holding `role` on a server without custom roles, where what
    /// a role does is fixed ([`Role::may`]): there only the owner manages roles.
    pub fn before_roles(role: Role) -> Standing {
        let on = Switch::ALL.into_iter().filter(|switch| {
            let mut opened = Power::ALL.into_iter().filter(|p| Switch::of(*p) == *switch);
            opened.all(|p| role.may(p))
        });
        Standing::said(role, role.level(), on.collect())
    }

    /// An app's bot. It may hold a role, which can let it into channels, but what a role
    /// turns on is for people: an app does what its approved scopes say (ADR-0016), and no
    /// scope covers a switch so far.
    pub fn bot() -> Standing {
        Standing::new(Role::Member, Switches::NONE, Switches::NONE)
    }

    /// Their built-in role.
    pub fn role(&self) -> Role {
        self.role
    }

    pub fn level(&self) -> Level {
        self.level
    }

    /// All that's on for them.
    pub fn switches(&self) -> Switches {
        self.given.and(self.everyone)
    }

    /// What every member of the workspace has.
    pub fn everyone(&self) -> Switches {
        self.everyone
    }

    /// Whether they have `power` (on someone they reach, for those that
    /// [act on someone](Power::acts_on_someone)).
    pub fn may(&self, power: Power) -> bool {
        self.switches().has(Switch::of(power))
    }

    /// Whether they have `power` only because every member does.
    pub fn may_as_anyone(&self, power: Power) -> bool {
        self.may(power) && !self.given.has(Switch::of(power))
    }

    /// Whether they may use `power` on someone at `target`.
    pub fn may_on(&self, power: Power, target: Option<Level>) -> bool {
        self.may(power)
            && (!power.acts_on_someone() || self.level.outranks(target))
            && (!power.acts_on_equals() || self.level.reaches_in_voice(target))
    }

    /// Whether they have everything a role with `switches` turns on, as giving, taking or
    /// changing one needs: nobody gives what they don't have. One a newer server stored is
    /// nobody's to judge but the owner's.
    pub fn covers(&self, switches: Switches) -> bool {
        self.switches()
            .less(Switches::of(&[Switch::Unknown]))
            .covers(switches)
            || self.level == Level::Owner
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROLES: [Role; 4] = [Role::Member, Role::Moderator, Role::Admin, Role::Owner];
    const LEVELS: [Level; 4] = [Level::Member, Level::Staff, Level::Admin, Level::Owner];

    fn only(switch: Switch) -> Switches {
        Switches::of(&[switch])
    }

    #[test]
    fn a_staff_switch_makes_a_member_staff_and_nobody_else_anything() {
        for switch in Switch::ALL {
            for role in ROLES {
                let given = role.switches().and(only(switch));
                let level = Standing::new(role, given, Switches::NONE).level();
                match role {
                    Role::Member if switch.makes_staff() => assert_eq!(level, Level::Staff),
                    _ => assert_eq!(level, role.level(), "{role:?} {switch:?}"),
                }
            }
        }
        let trimmed = Standing::new(Role::Moderator, Switches::NONE, Switches::NONE);
        assert_eq!(trimmed.level(), Level::Staff, "a moderator is staff");
        assert!(!trimmed.may(Power::TimeOut), "with what they were left");
    }

    /// The promise of the whole model: a role never takes anything away.
    #[test]
    fn a_role_never_takes_anything_away() {
        let mut sets = vec![Switches::NONE, Switches::MODERATOR];
        sets.extend(Switch::ALL.map(only));
        sets.extend(Switch::ALL.windows(2).map(Switches::of));
        for role in ROLES {
            for given in &sets {
                for everyone in [Switches::NONE, only(Switch::MovePeople)] {
                    let before = Standing::new(role, *given, everyone);
                    for more in &sets {
                        let after = Standing::new(role, given.and(*more), everyone);
                        for power in Power::ALL {
                            for target in LEVELS.map(Some).into_iter().chain([None]) {
                                assert!(
                                    !before.may_on(power, target) || after.may_on(power, target),
                                    "{role:?} with {given:?}, given {more:?}: {power:?} on {target:?}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn on_a_server_before_custom_roles_a_role_does_what_it_did() {
        for role in ROLES.into_iter().chain([Role::Unknown]) {
            let who = Standing::before_roles(role);
            for power in Power::ALL {
                assert_eq!(who.may(power), role.may(power), "{role:?} {power:?}");
                for target in ROLES {
                    assert_eq!(
                        who.may_on(power, Some(target.level())),
                        role.may_on(power, Some(target)),
                        "{role:?} {power:?} on {target:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_standing_goes_by_what_the_server_said_and_not_by_the_role() {
        let helper = Standing::said(Role::Member, Level::Staff, only(Switch::TimeOut));
        assert_eq!(helper.level(), Level::Staff);
        assert!(helper.may_on(Power::TimeOut, Some(Level::Member)));
        assert!(!helper.may_on(Power::TimeOut, Some(Level::Staff)));
        let trimmed = Standing::said(Role::Moderator, Level::Staff, Switches::NONE);
        assert!(!trimmed.may(Power::TimeOut), "with what they were left");
    }

    #[test]
    fn a_switch_opens_its_powers_and_no_others() {
        for switch in Switch::ALL {
            let who = Standing::new(Role::Member, only(switch), Switches::NONE);
            for power in Power::ALL {
                assert_eq!(who.may(power), Switch::of(power) == switch, "{power:?}");
            }
        }
    }

    #[test]
    fn acting_on_someone_needs_to_be_above_them_and_voice_not_below() {
        let helper = Standing::new(
            Role::Member,
            Switches::of(&[Switch::TimeOut, Switch::MutePeople]),
            Switches::NONE,
        );
        let host = Standing::new(Role::Member, only(Switch::MutePeople), Switches::NONE);
        let on = |who: &Standing, power| LEVELS.map(|l| who.may_on(power, Some(l)));
        assert_eq!(on(&helper, Power::TimeOut), [true, false, false, false]);
        assert_eq!(on(&helper, Power::MuteInVoice), [true, true, false, false]);
        assert_eq!(on(&host, Power::MuteInVoice), [true, false, false, false]);
        assert!(helper.may_on(Power::TimeOut, None), "someone who left");
        // Were everyone able to, still nobody would act on another member.
        let odd = Standing::new(Role::Member, Switches::NONE, only(Switch::TimeOut));
        assert_eq!(on(&odd, Power::TimeOut), [false; 4]);
    }

    #[test]
    fn nobody_covers_what_they_lack() {
        let manager = Standing::new(
            Role::Member,
            Switches::of(&[Switch::ManageRoles, Switch::TimeOut]),
            only(Switch::MovePeople),
        );
        assert!(manager.covers(Switches::of(&[Switch::TimeOut, Switch::MovePeople])));
        assert!(!manager.covers(only(Switch::RemovePeople)));
        let newer = Switches::from_names(&["fly"]);
        let holds_it = Standing::new(Role::Member, newer, Switches::NONE);
        assert!(!holds_it.covers(newer) && !Standing::built_in(Role::Admin).covers(newer));
        assert!(Standing::built_in(Role::Owner).covers(newer));
    }

    #[test]
    fn what_everyone_has_is_told_from_what_someone_was_given() {
        let everyone = only(Switch::MovePeople);
        let member = Standing::new(Role::Member, Switches::NONE, everyone);
        let host = Standing::new(Role::Member, everyone, everyone);
        assert!(member.may_as_anyone(Power::MovePeople));
        assert!(host.may(Power::MovePeople) && !host.may_as_anyone(Power::MovePeople));
        assert!(!member.may_as_anyone(Power::EndRooms));
    }

    #[test]
    fn a_level_this_build_doesnt_know_reaches_nobody_and_is_reached_by_nobody() {
        let odd: Level = serde_json::from_str("\"guardian\"").unwrap();
        assert_eq!(odd, Level::Unknown);
        for level in LEVELS {
            assert!(!odd.outranks(Some(level)) && !level.outranks(Some(odd)));
            assert!(!odd.is_at_least(level));
        }
        assert!(!odd.outranks(None));
    }
}
