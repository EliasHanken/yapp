//! How high people stand in the workspace on screen, for acting on them: deleting others'
//! messages needs being above their author (the server checks it too), so Delete waits
//! until that's known (#274 review), and so does hosting voice. With it the roles each has,
//! for their profile card.
//!
//! A workspace may have thousands of members, so only Delete, which may be about anyone
//! who ever wrote there, fetches them all. A card and a voice room ask about those in them.

use std::collections::{HashMap, HashSet};

use gpui::Context;
use yapp_client_core::ClientError;
use yapp_client_core::cache::MessageView;
use yapp_domain::{ChannelId, Level, Power, UserId, WorkspaceId};
use yapp_protocol::http::MemberDto;
use yapp_protocol::roles::RoleDto;

use crate::message_actions::can_delete;
use crate::role_look::{RoleLook, held};
use crate::shell::Shell;

/// How high someone stands in a workspace, as far as the app knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LevelHere {
    /// Not fetched (yet): nothing that needs being above them is offered.
    Unknown,
    /// Their level, or `None` if they aren't in the workspace (they left, or the account
    /// is gone), whom everyone is above.
    Known(Option<Level>),
}

/// Someone, as far as roles go.
#[derive(Default)]
struct Person {
    /// `None`: not in the workspace.
    level: Option<Level>,
    /// The roles they have beyond every member's.
    looks: Vec<RoleLook>,
    /// All the server says of them, for who was asked about by themselves: their card gives
    /// roles from it.
    member: Option<MemberDto>,
}

/// The people asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Who {
    Everyone,
    These(Vec<UserId>),
}

/// Those of one workspace's people that were needed, forgotten when channels or roles
/// change.
#[derive(Default)]
pub struct MemberRoles {
    workspace: Option<WorkspaceId>,
    people: HashMap<UserId, Person>,
    /// The workspace's roles, as they came with the last of `people`.
    roles: Vec<RoleDto>,
    /// Everyone is among `people`: who isn't there isn't in the workspace.
    all_here: bool,
    all_asked: bool,
    asked: HashSet<UserId>,
    /// Counts the times this started over, so an answer from before is dropped.
    round: u64,
}

impl MemberRoles {
    /// How high `user` stands in `workspace`, if that's here.
    pub fn level_here(&self, workspace: WorkspaceId, user: UserId) -> LevelHere {
        if self.workspace != Some(workspace) {
            return LevelHere::Unknown;
        }
        match self.people.get(&user) {
            Some(person) => LevelHere::Known(person.level),
            None if self.all_here => LevelHere::Known(None),
            None => LevelHere::Unknown,
        }
    }

    /// The roles `user` has in `workspace` beyond every member's; none until they're here.
    pub(crate) fn roles_of(&self, workspace: WorkspaceId, user: UserId) -> &[RoleLook] {
        let here = self.workspace == Some(workspace);
        let person = self.people.get(&user).filter(|_| here);
        person.map_or(&[], |person| &person.looks)
    }

    /// `user` as the server has them in `workspace`, with the roles there are, if they were
    /// asked about by themselves.
    pub(crate) fn member(
        &self,
        workspace: WorkspaceId,
        user: UserId,
    ) -> Option<(&MemberDto, &[RoleDto])> {
        let here = self.workspace == Some(workspace);
        let person = self.people.get(&user).filter(|_| here)?;
        Some((person.member.as_ref()?, &self.roles))
    }

    pub fn forget(&mut self) {
        *self = MemberRoles {
            round: self.round + 1,
            ..MemberRoles::default()
        };
    }

    fn turn_to(&mut self, workspace: WorkspaceId) {
        if self.workspace != Some(workspace) {
            self.forget();
            self.workspace = Some(workspace);
        }
    }

    /// Start asking for everyone in `workspace`. False if they're here or on their way.
    fn ask_all(&mut self, workspace: WorkspaceId) -> bool {
        self.turn_to(workspace);
        !std::mem::replace(&mut self.all_asked, true)
    }

    /// Start asking for those of `users` in `workspace` who aren't here or on their way.
    fn ask(&mut self, workspace: WorkspaceId, users: &[UserId]) -> Vec<UserId> {
        self.turn_to(workspace);
        if self.all_here {
            return Vec::new();
        }
        let missing = |u: &&UserId| !self.people.contains_key(u) && !self.asked.contains(u);
        let missing: Vec<UserId> = users.iter().filter(missing).copied().collect();
        self.asked.extend(&missing);
        missing
    }

