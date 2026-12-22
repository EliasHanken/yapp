//! A role as you're changing it, before Save: what's different, and what Save sends.

use yapp_domain::{ProfileColour, RoleIcon, Switch, Switches};
use yapp_protocol::roles::{EditRoleRequest, RoleDto};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Draft {
    pub name: String,
    pub icon: RoleIcon,
    pub colour: Option<ProfileColour>,
    pub switches: Switches,
}

/// What `role` turns on, as far as this app knows its switches.
pub(crate) fn turns_on(role: &RoleDto) -> Switches {
    Switches::of(role.switches.as_deref().unwrap_or_default())
}

impl Draft {
    pub(super) fn of(role: &RoleDto) -> Draft {
        Draft {
            name: role.name.clone(),
            icon: role.icon,
            colour: role.colour,
            switches: turns_on(role),
        }
    }

    pub(super) fn flip(&mut self, switch: Switch) {
        let one = Switches::of(&[switch]);
        self.switches = match self.switches.has(switch) {
            true => self.switches.less(one),
            false => self.switches.and(one),
        };
    }

    /// How many things differ from `role`.
    pub(super) fn changes(&self, role: &RoleDto) -> usize {
        let was = turns_on(role);
        let turned = self.switches.less(was).and(was.less(self.switches));
        let rest = [
            self.name.trim() != role.name,
            self.icon != role.icon,
            self.colour != role.colour,
        ];
        turned.iter().count() + rest.into_iter().filter(|changed| *changed).count()
    }

    /// What Save sends: only what differs.
    pub(super) fn request(&self, role: &RoleDto) -> EditRoleRequest {
        let name = self.name.trim();
        EditRoleRequest {
            name: (name != role.name).then(|| name.to_owned()),
            icon: (self.icon != role.icon).then_some(self.icon),
            colour: (self.colour != role.colour).then_some(self.colour),
            mentionable: None,
            switches: (self.switches != turns_on(role)).then(|| self.switches.iter().collect()),
        }
    }
}

/// "4 people".
pub(super) fn people(count: usize) -> String {
    match count {
        1 => "1 person".to_owned(),
        n => format!("{n} people"),
    }
}

/// What the save bar says; `None` when nothing changed.
pub(super) fn summary(changes: usize, holders: usize) -> Option<String> {
    let what = match changes {
        0 => return None,
        1 => "one thing".to_owned(),
        n => format!("{n} things"),
    };
    Some(match holders {
        0 => format!("You changed {what}"),
        n => format!("You changed {what}, for {}", people(n)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::role_look::tests::a_role;

    #[test]
    fn a_draft_sends_only_what_differs_and_counts_it() {
        let role = a_role("Helper", &[Switch::TimeOut, Switch::HandleReports]);
        let mut draft = Draft::of(&role);
        assert_eq!(draft.changes(&role), 0);
        assert_eq!(draft.request(&role), EditRoleRequest::default());
        draft.flip(Switch::TimeOut);
        draft.flip(Switch::DeleteMessages);
        assert_eq!(draft.changes(&role), 2);
        let sent = draft.request(&role).switches.unwrap();
        assert_eq!(sent, [Switch::DeleteMessages, Switch::HandleReports]);
        draft.flip(Switch::TimeOut);
        draft.flip(Switch::DeleteMessages);
        assert_eq!(draft.changes(&role), 0, "back as it was");
        draft.name = " Helpers ".into();
        draft.colour = None;
        assert_eq!(draft.changes(&role), 2);
        let sent = draft.request(&role);
        assert_eq!(sent.name.as_deref(), Some("Helpers"));
        assert_eq!((sent.colour, sent.icon), (Some(None), None));
        assert_eq!(sent.switches, None);
    }

    #[test]
    fn the_save_bar_says_how_much_and_for_how_many() {
        assert_eq!(summary(0, 4), None);
        assert_eq!(summary(1, 0).unwrap(), "You changed one thing");
        let two = summary(2, 4).unwrap();
        assert_eq!(two, "You changed 2 things, for 4 people");
        assert!(summary(1, 1).unwrap().ends_with("for 1 person"));
    }
}
