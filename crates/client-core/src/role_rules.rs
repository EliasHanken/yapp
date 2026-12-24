//! What you may do about a workspace's roles, as the server decides it: an app offers
//! nothing the server would refuse, and says why. The server checks it all again; a test
//! holds the two to the same answers (`tests/role_rules.rs`).

use yapp_domain::{Level, Power, Role, Standing, Switch, Switches, UserId};
use yapp_protocol::http::MemberDto;
use yapp_protocol::roles::{BuiltInRole, RoleDto};

/// What of a role you may change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MayChange {
    /// Its name; a built-in role keeps its own.
    pub name: bool,
    /// Its icon and colour.
    pub look: bool,
    /// What it turns on, by [`may_turn`] for each.
    pub switches: bool,
    /// Why not everything, where there's a reason to say.
    pub why: Option<Obstacle>,
}

/// Why a role isn't yours to change, or not all of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Obstacle {
    /// It's nobody's to change.
    Fixed,
    /// Only admins and the owner change the built-in ones.
    BuiltIn,
    /// It turns on something you don't have.
    MoreThanYou,
    /// Someone who isn't below you has it, by someone else's giving.
    SomeoneNotBelow,
    /// It turns on something this app doesn't know, and would turn off by saving.
    Newer,
}

/// Why you can't turn one switch in a role you may otherwise change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CantTurn {
    /// You don't have it yourself.
    NotYours,
    /// It makes people staff, which everyone can't be.
    NotForEveryone,
    /// Only an admin or the owner says who manages roles.
    OnlyAdmins,
    /// Someone else gave you this role, so you'd be giving yourself more than they did.
    GivenToYou,
}

/// What `role` turns on, as far as this app knows its switches and may know them.
pub fn turns_on(role: &RoleDto) -> Switches {
    Switches::of(role.switches.as_deref().unwrap_or_default())
}

/// Whether `member` has `role`.
pub fn holds(member: &MemberDto, role: &RoleDto) -> bool {
    match role.built_in {
        Some(BuiltInRole::Everyone) => true,
        Some(BuiltInRole::Moderator) => member.role == Role::Moderator,
        Some(BuiltInRole::Admin) => member.role == Role::Admin,
        Some(BuiltInRole::Unknown) => false,
        None => member.roles.contains(&role.id),
    }
}

/// Whether `member` has `power` by what their roles turn on, as far as you may know:
/// `None` when a role of theirs doesn't tell you. On a server from before custom roles
/// (`roles` is empty) their built-in one says it all.
pub fn may(member: &MemberDto, roles: &[RoleDto], power: Power) -> Option<bool> {
    if roles.is_empty() {
        return Some(Standing::before_roles(member.role).may(power));
    }
    if member.stands_at().is_at_least(Level::Admin) {
        return Some(true);
    }
    let theirs = || roles.iter().filter(|role| holds(member, role));
    if theirs().any(|role| turns_on(role).has(Switch::of(power))) {
        return Some(true);
    }
    theirs()
        .all(|role| role.switches.is_some())
        .then_some(false)
}

/// Whether you gave `member` the role `role`, if you may know.
fn yours(member: &MemberDto, role: &RoleDto) -> bool {
    member.given_by_you.contains(&role.id)
}

/// Whether what `them` have by `role` is yours to change, standing at `me`: they're below
/// you, or level with you by a role you gave them.
fn may_undo(me: Level, them: &MemberDto, role: &RoleDto) -> bool {
    let level = them.stands_at();
    me.outranks(Some(level)) || (yours(them, role) && me.is_at_least(level))
}

/// What `me`, standing at `standing`, may change about `role`, which some of `people` have.
pub fn may_change(
    (me, standing): (UserId, Standing),
    role: &RoleDto,
    people: &[MemberDto],
) -> MayChange {
    let none = |why| MayChange {
        name: false,
        look: false,
        switches: false,
        why: Some(why),
    };
    let known = !turns_on(role).has(Switch::Unknown);
    let all_but_newer = MayChange {
        name: role.built_in.is_none(),
        look: true,
        switches: known,
        why: (!known).then_some(Obstacle::Newer),
    };
    match role.built_in {
        Some(BuiltInRole::Admin | BuiltInRole::Unknown) => return none(Obstacle::Fixed),
        Some(_) if standing.level().is_at_least(Level::Admin) => return all_but_newer,
        Some(_) => return none(Obstacle::BuiltIn),
        None if !standing.covers(turns_on(role)) => return none(Obstacle::MoreThanYou),
        None => {}
    }
    let mut in_the_way = (people.iter())
        .filter(|m| m.user.id != me && holds(m, role))
        .filter(|m| !may_undo(standing.level(), m, role))
        .peekable();
    if in_the_way.peek().is_none() {
        return all_but_newer;
    }
    // What it turns on makes no difference to an admin, who has everything; its name and
    // look show on them.
    MayChange {
        switches: known && in_the_way.all(|m| m.stands_at().is_at_least(Level::Admin)),
        ..none(Obstacle::SomeoneNotBelow)
    }
}