    /// The answer to asking for `who` in `round`, or `None`: it failed, so the next ask
    /// tries again. Kept only if nothing started over since. Returns whether anything
    /// changed.
    fn arrived(
        &mut self,
        round: u64,
        who: &Who,
        answer: Option<(Vec<MemberDto>, Vec<RoleDto>)>,
    ) -> bool {
        if self.round != round {
            return false;
        }
        match who {
            Who::Everyone => self.all_asked = answer.is_some(),
            Who::These(users) => self.asked.retain(|u| !users.contains(u)),
        }
        let Some((members, roles)) = answer else {
            return false;
        };
        let mut alone: HashSet<UserId> = (self.people.iter())
            .filter(|(_, person)| person.member.is_some())
            .map(|(user, _)| *user)
            .collect();
        match who {
            Who::Everyone => (self.people, self.all_here) = (HashMap::new(), true),
            Who::These(users) => {
                let gone = users.iter().map(|u| (*u, Person::default()));
                self.people.extend(gone);
                alone.extend(users);
            }
        }
        let person = |m: &MemberDto| Person {
            level: Some(m.stands_at()),
            looks: held(m, &roles),
            member: alone.contains(&m.user.id).then(|| m.clone()),
        };
        self.people
            .extend(members.iter().map(|m| (m.user.id, person(m))));
        self.roles = roles;
        true
    }

    /// As if `member` had just been asked about by themselves.
    #[cfg(test)]
    pub(crate) fn one_arrived_for_tests(
        &mut self,
        workspace: WorkspaceId,
        member: MemberDto,
        roles: Vec<RoleDto>,
    ) {
        self.turn_to(workspace);
        let who = Who::These(vec![member.user.id]);
        self.arrived(self.round, &who, Some((vec![member], roles)));
    }

    /// As if everyone in `workspace` had just arrived.
    #[cfg(test)]
    pub(crate) fn arrived_for_tests(&mut self, workspace: WorkspaceId, levels: &[(UserId, Level)]) {
        self.turn_to(workspace);
        (self.all_asked, self.all_here) = (true, true);
        let person = |level| Person {
            level: Some(level),
            ..Person::default()
        };
        self.people = levels.iter().map(|(u, l)| (*u, person(*l))).collect();
    }
}

impl Shell {
    /// May you delete `row`, in the open channel?
    pub(crate) fn may_delete(&self, row: &MessageView) -> bool {
        let author = self
            .channel
            .and_then(|c| self.workspace_of(c))
            .map_or(LevelHere::Unknown, |ws| {
                self.member_roles.level_here(ws, row.author.id)
            });
        can_delete(row, self.client.user_id(), self.standing_here(), author)
    }

    /// Fetch the roles in `channel`'s workspace, if you may delete others' messages
    /// there and they aren't here already.
    pub(crate) fn load_member_roles(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        let Some(workspace) = self
            .workspaces
            .iter()
            .find(|w| w.channels.iter().any(|c| c.id == channel))
        else {
            return;
        };
        let (ws, standing) = (workspace.id, workspace.standing);
        if standing.may(Power::DeleteOthersMessages)
            && !self.fixture
            && self.member_roles.ask_all(ws)
        {
            self.fetch_people(ws, Who::Everyone, cx);
        }
    }

    /// Fetch how high `users` stand in `ws` and their roles, those who aren't here or on
    /// their way.
    pub(crate) fn load_roles_of(
        &mut self,
        ws: WorkspaceId,
        users: &[UserId],
        cx: &mut Context<Self>,
    ) {
        if self.fixture {
            return;
        }
        let missing = self.member_roles.ask(ws, users);
        if !missing.is_empty() {
            self.fetch_people(ws, Who::These(missing), cx);
        }
    }

    /// [`Self::load_roles_of`] one person on whom you're about to look or act, though they
    /// may be here: nobody is told when someone else's roles change.
    pub(crate) fn look_again_at(&mut self, ws: WorkspaceId, user: UserId, cx: &mut Context<Self>) {
        if !self.fixture {
            self.member_roles.turn_to(ws);
            self.fetch_people(ws, Who::These(vec![user]), cx);
        }
    }

