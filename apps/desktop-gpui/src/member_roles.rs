//! How high people stand in the workspace on screen, for acting on them: deleting others'
//! messages needs being above their author (the server checks it too), so Delete waits
//! until that's known (#274 review), and so does hosting voice. With it the roles each has,
//! for their profile card.
//!
//! A workspace may have thousands of members, so only Delete, which may be about anyone
//! who ever wrote there, fetches them all. A card and a voice room ask about those in them.

use std::collections::{HashMap, HashSet};

use gpui::Context;
use yapp_client_core::cache::MessageView;
use yapp_client_core::{ClientError, ClientHandle};
use yapp_domain::{ChannelId, Level, Power, UserId, WorkspaceId};
use yapp_protocol::http::MemberDto;
use yapp_protocol::roles::RoleDto;

use crate::message_actions::can_delete;
use crate::role_look::{RoleLook, held, held_when_seen};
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

/// One question to the server about people in `workspace`. Later ones have higher numbers.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Ask {
    workspace: WorkspaceId,
    who: Who,
    number: u64,
}

/// What came back: the people, and the workspace's roles.
type Answer = (Vec<MemberDto>, Vec<RoleDto>);

/// Those of a workspace's people that were needed.
#[derive(Default)]
struct People {
    here: HashMap<UserId, Person>,
    /// The workspace's roles, and the number of the ask they came with.
    roles: (u64, Vec<RoleDto>),
    /// Everyone is among `here`: who isn't there isn't in the workspace.
    all_here: bool,
    all_asked: bool,
    asked: HashSet<UserId>,
    /// The last ask about someone by themselves: what an earlier one brings later doesn't
    /// replace what's here.
    newest: HashMap<UserId, u64>,
}

/// Those of each workspace's people that were needed, forgotten when channels or roles
/// change.
#[derive(Default)]
pub struct MemberRoles {
    workspaces: HashMap<WorkspaceId, People>,
    /// How many times something was asked.
    asks: u64,
    /// The last ask before it was all forgotten: answers up to it are dropped.
    forgotten: u64,
    /// The roles people were last seen with, to draw until the server says again. Nothing
    /// is allowed by it: that's asked of `workspaces`.
    seen: HashMap<(WorkspaceId, UserId), Vec<RoleLook>>,
}

impl People {
    fn take(&mut self, ask: &Ask, (members, roles): Answer) {
        let is_old = |user: &UserId| self.newest.get(user).is_some_and(|n| *n > ask.number);
        let mut alone: HashSet<UserId> = (self.here.iter())
            .filter(|(_, person)| person.member.is_some())
            .map(|(user, _)| *user)
            .collect();
        match &ask.who {
            Who::Everyone => {
                self.here.retain(|user, _| is_old(user));
                self.all_here = true;
            }
            Who::These(users) => {
                let gone = users.iter().filter(|u| !is_old(u));
                let gone: Vec<_> = gone.map(|u| (*u, Person::default())).collect();
                self.here.extend(gone);
                alone.extend(users);
            }
        }
        for m in members {
            let user = m.user.id;
            if self.here.contains_key(&user) && is_old(&user) {
                continue;
            }
            let person = Person {
                level: Some(m.stands_at()),
                looks: held(&m, &roles),
                member: alone.contains(&user).then_some(m),
            };
            self.here.insert(user, person);
        }
        if ask.number >= self.roles.0 {
            self.roles = (ask.number, roles);
        }
    }
}

impl MemberRoles {
    /// How high `user` stands in `workspace`, if that's here.
    pub fn level_here(&self, workspace: WorkspaceId, user: UserId) -> LevelHere {
        let Some(people) = self.workspaces.get(&workspace) else {
            return LevelHere::Unknown;
        };
        match people.here.get(&user) {
            Some(person) => LevelHere::Known(person.level),
            None if people.all_here => LevelHere::Known(None),
            None => LevelHere::Unknown,
        }
    }

    /// The roles `user` has in `workspace` beyond every member's, to draw: as they were last
    /// seen until they're here. `None` if they were never seen.
    pub(crate) fn looks_of(&self, workspace: WorkspaceId, user: UserId) -> Option<&[RoleLook]> {
        let people = self.workspaces.get(&workspace);
        match people.and_then(|people| people.here.get(&user)) {
            Some(person) => Some(&person.looks),
            None if people.is_some_and(|people| people.all_here) => Some(&[]),
            None => self.seen.get(&(workspace, user)).map(Vec::as_slice),
        }
    }

