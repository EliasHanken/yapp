//! Starting points for a new role: what it's for, in a name and a sentence. Everything can
//! be changed after.

use yapp_client_core::role_rules::turns_on;
use yapp_domain::{RoleIcon, RoleName, Standing, Switch, Switches};
use yapp_protocol::roles::{CreateRoleRequest, RoleDto};

/// A starting point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Start {
    pub name: &'static str,
    pub says: &'static str,
    pub icon: RoleIcon,
    switches: &'static [Switch],
}

/// The one with nothing decided: its role is called "New role" until you name it.
const FROM_SCRATCH: &str = "From scratch";

const ALL: [Start; 5] = [
    Start {
        name: FROM_SCRATCH,
        says: "Nothing turned on. Name it and choose what it may do, or leave it as a name \
               for people who belong together.",
        icon: RoleIcon::People,
        switches: &[],
    },
    Start {
        name: "Game host",
        says: "Starts and ends temporary rooms, and moves people between voice rooms.",
        icon: RoleIcon::Voice,
        switches: &[Switch::HostRooms, Switch::MovePeople],
    },
    Start {
        name: "Event host",
        says: "Looks after events, invites people, and runs voice: moves, mutes and disconnects.",
        icon: RoleIcon::Ticket,
        switches: &[
            Switch::ManageEvents,
            Switch::InvitePeople,
            Switch::HostRooms,
            Switch::MovePeople,
            Switch::DisconnectPeople,
            Switch::MutePeople,
        ],
    },
    Start {
        name: "Helper",
        says: "Handles reports, deletes messages and gives time-outs. Can't remove or ban anyone.",
        icon: RoleIcon::Smile,
        switches: &[
            Switch::HandleReports,
            Switch::DeleteMessages,
            Switch::TimeOut,
        ],
    },
    Start {
        name: "Bot manager",
        says: "Adds, sets up and removes apps and webhooks.",
        icon: RoleIcon::Blocks,
        switches: &[Switch::ManageApps],
    },
];

/// The starting points for someone at `standing`: none that turns on more than they have.
pub(super) fn offered(standing: Standing) -> impl Iterator<Item = Start> {
    ALL.into_iter()
        .filter(move |s| standing.covers(Switches::of(s.switches)))
}

impl Start {
    pub(super) fn request(&self, roles: &[RoleDto]) -> CreateRoleRequest {
        let name = match self.name {
            FROM_SCRATCH => "New role",
            name => name,
        };
        CreateRoleRequest {
            name: free_name(name, roles),
            icon: self.icon,
            colour: None,
            mentionable: true,
            switches: self.switches.to_vec(),
        }
    }
}

/// A copy of `role`: its look and permissions, not its people.
pub(super) fn copy_of(role: &RoleDto, roles: &[RoleDto]) -> CreateRoleRequest {
    let name = match role.built_in {
        // Built-in names are taken for good, and so is what looks like them.
        Some(_) => format!("Like {}", role.name.to_lowercase()),
        None => role.name.clone(),
    };
    CreateRoleRequest {
        name: free_name(&name, roles),
        icon: role.icon,
        colour: role.colour,
        mentionable: role.mentionable,
        switches: turns_on(role).iter().collect(),
    }
}

/// `name`, or it with the first number that makes it nobody else's: roles are told apart by
/// how they'd be mentioned.
fn free_name(name: &str, roles: &[RoleDto]) -> String {
    let handle = |name: &str| RoleName::parse(name).ok().and_then(|n| n.handle());
    let taken: Vec<_> = roles.iter().filter_map(|r| handle(&r.name)).collect();
    let free = |name: &String| handle(name).is_some_and(|h| !taken.contains(&h));
    let room = yapp_domain::MAX_ROLE_NAME_CHARS - 4;
    let short: String = name.chars().take(room).collect();
    std::iter::once(name.to_owned())
        .chain((2..1000).map(|n| format!("{} {n}", short.trim_end())))
        .find(free)
        .unwrap_or_else(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use yapp_domain::{Level, Role};

    use super::*;
    use crate::role_look::tests::{a_role, built_ins};

    #[test]
    fn a_starting_point_never_turns_on_more_than_you_have() {
        let names = |s| offered(s).map(|s| s.name).collect::<Vec<_>>();
        assert_eq!(names(Standing::built_in(Role::Admin)).len(), 5);
        let some = Switches::of(&[Switch::ManageRoles, Switch::HostRooms, Switch::MovePeople]);
        let manager = Standing::said(Role::Member, Level::Staff, some);
        assert_eq!(names(manager), [FROM_SCRATCH, "Game host"]);
    }

    #[test]
    fn a_new_role_gets_a_name_nobody_has() {
        let start = ALL[3];
        assert_eq!(start.request(&[]).name, "Helper");
        let blank = ALL[0].request(&[]);
        assert_eq!((blank.name.as_str(), blank.switches.len()), ("New role", 0));
        let taken = [a_role("helper", &[]), a_role("Helper 2", &[])];
        assert_eq!(start.request(&taken).name, "Helper 3");
        let long = "x".repeat(yapp_domain::MAX_ROLE_NAME_CHARS);
        let copied = free_name(&long, &[a_role(&long, &[])]);
        assert!(RoleName::parse(&copied).is_ok() && copied.ends_with(" 2"));
    }

    #[test]
    fn a_copy_of_a_built_in_role_has_a_name_it_may_have() {
        let roles = built_ins();
        for role in &roles {
            let copy = copy_of(role, &roles);
            assert!(RoleName::parse(&copy.name).is_ok(), "{}", copy.name);
            assert_eq!(Switches::of(&copy.switches), turns_on(role));
        }
    }
}
