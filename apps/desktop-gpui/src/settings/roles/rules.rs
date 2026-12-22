//! What you may do about a role, as the server decides it, so the page offers nothing it
//! would refuse. The server checks it all again.

use yapp_domain::{Level, Standing, Switch, Switches, UserId};
use yapp_protocol::http::MemberDto;
use yapp_protocol::roles::{BuiltInRole, RoleDto};

use super::draft::turns_on;

/// What of a role you may change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Changes {
    /// Its name; a built-in role keeps its own.
    pub name: bool,
    /// Its icon and colour.
    pub look: bool,
    pub switches: bool,
    /// Why not everything, to say it on the page.
    pub why: Option<&'static str>,
}

const NOBODY: &str = "These can't be changed, so nobody can lock themselves out.";
const ADMINS: &str = "Only admins and the owner change what everyone and moderators may do.";
const MORE_THAN_YOU: &str =
    "It turns on something you don't have yourself, so you can't change it.";
const SOMEONE_ABOVE: &str = "Someone who isn't below you has it, so you can't change it.";

impl Changes {
    fn none(why: &'static str) -> Changes {
        Changes {
            name: false,
            look: false,
            switches: false,
            why: Some(why),
        }
    }
}

/// Whether `member` has `role`.
pub(super) fn holds(member: &MemberDto, role: &RoleDto) -> bool {
    match role.built_in {
        Some(BuiltInRole::Everyone) => true,
        Some(BuiltInRole::Moderator) => member.role == yapp_domain::Role::Moderator,
        Some(BuiltInRole::Admin) => member.role == yapp_domain::Role::Admin,
        Some(BuiltInRole::Unknown) => false,
        None => member.roles.contains(&role.id),
    }
}

/// What `me`, standing at `standing`, may change about `role`.
pub(super) fn may_change(
    (me, standing): (UserId, Standing),
    role: &RoleDto,
    people: &[MemberDto],
) -> Changes {
    if matches!(
        role.built_in,
        Some(BuiltInRole::Admin | BuiltInRole::Unknown)
    ) {
        return Changes::none(NOBODY);
    }
    if role.built_in.is_some() {
        return match standing.level().is_at_least(Level::Admin) {
            true => Changes {
                name: false,
                look: true,
                switches: true,
                why: None,
            },
            false => Changes::none(ADMINS),
        };
    }
    if !standing.covers(turns_on(role)) {
        return Changes::none(MORE_THAN_YOU);
    }
    let not_below = |m: &&MemberDto| {
        m.user.id != me && holds(m, role) && !standing.level().outranks(Some(m.stands_at()))
    };
    let mut in_the_way = people.iter().filter(not_below).peekable();
    if in_the_way.peek().is_none() {
        return Changes {
            name: true,
            look: true,
            switches: true,
            why: None,
        };
    }
    // What it turns on makes no difference to an admin, who has everything; its name and
    // look show on them.
    let switches = in_the_way.all(|m| m.stands_at().is_at_least(Level::Admin));
    Changes {
        switches,
        ..Changes::none(SOMEONE_ABOVE)
    }
}

/// Whether you may turn `switch` in `role`: only what you have yourself, for everyone only
/// what makes nobody staff, and "Manage roles" on only by an admin.
pub(super) fn may_turn(standing: Standing, role: &RoleDto, switch: Switch) -> bool {
    let has = standing.covers(Switches::of(&[switch]));
    let everyday = role.built_in != Some(BuiltInRole::Everyone) || !switch.makes_staff();
    let passes_on = switch != Switch::ManageRoles
        || turns_on(role).has(switch)
        || standing.level().is_at_least(Level::Admin);
    has && everyday && passes_on
}

/// Whether you may give the custom role `role` to `to`, or take it from them.
pub(crate) fn may_give(me: UserId, standing: Standing, role: &RoleDto, to: &MemberDto) -> bool {
    role.built_in.is_none()
        && !to.user.bot
        && standing.covers(turns_on(role))
        && (to.user.id == me || standing.level().outranks(Some(to.stands_at())))
}

/// Whether you may take `role` from `from`: whom you may give it to, or, if you `gave` it,
/// someone who is level with you by now. Who gave it isn't in the list of members, so the
/// app knows it only of what it did itself.
pub(crate) fn may_take(
    me: UserId,
    standing: Standing,
    role: &RoleDto,
    from: &MemberDto,
    gave: bool,
) -> bool {
    may_give(me, standing, role, from)
        || (gave && standing.covers(turns_on(role)) && standing.level() == from.stands_at())
}

#[cfg(test)]
mod tests {
    use yapp_domain::Role;

    use super::*;
    use crate::role_look::tests::{a_member, a_role, built_ins};

    fn helper_with(switches: &[Switch]) -> Standing {
        Standing::said(Role::Member, Level::Staff, Switches::of(switches))
    }