    fn fetch_people(&mut self, ws: WorkspaceId, who: Who, cx: &mut Context<Self>) {
        let round = self.member_roles.round;
        let (client, asked) = (self.client.clone(), who.clone());
        let job = self.rt.spawn(async move {
            let members = match &asked {
                Who::Everyone => client.members(ws).await?,
                Who::These(users) => client.members_among(ws, users).await?,
            };
            let roles = match client.server_has_roles() {
                true => client.roles(ws).await?,
                false => Vec::new(),
            };
            Ok::<_, ClientError>((members, roles))
        });
        cx.spawn(async move |this, cx| {
            let answer = match job.await {
                Ok(Ok(answer)) => Some(answer),
                // What needs it stays hidden until the next ask.
                Ok(Err(e)) => {
                    log::warn!("loading the workspace's roles: {e}");
                    None
                }
                Err(e) => {
                    log::warn!("loading the workspace's roles: {e}");
                    None
                }
            };
            let _ = this.update(cx, |this, cx| {
                if this.member_roles.arrived(round, &who, answer) {
                    this.refresh_card_roles(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::role_look::tests::{a_member, a_role, built_ins};

    fn is(level: Level) -> LevelHere {
        LevelHere::Known(Some(level))
    }

    #[test]
    fn a_level_is_known_only_for_the_workspace_fetched() {
        let (ws, other) = (WorkspaceId::new(), WorkspaceId::new());
        let ina = a_member("Ina", yapp_domain::Role::Admin, &[]);
        let (admin, gone) = (ina.user.id, UserId::new());
        let mut roles = MemberRoles::default();
        assert_eq!(roles.level_here(ws, admin), LevelHere::Unknown);
        assert!(roles.ask_all(ws));
        assert_eq!(roles.level_here(ws, admin), LevelHere::Unknown, "loading");
        roles.arrived(roles.round, &Who::Everyone, Some((vec![ina], Vec::new())));
        assert_eq!(roles.level_here(ws, admin), is(Level::Admin));
        assert_eq!(roles.level_here(ws, gone), LevelHere::Known(None));
        assert_eq!(roles.level_here(other, admin), LevelHere::Unknown);
        roles.forget();
        assert_eq!(roles.level_here(ws, admin), LevelHere::Unknown);
    }

    /// #274 re-review: a failed fetch is forgotten, so the next switch asks again
    /// rather than leaving Delete hidden until channels change.
    #[test]
    fn a_failed_fetch_is_asked_again_and_an_old_answer_dropped() {
        let ws = WorkspaceId::new();
        let mut roles = MemberRoles::default();
        assert!(roles.ask_all(ws));
        assert!(!roles.ask_all(ws), "on its way");
        let old = roles.round;
        assert!(!roles.arrived(old, &Who::Everyone, None));
        assert!(roles.ask_all(ws), "failed: asked again");
        roles.forget();
        assert!(roles.ask_all(ws));
        let nobody = || Some((Vec::new(), Vec::new()));
        assert!(!roles.arrived(old, &Who::Everyone, nobody()), "from before");
        assert!(roles.arrived(roles.round, &Who::Everyone, nobody()));
        assert!(!roles.ask_all(ws), "here");
    }

    /// Someone in a voice room is asked about by themselves, once, and nobody else is.
    #[test]
    fn a_few_are_asked_for_by_themselves() {
        let ws = WorkspaceId::new();
        let kim = a_member("Kim", yapp_domain::Role::Moderator, &[]);
        let (user, gone, other) = (kim.user.id, UserId::new(), UserId::new());
        let mut roles = MemberRoles::default();
        assert_eq!(roles.ask(ws, &[user, gone]), [user, gone]);
        assert!(roles.ask(ws, &[user]).is_empty(), "on their way");
        let who = Who::These(vec![user, gone]);
        roles.arrived(roles.round, &who, Some((vec![kim], Vec::new())));
        assert_eq!(roles.level_here(ws, user), is(Level::Staff));
        assert_eq!(roles.level_here(ws, gone), LevelHere::Known(None));
        assert_eq!(roles.level_here(ws, other), LevelHere::Unknown);
        assert_eq!(roles.ask(ws, &[user, gone, other]), [other]);
        roles.arrived(roles.round, &Who::These(vec![other]), None);
        assert_eq!(roles.ask(ws, &[other]), [other], "failed: asked again");
        assert!(roles.ask_all(ws), "for Delete everyone is still needed");
        let nobody = Some((Vec::new(), Vec::new()));
        roles.arrived(roles.round, &Who::Everyone, nobody);
        assert!(roles.ask(ws, &[UserId::new()]).is_empty());
    }

    #[test]
    fn someones_roles_come_with_their_level() {
        let mut roles = built_ins();
        let host = a_role("Host", &[]);
        roles.push(host.clone());
        let kim = a_member("Kim", yapp_domain::Role::Moderator, &[host.id]);
        let tom = a_member("Tom", yapp_domain::Role::Member, &[]);
        let ws = WorkspaceId::new();
        let mut here = MemberRoles::default();
        let who = Who::These(here.ask(ws, &[kim.user.id, tom.user.id]));
        assert!(here.roles_of(ws, kim.user.id).is_empty(), "on their way");
        let answer = Some((vec![kim.clone(), tom.clone()], roles));
        here.arrived(here.round, &who, answer);
        let names = |user| -> Vec<_> {
            let looks = here.roles_of(ws, user).iter();
            looks.map(|l| l.name.to_string()).collect()
        };
        assert_eq!(names(kim.user.id), ["Moderator", "Host"]);
        assert!(names(tom.user.id).is_empty());
        assert!(here.roles_of(WorkspaceId::new(), kim.user.id).is_empty());
        // Their card needs all of it, and still has it once everyone's here.
        assert_eq!(
            here.member(ws, kim.user.id).map(|(m, r)| (m, r.len())),
            Some((&kim, 4))
        );
        let other = a_member("Ada", yapp_domain::Role::Admin, &[]);
        let all = vec![kim.clone(), other.clone()];
        here.arrived(here.round, &Who::Everyone, Some((all, built_ins())));
        assert!(here.member(ws, kim.user.id).is_some());
        assert!(here.member(ws, other.user.id).is_none());
    }
}
