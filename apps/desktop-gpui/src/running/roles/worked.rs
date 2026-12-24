//! What follows from the roles, the people and where you stand: who has what, and what's
//! yours to do about the open role. It goes through everyone in the workspace, so it's
//! worked out once each time one of those changes, not each time the page is drawn.

use std::collections::HashMap;
use std::rc::Rc;

use gpui::App;
use yapp_client_core::role_rules::{self, CantTurn, MayChange};
use yapp_domain::{RoleId, Standing, Switch};
use yapp_protocol::http::MemberDto;
use yapp_protocol::roles::RoleDto;

use super::{Open, RolesPage};
use crate::blocking::shown_name;

/// People shown as having a role, and as someone to give it to, before the rest is counted.
const SHOWN_HOLDERS: usize = 24;
const SHOWN_CHOICES: usize = 8;

/// What it was worked out from.
#[derive(Clone, Debug, PartialEq, Eq)]
struct From {
    /// How often the roles and the people had changed.
    changes: u64,
    standing: Standing,
    open: Option<Open>,
    /// The start of a name, to give the open role to.
    typed: String,
}

pub(super) struct Worked {
    from: From,
    /// How many have each role.
    counts: HashMap<RoleId, usize>,
    pub(super) role: Option<WorkedRole>,
}

/// The open role, unless it's the owner's.
pub(super) struct WorkedRole {
    pub(super) may: MayChange,
    turns: HashMap<Switch, Result<(), CantTurn>>,
    /// Those who have it, and those you may give it to whose name goes on from what's
    /// typed.
    pub(super) holders: First,
    pub(super) choices: First,
}

/// The first of some people, as many as are shown, and how many there are.
pub(super) struct First {
    pub(super) shown: Vec<MemberDto>,
    pub(super) count: usize,
}

impl First {
    fn of(people: &[&MemberDto], shown: usize) -> First {
        First {
            shown: people.iter().take(shown).map(|m| (*m).clone()).collect(),
            count: people.len(),
        }
    }
}

impl Worked {
    pub(super) fn count(&self, role: RoleId) -> usize {
        self.counts.get(&role).copied().unwrap_or(0)
    }
}

impl WorkedRole {
    pub(super) fn may_turn(&self, switch: Switch) -> Result<(), CantTurn> {
        let known = self.turns.get(&switch).copied();
        known.unwrap_or(Err(CantTurn::NotYours))
    }

    /// Whether some switches can't be turned on because someone else gave you the role.
    pub(super) fn is_given_to_you(&self) -> bool {
        self.turns.values().any(|t| *t == Err(CantTurn::GivenToYou))
    }
}

impl RolesPage {
    pub(super) fn worked(&mut self, cx: &App) -> Rc<Worked> {
        let from = From {
            changes: self.changes,
            standing: self.standing,
            open: self.open,
            typed: self.give_to.read(cx).text().trim().to_lowercase(),
        };
        if let Some(worked) = self.worked.as_ref().filter(|w| w.from == from) {
            return worked.clone();
        }
        let holders = |r: &RoleDto| {
            let holders = self.people().iter().filter(|m| role_rules::holds(m, r));
            (r.id, holders.count())
        };
        let worked = Rc::new(Worked {
            counts: self.roles().iter().map(holders).collect(),
            role: self.open_role().map(|r| self.work_out(r, &from.typed)),
            from,
        });
        self.worked = Some(worked.clone());
        worked
    }

    fn work_out(&self, role: &RoleDto, typed: &str) -> WorkedRole {
        let (you, people) = ((self.me, self.standing), self.people());
        let turn = |s: Switch| (s, role_rules::may_turn(you, role, people, s));
        let (holders, others): (Vec<_>, Vec<_>) =
            people.iter().partition(|m| role_rules::holds(m, role));
        let named = |m: &&MemberDto| {
            let names = [shown_name(&m.user).to_lowercase(), m.user.username.clone()];
            typed.is_empty() || names.iter().any(|n| n.contains(typed))
        };
        let choices: Vec<_> = (others.into_iter())
            .filter(|m| role_rules::may_give(self.me, self.standing, role, m))
            .filter(named)
            .collect();
        WorkedRole {
            may: role_rules::may_change(you, role, people),
            turns: Switch::ALL.into_iter().map(turn).collect(),
            holders: First::of(&holders, SHOWN_HOLDERS),
            choices: First::of(&choices, SHOWN_CHOICES),
        }
    }
}