    /// Have what this device remembers of `user`'s roles in `workspace`, if nothing newer is
    /// here.
    pub(crate) fn seen_before(
        &mut self,
        workspace: WorkspaceId,
        user: UserId,
        client: &ClientHandle,
    ) {
        if self.looks_of(workspace, user).is_none()
            && let Some((member, roles)) = client.remembered_member(workspace, user)
        {
            let looks = held_when_seen(&member, &roles);
            self.seen.insert((workspace, user), looks);
        }
    }

    /// Whether the server was asked about `user` in `workspace` and has yet to answer.
    pub(crate) fn is_coming(&self, workspace: WorkspaceId, user: UserId) -> bool {
        (self.workspaces.get(&workspace)).is_some_and(|people| people.asked.contains(&user))
    }

    /// `user` as the server has them in `workspace`, with the roles there are, if they were
    /// asked about by themselves.
    pub(crate) fn member(
        &self,
        workspace: WorkspaceId,
        user: UserId,
    ) -> Option<(&MemberDto, &[RoleDto])> {
        let people = self.workspaces.get(&workspace)?;
        let person = people.here.get(&user)?;
        Some((person.member.as_ref()?, &people.roles.1))
    }

    /// Ask for everyone again when they're needed. How they looked stays until then.
    pub fn forget(&mut self) {
        for (workspace, people) in self.workspaces.drain() {
            let looks = people
                .here
                .into_iter()
                .map(|(user, person)| (user, person.looks));
            (self.seen).extend(looks.map(|(user, looks)| ((workspace, user), looks)));
        }
        self.forgotten = self.asks;
    }

    fn next(&mut self, workspace: WorkspaceId, who: Who) -> Ask {
        self.asks += 1;
        Ask {
            workspace,
            who,
            number: self.asks,
        }
    }

    /// Start asking for everyone in `workspace`, unless they're here or on their way.
    fn ask_all(&mut self, workspace: WorkspaceId) -> Option<Ask> {
        let people = self.workspaces.entry(workspace).or_default();
        let asked = std::mem::replace(&mut people.all_asked, true);
        (!asked).then(|| self.next(workspace, Who::Everyone))
    }

    /// Start asking for those of `users` in `workspace` who aren't here or on their way.
    fn ask(&mut self, workspace: WorkspaceId, users: &[UserId]) -> Option<Ask> {
        let people = self.workspaces.entry(workspace).or_default();
        if people.all_here {
            return None;
        }
        let missing = |u: &&UserId| !people.here.contains_key(u) && !people.asked.contains(u);
        let missing: Vec<UserId> = users.iter().filter(missing).copied().collect();
        people.asked.extend(&missing);
        (!missing.is_empty()).then(|| self.next(workspace, Who::These(missing)))
    }

    /// Ask about `user` in `workspace`, though they may be here or on their way: from now
    /// on only this answer, or a later one, replaces what's here of them.
    fn ask_again(&mut self, workspace: WorkspaceId, user: UserId) -> Ask {
        let ask = self.next(workspace, Who::These(vec![user]));
        let people = self.workspaces.entry(workspace).or_default();
        people.newest.insert(user, ask.number);
        people.asked.insert(user);
        ask
    }

    /// The answer to `ask`, or `None`: it failed, so the next ask tries again. Kept only if
    /// nothing was forgotten since. Returns whether anything changed.
    fn arrived(&mut self, ask: &Ask, answer: Option<Answer>) -> bool {
        if ask.number <= self.forgotten {
            return false;
        }
        let people = self.workspaces.entry(ask.workspace).or_default();
        match &ask.who {
            Who::Everyone => people.all_asked = answer.is_some(),
            // Still on their way if they were asked about again since.
            Who::These(users) => (people.asked)
                .retain(|u| !users.contains(u) || people.newest.get(u) > Some(&ask.number)),
        }
        let Some(answer) = answer else {
            return false;
        };
        people.take(ask, answer);
        true
    }

    /// Everyone in `workspace` is here or on their way.
    #[cfg(test)]
    pub(crate) fn has_all_for_tests(&self, workspace: WorkspaceId) -> bool {
        self.workspaces
            .get(&workspace)
            .is_some_and(|people| people.all_asked)
    }

    /// As if `member` had just been asked about by themselves.
    #[cfg(test)]
    pub(crate) fn one_arrived_for_tests(
        &mut self,
        workspace: WorkspaceId,
        member: MemberDto,
        roles: Vec<RoleDto>,
    ) {
        let ask = self.ask_again(workspace, member.user.id);
        self.arrived(&ask, Some((vec![member], roles)));
    }

