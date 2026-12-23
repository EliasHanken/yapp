//! What's chosen on the page and not saved: who sees the channel, and what only some may do.

use yapp_domain::{ChannelMedium, ChannelUse, RoleId, UserId};
use yapp_protocol::channel_access::{ChannelAccessResponse, LimitedTo, SetChannelAccessRequest};

/// A voice room's own uses, folded away until one is limited.
pub(super) const VOICE: [ChannelUse; 4] = [
    ChannelUse::Join,
    ChannelUse::Speak,
    ChannelUse::Share,
    ChannelUse::Camera,
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Draft {
    /// Everyone in the workspace sees it.
    pub everyone: bool,
    /// The roles that do, when not everyone does.
    pub roles: Vec<RoleId>,
    /// People to add with Save, to a channel that's being closed.
    pub add: Vec<UserId>,
    limits: Vec<LimitedTo>,
}

impl Draft {
    /// As it's saved.
    pub fn of(access: &ChannelAccessResponse) -> Draft {
        let mut draft = Draft {
            everyone: access.everyone,
            roles: access.roles.clone(),
            add: Vec::new(),
            limits: access.limits.clone(),
        };
        draft.in_order();
        draft
    }

    /// Whether `access` is what this asks for: whoever it adds is in.
    pub fn is_saved_in(&self, access: &ChannelAccessResponse) -> bool {
        let asked = Draft {
            add: Vec::new(),
            ..self.clone()
        };
        let is_in = |id: &UserId| access.people.iter().any(|p| p.id == *id);
        asked == Draft::of(access) && self.add.iter().all(is_in)
    }

    /// One order for the same choice, however it was made.
    fn in_order(&mut self) {
        self.roles.sort();
        self.limits.sort_by_key(|l| l.what);
        self.limits.iter_mut().for_each(|l| l.roles.sort());
    }

    /// The roles that may do `what`, if only some may.
    pub fn limit(&self, what: ChannelUse) -> Option<&[RoleId]> {
        let limit = self.limits.iter().find(|l| l.what == what);
        limit.map(|l| &l.roles[..])
    }

    /// Let only some roles do `what`, none yet, or everyone who sees the channel.
    pub fn set_limited(&mut self, what: ChannelUse, limited: bool) {
        if limited == self.limit(what).is_some() {
            return;
        }
        match limited {
            true => self.limits.push(LimitedTo {
                what,
                roles: Vec::new(),
            }),
            false => self.limits.retain(|l| l.what != what),
        }
        self.in_order();
    }

    /// Close it, or open it to everyone: then nobody is let in by a role or a name.
    pub fn set_everyone(&mut self, everyone: bool) {
        self.everyone = everyone;
        if everyone {
            self.roles.clear();
            self.add.clear();
        }
    }

    /// List `role` for `what` (`None`: for seeing it), or take it off.
    pub fn flip(&mut self, what: Option<ChannelUse>, role: RoleId) {
        let listed = match what {
            None => Some(&mut self.roles),
            Some(what) => {
                let limit = self.limits.iter_mut().find(|l| l.what == what);
                limit.map(|l| &mut l.roles)
            }
        };
        if let Some(listed) = listed {
            match listed.iter().position(|r| *r == role) {
                Some(at) => drop(listed.remove(at)),
                None => listed.push(role),
            }
        }
        self.in_order();
    }

    pub fn request(&self, from: i32) -> SetChannelAccessRequest {
        SetChannelAccessRequest {
            from,
            everyone: self.everyone,
            roles: self.roles.clone(),
            add: self.add.clone(),
            limits: self.limits.clone(),
        }
    }
}

/// The uses with a card of their own, in a channel of `medium`.
pub(super) fn cards(medium: ChannelMedium) -> impl Iterator<Item = ChannelUse> {
    (ChannelUse::ALL.into_iter()).filter(move |u| u.is_in(medium) && !VOICE.contains(u))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(everyone: bool, roles: &[RoleId], limits: Vec<LimitedTo>) -> ChannelAccessResponse {
        ChannelAccessResponse {
            version: 4,
            everyone,
            roles: roles.to_vec(),
            people: Vec::new(),
            limits,
            may_open: false,
        }
    }

    #[test]
    fn going_there_and_back_leaves_nothing_to_save() {
        let (a, b) = (RoleId::new(), RoleId::new());
        let limits = vec![LimitedTo {
            what: ChannelUse::Post,
            roles: vec![b, a],
        }];
        let now = saved(false, &[b, a], limits);
        let mut draft = Draft::of(&now);
        for what in [None, Some(ChannelUse::Post)] {
            draft.flip(what, a);
            assert_ne!(draft, Draft::of(&now));
            draft.flip(what, a);
            assert_eq!(draft, Draft::of(&now));
        }
        draft.set_limited(ChannelUse::Commands, true);
        assert_eq!(draft.limit(ChannelUse::Commands), Some(&[][..]));
        draft.set_limited(ChannelUse::Commands, false);
        assert_eq!(draft, Draft::of(&now));
    }

    #[test]
    fn opened_to_everyone_it_names_nobody() {
        let mut draft = Draft::of(&saved(false, &[RoleId::new()], Vec::new()));
        draft.add.push(UserId::new());
        draft.set_everyone(true);
        let sent = draft.request(4);
        assert!(sent.everyone && sent.roles.is_empty() && sent.add.is_empty());
        assert_eq!(sent.from, 4);
    }

    #[test]
    fn a_role_is_listed_only_for_what_is_limited() {
        let mut draft = Draft::of(&saved(true, &[], Vec::new()));
        draft.flip(Some(ChannelUse::Post), RoleId::new());
        assert_eq!(draft, Draft::of(&saved(true, &[], Vec::new())));
    }

    #[test]
    fn a_text_channel_has_no_card_for_a_voice_rooms_uses() {
        let both = [ChannelUse::Post, ChannelUse::Commands];
        assert!(cards(ChannelMedium::Text).eq(both));
        assert!(cards(ChannelMedium::Voice).eq(both));
    }
}
