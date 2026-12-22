//! How high everyone stands in the open channel's workspace, for those who delete others'
//! messages there: that needs being above the author (the server checks it too), so
//! Delete waits until that's known (#274 review). With it the roles each has, for their
//! profile card.

use std::collections::HashMap;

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

/// Everyone in a workspace, as far as roles go.
#[derive(Default)]
struct People {
    levels: HashMap<UserId, Level>,
    /// The roles of those who have more than every member has.
    roles: HashMap<UserId, Vec<RoleLook>>,
}

impl People {
    fn of(members: &[MemberDto], roles: &[RoleDto]) -> People {
        let held = members.iter().map(|m| (m.user.id, held(m, roles)));
        People {
            levels: (members.iter().map(|m| (m.user.id, m.stands_at()))).collect(),
            roles: held.filter(|(_, looks)| !looks.is_empty()).collect(),
        }
    }
}

/// One workspace's people, fetched once and forgotten when channels or roles change.
#[derive(Default)]
pub struct MemberRoles {
    workspace: Option<WorkspaceId>,
    people: Option<People>,
}

impl MemberRoles {
    /// How high `user` stands in `workspace`, if its people are here.
    pub fn level_here(&self, workspace: WorkspaceId, user: UserId) -> LevelHere {
        match self.people_of(workspace) {
            Some(people) => LevelHere::Known(people.levels.get(&user).copied()),
            None => LevelHere::Unknown,
        }
    }

    /// The roles `user` has in `workspace` beyond every member's; none until they're here.
    pub(crate) fn roles_of(&self, workspace: WorkspaceId, user: UserId) -> &[RoleLook] {
        self.people_of(workspace)
            .and_then(|people| people.roles.get(&user))
            .map_or(&[], Vec::as_slice)
    }

    fn people_of(&self, workspace: WorkspaceId) -> Option<&People> {
        self.people
            .as_ref()
            .filter(|_| self.workspace == Some(workspace))
    }

    pub fn forget(&mut self) {
        *self = MemberRoles::default();
    }

    /// Start asking for `workspace`'s roles. Returns false if they're here or on their
    /// way already.
    fn ask(&mut self, workspace: WorkspaceId) -> bool {
        if self.workspace == Some(workspace) {
            return false;
        }
        *self = MemberRoles {
            workspace: Some(workspace),
            people: None,
        };
        true
    }

    /// As if `workspace`'s roles had just arrived.
    #[cfg(test)]
    pub(crate) fn arrived_for_tests(&mut self, workspace: WorkspaceId, levels: &[(UserId, Level)]) {
        self.ask(workspace);
        let people = People {
            levels: levels.iter().copied().collect(),
            ..People::default()
        };
        self.arrived(workspace, Some(people));
    }

    /// `workspace`'s roles arrived, or `None`: fetching them failed, so the next ask
    /// tries again. Kept only if no newer ask (another workspace, or after a change)
    /// owns the cache. Returns whether anything changed.
    fn arrived(&mut self, workspace: WorkspaceId, people: Option<People>) -> bool {
        if self.workspace != Some(workspace) {
            return false;
        }
        match people {
            Some(people) => self.people = Some(people),
            None => self.forget(),
        }
        true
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
        if standing.may(Power::DeleteOthersMessages) {
            self.load_roles_of(ws, cx);
        }
    }

    /// Fetch the roles in `ws`, if they aren't here or on their way.
    pub(crate) fn load_roles_of(&mut self, ws: WorkspaceId, cx: &mut Context<Self>) {
        if self.fixture || !self.member_roles.ask(ws) {
            return;
        }
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            let members = client.members(ws).await?;
            let roles = match client.server_has_roles() {
                true => client.roles(ws).await?,
                false => Vec::new(),
            };
            Ok::<_, ClientError>(People::of(&members, &roles))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let people = match result {
                Ok(Ok(people)) => Some(people),
                // Delete stays hidden on others' messages until the next switch asks again.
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
                if this.member_roles.arrived(ws, people) {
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

    fn one(user: UserId, level: Level) -> People {
        People {
            levels: HashMap::from([(user, level)]),
            ..People::default()
        }
    }

    #[test]
    fn a_level_is_known_only_for_the_workspace_fetched() {
        let (ws, other) = (WorkspaceId::new(), WorkspaceId::new());
        let (admin, gone) = (UserId::new(), UserId::new());
        let mut roles = MemberRoles::default();
        assert_eq!(roles.level_here(ws, admin), LevelHere::Unknown);
        roles.workspace = Some(ws);
        assert_eq!(
            roles.level_here(ws, admin),
            LevelHere::Unknown,
            "still loading"
        );
        roles.people = Some(one(admin, Level::Admin));
        assert_eq!(
            roles.level_here(ws, admin),
            LevelHere::Known(Some(Level::Admin))
        );
        assert_eq!(
            roles.level_here(ws, gone),
            LevelHere::Known(None),
            "not a member"
        );
        assert_eq!(roles.level_here(other, admin), LevelHere::Unknown);
        roles.forget();
        assert_eq!(roles.level_here(ws, admin), LevelHere::Unknown);
    }

    /// #274 re-review: a failed fetch is forgotten, so the next switch asks again
    /// rather than leaving Delete hidden until channels change.
    #[test]
    fn a_failed_fetch_is_asked_again() {
        let (ws, other) = (WorkspaceId::new(), WorkspaceId::new());
        let admin = UserId::new();
        let mut roles = MemberRoles::default();
        assert!(roles.ask(ws));
        assert!(!roles.ask(ws), "on its way");
        assert!(roles.arrived(ws, None));
        assert!(roles.ask(ws), "failed: asked again");
        assert!(
            !roles.arrived(other, None),
            "another workspace's answer is dropped"
        );
        assert!(roles.arrived(ws, Some(one(admin, Level::Admin))));
        assert_eq!(
            roles.level_here(ws, admin),
            LevelHere::Known(Some(Level::Admin))
        );
        assert!(!roles.ask(ws), "here");
    }

    #[test]
    fn someones_roles_are_here_with_the_rest_of_their_workspace() {
        let mut roles = built_ins();
        let host = a_role("Host", &[]);
        roles.push(host.clone());
        let kim = a_member("Kim", yapp_domain::Role::Moderator, &[host.id]);
        let tom = a_member("Tom", yapp_domain::Role::Member, &[]);
        let ws = WorkspaceId::new();
        let mut here = MemberRoles::default();
        assert!(here.ask(ws));
        assert!(here.roles_of(ws, kim.user.id).is_empty(), "on their way");
        here.arrived(ws, Some(People::of(&[kim.clone(), tom.clone()], &roles)));
        let names = |user| -> Vec<_> {
            let looks = here.roles_of(ws, user).iter();
            looks.map(|l| l.name.to_string()).collect()
        };
        assert_eq!(names(kim.user.id), ["Moderator", "Host"]);
        assert!(names(tom.user.id).is_empty());
        assert!(here.roles_of(WorkspaceId::new(), kim.user.id).is_empty());
    }
}