/// Whether `me`, standing at `standing`, may turn `switch` in `role`, on or off, given that
/// they may change what it turns on ([`may_change`]). `people` has you among them.
pub fn may_turn(
    (me, standing): (UserId, Standing),
    role: &RoleDto,
    people: &[MemberDto],
    switch: Switch,
) -> Result<(), CantTurn> {
    if !standing.covers(Switches::of(&[switch])) {
        return Err(CantTurn::NotYours);
    }
    if role.built_in == Some(BuiltInRole::Everyone) && switch.makes_staff() {
        return Err(CantTurn::NotForEveryone);
    }
    if turns_on(role).has(switch) || standing.level().is_at_least(Level::Admin) {
        return Ok(());
    }
    if switch == Switch::ManageRoles {
        return Err(CantTurn::OnlyAdmins);
    }
    match given_to_you(me, role, people) {
        true => Err(CantTurn::GivenToYou),
        false => Ok(()),
    }
}

/// Whether you have `role` from someone else than yourself.
fn given_to_you(me: UserId, role: &RoleDto, people: &[MemberDto]) -> bool {
    let you = people.iter().find(|m| m.user.id == me);
    role.built_in.is_none() && you.is_some_and(|you| holds(you, role) && !yours(you, role))
}

/// Whether you may make a role that turns on `switches`.
pub fn may_make(standing: Standing, switches: Switches) -> bool {
    let passes_on =
        !switches.has(Switch::ManageRoles) || standing.level().is_at_least(Level::Admin);
    standing.covers(switches) && passes_on
}

/// Whether you may give the custom role `role` to `to`. One that manages roles is an
/// admin's or the owner's to give to someone else.
pub fn may_give(me: UserId, standing: Standing, role: &RoleDto, to: &MemberDto) -> bool {
    let turns_on = turns_on(role);
    let to_another = || {
        let hands_on = turns_on.has(Switch::ManageRoles);
        standing.level().outranks(Some(to.stands_at()))
            && (!hands_on || standing.level().is_at_least(Level::Admin))
    };
    role.built_in.is_none()
        && !to.user.bot
        && standing.covers(turns_on)
        && (to.user.id == me || to_another())
}

/// Whether you may take the custom role `role`, which they have, from `from`: whom you may
/// give it to, and someone level with you by now to whom you gave it.
pub fn may_take(me: UserId, standing: Standing, role: &RoleDto, from: &MemberDto) -> bool {
    role.built_in.is_none()
        && standing.covers(turns_on(role))
        && (from.user.id == me || may_undo(standing.level(), from, role))
}

#[cfg(test)]
mod tests {
    use yapp_domain::{RoleIcon, RoleId};
    use yapp_protocol::http::UserDto;

    use super::*;

    fn a_role(switches: &[Switch]) -> RoleDto {
        RoleDto {
            id: RoleId::new(),
            built_in: None,
            name: "Host".into(),
            icon: RoleIcon::Smile,
            colour: None,
            mentionable: false,
            version: 1,
            switches: Some(switches.to_vec()),
            opens_unseen: false,
        }
    }

    fn a_member(level: Level, roles: &[RoleId]) -> MemberDto {
        MemberDto {
            user: UserDto {
                id: UserId::new(),
                username: "kim".into(),
                display_name: "Kim".into(),
                avatar: None,
                bot: false,
            },
            role: match level {
                Level::Admin => Role::Admin,
                _ => Role::Member,
            },
            roles: roles.to_vec(),
            level: Some(level),
            given_by_you: Vec::new(),
        }
    }

    /// An app's bot has what its install said, and no role on top.
    #[test]
    fn a_bot_is_given_no_role() {
        let owner = Standing::built_in(Role::Owner);
        let role = a_role(&[]);
        let mut kim = a_member(Level::Member, &[]);
        assert!(may_give(UserId::new(), owner, &role, &kim));
        kim.user.bot = true;
        assert!(!may_give(UserId::new(), owner, &role, &kim));
    }

    fn helper_with(switches: &[Switch]) -> Standing {
        Standing::said(Role::Member, Level::Staff, Switches::of(switches))
    }

    #[test]
    fn only_admins_give_someone_else_a_role_that_manages_roles() {
        let me = UserId::new();
        let role = a_role(&[Switch::ManageRoles]);
        let mut kim = a_member(Level::Member, &[]);
        let manager = helper_with(&[Switch::ManageRoles]);
        let admin = Standing::built_in(Role::Admin);
        assert!(!may_give(me, manager, &role, &kim) && may_give(me, admin, &role, &kim));
        assert!(may_give(me, manager, &a_role(&[]), &kim));
        kim.user.id = me;
        assert!(may_give(me, manager, &role, &kim), "yourself");
    }