    #[test]
    fn a_role_is_changed_by_someone_above_all_who_have_it() {
        let me = UserId::new();
        let role = a_role("Host", &[Switch::MovePeople]);
        let member = a_member("Tom", Role::Member, &[]);
        let staff = a_member("Kim", Role::Member, &[role.id]);
        let admin = a_member("Ina", Role::Admin, &[role.id]);
        let manager = helper_with(&[Switch::ManageRoles, Switch::MovePeople]);
        let may = |s, people: &[MemberDto]| may_change((me, s), &role, people);
        assert_eq!(may(manager, &[member]).why, None);
        let of_staff = may(manager, std::slice::from_ref(&staff));
        assert_eq!(of_staff, Changes::none(SOMEONE_ABOVE));
        let of_admin = may(manager, std::slice::from_ref(&admin));
        assert!(of_admin.switches && !of_admin.name && !of_admin.look);
        assert!(!may(manager, &[admin, staff]).switches);
        let mut mine = a_member("Me", Role::Member, &[role.id]);
        mine.user.id = me;
        assert!(may(manager, &[mine]).name, "your own is no obstacle");
        let less = helper_with(&[Switch::ManageRoles]);
        assert_eq!(may(less, &[]), Changes::none(MORE_THAN_YOU));
    }

    #[test]
    fn built_in_roles_are_an_admins_to_change_but_not_their_own() {
        let me = UserId::new();
        let roles = built_ins();
        let find = |which| roles.iter().find(|r| r.built_in == Some(which)).unwrap();
        let admin = Standing::built_in(Role::Admin);
        let everyone = may_change((me, admin), find(BuiltInRole::Everyone), &[]);
        assert!(everyone.switches && everyone.look && !everyone.name);
        let their_own = may_change((me, admin), find(BuiltInRole::Admin), &[]);
        assert_eq!(their_own, Changes::none(NOBODY));
        let manager = helper_with(&Switch::ALL);
        let refused = may_change((me, manager), find(BuiltInRole::Moderator), &[]);
        assert_eq!(refused, Changes::none(ADMINS));
        let everyone = find(BuiltInRole::Everyone);
        assert!(may_turn(admin, everyone, Switch::InvitePeople));
        assert!(!may_turn(admin, everyone, Switch::TimeOut));
    }

    #[test]
    fn only_what_you_have_is_turned_and_managing_roles_only_by_an_admin() {
        let role = a_role("Host", &[Switch::MovePeople]);
        let manager = helper_with(&[Switch::ManageRoles, Switch::MovePeople]);
        assert!(may_turn(manager, &role, Switch::MovePeople));
        assert!(!may_turn(manager, &role, Switch::TimeOut));
        assert!(!may_turn(manager, &role, Switch::ManageRoles));
        let admin = Standing::built_in(Role::Admin);
        assert!(may_turn(admin, &role, Switch::ManageRoles));
        let managers = a_role("Lead", &[Switch::ManageRoles]);
        assert!(may_turn(manager, &managers, Switch::ManageRoles), "off");
    }

    #[test]
    fn a_role_is_given_to_people_below_you_and_yourself() {
        let role = a_role("Host", &[Switch::MovePeople]);
        let me = a_member("Me", Role::Member, &[role.id]);
        let manager = helper_with(&[Switch::ManageRoles, Switch::MovePeople]);
        let give = |to: &MemberDto| may_give(me.user.id, manager, &role, to);
        assert!(give(&me) && give(&a_member("Tom", Role::Member, &[])));
        assert!(!give(&a_member("Kim", Role::Moderator, &[])));
        let mut bot = a_member("Bot", Role::Member, &[]);
        bot.user.bot = true;
        assert!(!give(&bot));
        let stronger = a_role("Guard", &[Switch::RemovePeople]);
        let tom = a_member("Tom", Role::Member, &[]);
        assert!(!may_give(me.user.id, manager, &stronger, &tom));
    }

    /// Giving a role that makes its holder staff puts them level with a helper who gave it.
    #[test]
    fn what_you_gave_is_yours_to_take_from_someone_level_with_you() {
        let helper = a_role("Helper", &[Switch::TimeOut]);
        let mut tom = a_member("Tom", Role::Member, &[helper.id]);
        tom.level = Some(Level::Staff);
        let me = UserId::new();
        let standing = helper_with(&[Switch::ManageRoles, Switch::TimeOut]);
        assert!(may_take(me, standing, &helper, &tom, true));
        assert!(!may_take(me, standing, &helper, &tom, false));
        let more = a_role("More", &[Switch::DeleteMessages]);
        assert!(!may_take(me, standing, &more, &tom, true), "not covered");
        tom.level = Some(Level::Admin);
        assert!(!may_take(me, standing, &helper, &tom, true));
    }
}
