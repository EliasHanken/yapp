//! A role as you're changing it, before Save. What's kept is only what you changed
//! ([`Edits`]), so it stays on top of the role whatever someone else makes of that.

use yapp_client_core::role_rules::turns_on;
use yapp_domain::{ProfileColour, RoleIcon, Switch, Switches};
use yapp_protocol::roles::{EditRoleRequest, RoleDto};

/// The role as the page shows it: with what you changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Draft {
    pub name: String,
    pub icon: RoleIcon,
    pub colour: Option<ProfileColour>,
    pub switches: Switches,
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
}

/// What you changed about a role and haven't saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Edits {
    name: Option<String>,
    icon: Option<RoleIcon>,
    colour: Option<Option<ProfileColour>>,
    on: Switches,
    off: Switches,
}

impl Edits {
    /// What makes `was` into `now`. A name counts without the space around it, and is kept
    /// as typed.
    pub(super) fn between(was: &Draft, now: &Draft) -> Edits {
        Edits {
            name: (now.name.trim() != was.name).then(|| now.name.clone()),
            icon: (now.icon != was.icon).then_some(now.icon),
            colour: (now.colour != was.colour).then_some(now.colour),
            on: now.switches.less(was.switches),
            off: was.switches.less(now.switches),
        }
    }

    /// `role` with these changes.
    pub(super) fn over(&self, role: &RoleDto) -> Draft {
        let was = Draft::of(role);
        Draft {
            name: self.name.clone().unwrap_or(was.name),
            icon: self.icon.unwrap_or(was.icon),
            colour: self.colour.unwrap_or(was.colour),
            switches: was.switches.and(self.on).less(self.off),
        }
    }

    /// What's left of these for `role` as it is now: someone else may have made the same
    /// change. `None` when nothing is.
    pub(super) fn left_for(&self, role: &RoleDto) -> Option<Edits> {
        let left = Edits::between(&Draft::of(role), &self.over(role));
        (left.count() > 0).then_some(left)
    }

    /// How many things these change.
    pub(super) fn count(&self) -> usize {
        let rest = [
            self.name.is_some(),
            self.icon.is_some(),
            self.colour.is_some(),
        ];
        self.on.and(self.off).iter().count() + rest.into_iter().filter(|changed| *changed).count()
    }

    /// What Save sends for `role`: only what differs, and the version it was made on.
    pub(super) fn request(&self, role: &RoleDto) -> EditRoleRequest {
        let turned = !self.on.and(self.off).is_empty();
        EditRoleRequest {
            from: Some(role.version),
            name: self.name.as_deref().map(|n| n.trim().to_owned()),
            icon: self.icon,
            colour: self.colour,
            mentionable: None,
            switches: turned.then(|| self.over(role).switches.iter().collect()),
        }
    }
}

/// `role` as it is once `edits` are saved.
pub(super) fn saved(role: &RoleDto, edits: &Edits) -> RoleDto {
    let now = edits.over(role);
    RoleDto {
        name: now.name.trim().to_owned(),
        icon: now.icon,
        colour: now.colour,
        version: role.version + 1,
        switches: Some(now.switches.iter().collect()),
        ..role.clone()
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

    /// `role` changed by `change`: what's kept of it.
    fn edited(role: &RoleDto, change: impl FnOnce(&mut Draft)) -> Edits {
        let mut draft = Draft::of(role);
        change(&mut draft);
        Edits::between(&Draft::of(role), &draft)
    }

    #[test]
    fn only_what_differs_is_sent_and_counted() {
        let role = a_role("Helper", &[Switch::TimeOut, Switch::HandleReports]);
        assert_eq!(edited(&role, |_| ()).count(), 0);
        let edits = edited(&role, |d| {
            d.flip(Switch::TimeOut);
            d.flip(Switch::DeleteMessages);
        });
        assert_eq!(edits.count(), 2);
        let sent = edits.request(&role);
        let switches = [Switch::DeleteMessages, Switch::HandleReports];
        assert_eq!(sent.switches.as_deref(), Some(&switches[..]));
        assert_eq!((sent.from, sent.name), (Some(role.version), None));
        let back = edited(&role, |d| {
            d.flip(Switch::TimeOut);
            d.flip(Switch::TimeOut);
        });
        assert_eq!(back.count(), 0, "back as it was");
        let looks = edited(&role, |d| {
            d.name = " Helpers ".into();
            d.colour = None;
        });
        assert_eq!(looks.count(), 2);
        let sent = looks.request(&role);
        assert_eq!(sent.name.as_deref(), Some("Helpers"));
        assert_eq!((sent.colour, sent.icon), (Some(None), None));
        assert_eq!(sent.switches, None);
    }

    /// Someone else saved the role meanwhile: theirs stays, and yours is on top of it.
    #[test]
    fn what_you_changed_goes_on_top_of_what_someone_else_did() {
        let role = a_role("Helper", &[Switch::TimeOut, Switch::HandleReports]);
        let yours = edited(&role, |d| {
            d.flip(Switch::TimeOut);
            d.flip(Switch::DeleteMessages);
            d.name = "Helpers".into();
            d.icon = RoleIcon::Bell;
        });
        let theirs = RoleDto {
            colour: Some(ProfileColour::Teal),
            icon: RoleIcon::Bell,
            switches: Some(vec![
                Switch::TimeOut,
                Switch::HandleReports,
                Switch::MovePeople,
            ]),
            version: 7,
            ..role
        };
        let left = yours.left_for(&theirs).unwrap();
        assert_eq!(left.count(), 3, "they picked the bell too");
        let sent = left.request(&theirs);
        assert_eq!((sent.from, sent.icon, sent.colour), (Some(7), None, None));
        assert_eq!(sent.name.as_deref(), Some("Helpers"));
        let on = Switches::of(&sent.switches.unwrap());
        let both = [
            Switch::MovePeople,
            Switch::HandleReports,
            Switch::DeleteMessages,
        ];
        assert_eq!(on, Switches::of(&both));
        assert_eq!(left.left_for(&saved(&theirs, &left)), None);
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