    #[test]
    fn a_role_is_changed_by_someone_above_all_who_have_it() {
        let me = UserId::new();
        let role = a_role(&[Switch::MovePeople]);
        let member = a_member(Level::Member, &[role.id]);
        let staff = a_member(Level::Staff, &[role.id]);
        let admin = a_member(Level::Admin, &[role.id]);
        let manager = helper_with(&[Switch::ManageRoles, Switch::MovePeople]);
        let may = |s, people: &[MemberDto]| may_change((me, s), &role, people);
        assert_eq!(may(manager, &[member]).why, None);
        let of_staff = may(manager, std::slice::from_ref(&staff));
        assert_eq!(of_staff.why, Some(Obstacle::SomeoneNotBelow));
        assert!(!of_staff.name && !of_staff.look && !of_staff.switches);
        let of_admin = may(manager, std::slice::from_ref(&admin));
        assert!(of_admin.switches && !of_admin.name && !of_admin.look);
        assert!(!may(manager, &[admin, staff.clone()]).switches);
        let mut mine = staff.clone();
        mine.user.id = me;
        assert!(may(manager, &[mine]).name, "your own is no obstacle");
        let given = MemberDto {
            given_by_you: vec![role.id],
            ..staff
        };
        assert!(may(manager, &[given]).name, "nor who you gave it to");
        let less = helper_with(&[Switch::ManageRoles]);
        assert_eq!(may(less, &[]).why, Some(Obstacle::MoreThanYou));
    }

    #[test]
    fn whether_someone_may_is_told_only_when_every_role_of_theirs_tells() {
        let (apps, mute) = (a_role(&[Switch::ManageApps]), a_role(&[Switch::TimeOut]));
        let may = |member: &MemberDto, roles: &[RoleDto]| may(member, roles, Power::ManageWebhooks);
        let roles = [apps.clone(), mute.clone()];
        assert_eq!(may(&a_member(Level::Staff, &[apps.id]), &roles), Some(true));
        assert_eq!(
            may(&a_member(Level::Staff, &[mute.id]), &roles),
            Some(false)
        );
        assert_eq!(may(&a_member(Level::Admin, &[]), &roles), Some(true));
        let untold = RoleDto {
            switches: None,
            ..mute.clone()
        };
        let theirs = a_member(Level::Staff, &[mute.id]);
        assert_eq!(may(&theirs, &[untold]), None);
        assert_eq!(
            may(&a_member(Level::Member, &[]), &[]),
            Some(false),
            "an older server"
        );
    }

    #[test]
    fn a_role_that_does_something_newer_keeps_what_it_turns_on() {
        let role = a_role(&[Switch::MovePeople, Switch::Unknown]);
        let me = (UserId::new(), Standing::built_in(Role::Owner));
        let may = may_change(me, &role, &[]);
        assert!(may.name && may.look && !may.switches);
        assert_eq!(may.why, Some(Obstacle::Newer));
    }

    #[test]
    fn a_role_someone_gave_you_is_turned_off_but_not_on() {
        let role = a_role(&[Switch::MovePeople]);
        let mut mine = a_member(Level::Staff, &[role.id]);
        let has = [Switch::ManageRoles, Switch::MovePeople, Switch::TimeOut];
        let me = (mine.user.id, helper_with(&has));
        let turn = |mine: &MemberDto, s| may_turn(me, &role, std::slice::from_ref(mine), s);
        assert_eq!(turn(&mine, Switch::MovePeople), Ok(()));
        assert_eq!(turn(&mine, Switch::TimeOut), Err(CantTurn::GivenToYou));
        mine.given_by_you = vec![role.id];
        assert_eq!(turn(&mine, Switch::TimeOut), Ok(()));
        assert_eq!(turn(&mine, Switch::ManageRoles), Err(CantTurn::OnlyAdmins));
        assert_eq!(turn(&mine, Switch::DeleteMessages), Err(CantTurn::NotYours));
    }

    /// Giving a role that makes its holder staff puts them level with a helper who gave it.
    #[test]
    fn what_you_gave_is_yours_to_take_from_someone_level_with_you() {
        let role = a_role(&[Switch::TimeOut]);
        let mut kim = a_member(Level::Staff, &[role.id]);
        let (me, helper) = (
            UserId::new(),
            helper_with(&[Switch::ManageRoles, Switch::TimeOut]),
        );
        assert!(!may_take(me, helper, &role, &kim));
        kim.given_by_you = vec![role.id];
        assert!(may_take(me, helper, &role, &kim));
        assert!(!may_give(me, helper, &role, &kim), "and nothing more");
        let less = helper_with(&[Switch::ManageRoles]);
        assert!(!may_take(me, less, &role, &kim), "not all of it is yours");
        kim.level = Some(Level::Admin);
        assert!(!may_take(me, helper, &role, &kim));
    }
}