    /// As if everyone in `workspace` had just arrived.
    #[cfg(test)]
    pub(crate) fn arrived_for_tests(&mut self, workspace: WorkspaceId, levels: &[(UserId, Level)]) {
        let person = |level| Person {
            level: Some(level),
            ..Person::default()
        };
        let people = People {
            here: levels.iter().map(|(u, l)| (*u, person(*l))).collect(),
            all_asked: true,
            all_here: true,
            ..People::default()
        };
        self.workspaces.insert(workspace, people);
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

    /// Fetch the roles in `channel`'s workspace, if you may delete others' messages there
    /// or change their events, and they aren't here already.
    pub(crate) fn load_member_roles(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        let Some(workspace) = self
            .workspaces
            .iter()
            .find(|w| w.channels.iter().any(|c| c.id == channel))
        else {
            return;
        };
        let (ws, standing) = (workspace.id, workspace.standing);
        if (standing.may(Power::DeleteOthersMessages) || standing.may(Power::ManageEvents))
            && !self.fixture
            && let Some(ask) = self.member_roles.ask_all(ws)
        {
            self.fetch_people(ask, cx);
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
        if let Some(ask) = self.member_roles.ask(ws, users) {
            self.fetch_people(ask, cx);
        }
    }

    /// [`Self::load_roles_of`] one person on whom you're about to look or act, though they
    /// may be here: nobody is told when someone else's roles change.
    pub(crate) fn look_again_at(&mut self, ws: WorkspaceId, user: UserId, cx: &mut Context<Self>) {
        if !self.fixture {
            let ask = self.member_roles.ask_again(ws, user);
            self.fetch_people(ask, cx);
        }
    }

    /// What decides on acting on others, for the channel, the card and the voice rooms on
    /// screen: asked for when channels or roles changed, or how you stand among them did.
    pub(crate) fn load_levels(&mut self, cx: &mut Context<Self>) {
        if let Some(channel) = self.channel {
            self.load_member_roles(channel, cx);
        }
        self.load_card_roles(cx);
        self.load_roles_in_voice(cx);
    }

    fn fetch_people(&mut self, ask: Ask, cx: &mut Context<Self>) {
        let (client, ws, who) = (self.client.clone(), ask.workspace, ask.who.clone());
        let job = self.rt.spawn(async move {
            let members = match &who {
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
                // Without an answer, what waited for it stops waiting.
                cx.notify();
                if this.member_roles.arrived(&ask, answer) {
                    this.refresh_card_roles(cx);
                    this.tell_whats_allowed(cx);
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
        let ask = roles.ask_all(ws).unwrap();
        assert_eq!(roles.level_here(ws, admin), LevelHere::Unknown, "loading");
        roles.arrived(&ask, Some((vec![ina], Vec::new())));
        assert_eq!(roles.level_here(ws, admin), is(Level::Admin));
        assert_eq!(roles.level_here(ws, gone), LevelHere::Known(None));
        assert_eq!(roles.level_here(other, admin), LevelHere::Unknown);
        roles.forget();
        assert_eq!(roles.level_here(ws, admin), LevelHere::Unknown);
    }

    /// The menu of someone in a voice room elsewhere asks about them there.
    #[test]
    fn looking_at_someone_elsewhere_forgets_nobody_here() {
        let (ws, other) = (WorkspaceId::new(), WorkspaceId::new());
        let (admin, kim) = (
            UserId::new(),
            a_member("Kim", yapp_domain::Role::Member, &[]),
        );
        let mut roles = MemberRoles::default();
        roles.arrived_for_tests(ws, &[(admin, Level::Admin)]);
        roles.one_arrived_for_tests(other, kim.clone(), built_ins());
        assert!(roles.member(other, kim.user.id).is_some());
        assert_eq!(roles.level_here(ws, admin), is(Level::Admin));
        assert!(roles.has_all_for_tests(ws) && !roles.has_all_for_tests(other));
        assert_eq!(roles.level_here(other, admin), LevelHere::Unknown);
    }

    /// A switch was turned while an answer from before was on its way: it doesn't turn back.
    #[test]
    fn what_was_asked_before_replaces_nothing_newer() {
        let ws = WorkspaceId::new();
        let host = a_role("Host", &[]);
        let kim = a_member("Kim", yapp_domain::Role::Member, &[]);
        let mut with = kim.clone();
        with.roles = vec![host.id];
        let user = kim.user.id;
        let has = |here: &MemberRoles| here.member(ws, user).map(|(m, _)| m.roles.len());
        let answer = |m: &MemberDto| Some((vec![m.clone()], vec![host.clone()]));

        let mut here = MemberRoles::default();
        let (all, before) = (here.ask_all(ws).unwrap(), here.ask_again(ws, user));
        here.arrived(&before, answer(&kim));
        let after = here.ask_again(ws, user);
        // The switch shows them with it already.
        here.arrived(&after, answer(&with));
        for old in [&before, &all] {
            here.arrived(old, answer(&kim));
            assert_eq!(has(&here), Some(1), "{old:?}");
        }
        // An old answer is better than none.
        let mut here = MemberRoles::default();
        let all = here.ask_all(ws).unwrap();
        let later = here.ask_again(ws, user);
        here.arrived(&all, answer(&kim));
        assert_eq!(here.level_here(ws, user), is(Level::Member));
        here.arrived(&later, None);
        assert_eq!(here.level_here(ws, user), is(Level::Member));
    }

    /// #274 re-review: a failed fetch is forgotten, so the next switch asks again
    /// rather than leaving Delete hidden until channels change.
    #[test]
    fn a_failed_fetch_is_asked_again_and_an_old_answer_dropped() {
        let ws = WorkspaceId::new();
        let mut roles = MemberRoles::default();
        let first = roles.ask_all(ws).unwrap();
        assert!(roles.ask_all(ws).is_none(), "on its way");
        assert!(!roles.arrived(&first, None));
        let old = roles.ask_all(ws).expect("failed: asked again");
        roles.forget();
        let new = roles.ask_all(ws).unwrap();
        let nobody = || Some((Vec::new(), Vec::new()));
        assert!(!roles.arrived(&old, nobody()), "from before");
        assert!(roles.arrived(&new, nobody()));
        assert!(roles.ask_all(ws).is_none(), "here");
    }

    /// Someone in a voice room is asked about by themselves, once, and nobody else is.
    #[test]
    fn a_few_are_asked_for_by_themselves() {
        let ws = WorkspaceId::new();
        let kim = a_member("Kim", yapp_domain::Role::Moderator, &[]);
        let (user, gone, other) = (kim.user.id, UserId::new(), UserId::new());
        let mut roles = MemberRoles::default();
        let two = roles.ask(ws, &[user, gone]).unwrap();
        assert_eq!(two.who, Who::These(vec![user, gone]));
        assert!(roles.ask(ws, &[user]).is_none(), "on their way");
        roles.arrived(&two, Some((vec![kim], Vec::new())));
        assert_eq!(roles.level_here(ws, user), is(Level::Staff));
        assert_eq!(roles.level_here(ws, gone), LevelHere::Known(None));
        assert_eq!(roles.level_here(ws, other), LevelHere::Unknown);
        let one = roles.ask(ws, &[user, gone, other]).unwrap();
        assert_eq!(one.who, Who::These(vec![other]));
        roles.arrived(&one, None);
        let again = roles.ask(ws, &[other]);
        assert!(again.is_some(), "failed: asked again");
        let all = roles.ask_all(ws);
        let all = all.expect("for Delete everyone is still needed");
        roles.arrived(&all, Some((Vec::new(), Vec::new())));
        assert!(roles.ask(ws, &[UserId::new()]).is_none());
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
        let ask = here.ask(ws, &[kim.user.id, tom.user.id]).unwrap();
        assert_eq!(here.looks_of(ws, kim.user.id), None, "on their way");
        let answer = Some((vec![kim.clone(), tom.clone()], roles));
        here.arrived(&ask, answer);
        let names = |user| -> Vec<_> {
            let looks = here.looks_of(ws, user).unwrap_or_default().iter();
            looks.map(|l| l.name.to_string()).collect()
        };
        assert_eq!(names(kim.user.id), ["Moderator", "Host"]);
        assert!(names(tom.user.id).is_empty());
        assert_eq!(here.looks_of(WorkspaceId::new(), kim.user.id), None);
        // Their card needs all of it, and still has it once everyone's here.
        assert_eq!(
            here.member(ws, kim.user.id).map(|(m, r)| (m, r.len())),
            Some((&kim, 4))
        );
        let other = a_member("Ada", yapp_domain::Role::Admin, &[]);
        let all = vec![kim.clone(), other.clone()];
        let everyone = here.ask_all(ws).unwrap();
        here.arrived(&everyone, Some((all, built_ins())));
        assert!(here.member(ws, kim.user.id).is_some());
        assert!(here.member(ws, other.user.id).is_none());
    }
}
