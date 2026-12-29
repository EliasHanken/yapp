//! What's chosen in the dialog and not saved.

use yapp_domain::{DocChangers, RoleId, UserId};
use yapp_protocol::docs::{DocAccessResponse, SetDocAccessRequest};

/// What roles and people are listed for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum What {
    See,
    Change,
}

impl What {
    pub fn key(self) -> &'static str {
        match self {
            What::See => "see",
            What::Change => "change",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Draft {
    /// Everyone who sees what it's in sees it.
    pub everyone: bool,
    pub changers: DocChangers,
    roles: [Vec<RoleId>; 2],
    people: [Vec<UserId>; 2],
}

impl Draft {
    /// As it's saved.
    pub fn of(access: &DocAccessResponse) -> Draft {
        let ids = |people: &[yapp_protocol::http::UserDto]| people.iter().map(|p| p.id).collect();
        Draft {
            everyone: access.everyone,
            changers: access.changers,
            roles: [access.roles.clone(), access.change_roles.clone()],
            people: [ids(&access.people), ids(&access.change_people)],
        }
        .in_order()
    }

    /// Whether `access` is what this asks for.
    pub fn is_saved_in(&self, access: &DocAccessResponse) -> bool {
        *self == Draft::of(access)
    }

    /// One order for the same choice, however it was made.
    pub fn in_order(mut self) -> Draft {
        self.roles.iter_mut().for_each(|r| r.sort());
        self.people.iter_mut().for_each(|p| p.sort());
        self
    }

    pub fn roles(&self, what: What) -> &[RoleId] {
        &self.roles[what as usize]
    }

    pub fn people(&self, what: What) -> &[UserId] {
        &self.people[what as usize]
    }

    /// To add to or take from.
    pub fn people_mut(&mut self, what: What) -> &mut Vec<UserId> {
        &mut self.people[what as usize]
    }

    /// Open it to everyone who sees what it's in, or to nobody yet.
    pub fn set_everyone(&mut self, everyone: bool) {
        self.everyone = everyone;
        if everyone {
            self.name_nobody(What::See);
        }
    }

    pub fn set_changers(&mut self, changers: DocChangers) {
        self.changers = changers;
        if changers != DocChangers::Some {
            self.name_nobody(What::Change);
        }
    }

    fn name_nobody(&mut self, what: What) {
        self.roles[what as usize].clear();
        self.people[what as usize].clear();
    }

    /// List `role`, or take it off.
    pub fn flip(&mut self, what: What, role: RoleId) {
        let roles = &mut self.roles[what as usize];
        match roles.iter().position(|r| *r == role) {
            Some(at) => drop(roles.remove(at)),
            None => roles.push(role),
        }
    }

    pub fn request(&self, from: i32) -> SetDocAccessRequest {
        let [roles, change_roles] = self.roles.clone();
        let [people, change_people] = self.people.clone();
        SetDocAccessRequest {
            from,
            everyone: self.everyone,
            roles,
            people,
            changers: self.changers,
            change_roles,
            change_people,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(roles: &[RoleId]) -> DocAccessResponse {
        DocAccessResponse {
            version: 4,
            everyone: false,
            roles: roles.to_vec(),
            people: Vec::new(),
            changers: DocChangers::AsAbove,
            change_roles: Vec::new(),
            change_people: Vec::new(),
            agents: Vec::new(),
        }
    }

    #[test]
    fn going_there_and_back_leaves_nothing_to_save() {
        let (a, b) = (RoleId::new(), RoleId::new());
        let now = saved(&[b, a]);
        let mut draft = Draft::of(&now);
        draft.flip(What::See, a);
        assert_ne!(draft, Draft::of(&now));
        draft.flip(What::See, a);
        draft = draft.in_order();
        assert_eq!(draft, Draft::of(&now));
        draft.set_changers(DocChangers::Some);
        draft.flip(What::Change, b);
        draft.set_changers(DocChangers::AsAbove);
        assert_eq!(draft, Draft::of(&now));
    }

    #[test]
    fn where_its_not_for_some_only_nobody_is_named() {
        let mut draft = Draft::of(&saved(&[RoleId::new()]));
        draft.people_mut(What::See).push(UserId::new());
        draft.set_everyone(true);
        let sent = draft.request(4);
        assert!(sent.everyone && sent.roles.is_empty() && sent.people.is_empty());
        assert_eq!(sent.from, 4);
    }
}
