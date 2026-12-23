//! What a message author's menu lets you do about them in the workspace (#144), as the
//! members panel does: give them a built-in role, time them out, remove or ban them.
//! Offered once how they stand there is known (`crate::member_roles`), and only what your
//! standing allows; the server checks it all again. Remove and Ban ask first, Time out
//! asks how long in the members panel, and a new role is said in a toast with Undo. The
//! workspace's own roles are given from their profile card.

use std::rc::Rc;

use gpui::{Context, Window};
use yapp_domain::{Power, Role, UserId, WorkspaceId};
use yapp_protocol::http::UserDto;
use yapp_protocol::roles::WentRoleDto;

use super::{PersonAction, moderation_actions};
use crate::blocking::shown_name;
use crate::confirm::{Confirmation, asks};
use crate::person_roles::named;
use crate::shell::Shell;
use crate::ui::toast::OnUndo;

/// `role`, as in "Kim is … now".
fn as_said(role: Role) -> &'static str {
    match role {
        Role::Owner => "the owner",
        Role::Admin => "an admin",
        Role::Moderator => "a moderator",
        Role::Member | Role::Unknown => "a member",
    }
}

/// What to say once `who` was given `role`, with the workspace's own roles that `went`.
fn given(who: &str, role: Role, went: &[WentRoleDto]) -> String {
    let now = format!("{who} is {} now", as_said(role));
    match went {
        [] => now,
        went => format!("{now}, and no longer has {}", named(went)),
    }
}

impl Shell {
    /// `user`'s role in `workspace`, if they have one and it's known.
    fn known_role(&self, workspace: WorkspaceId, user: UserId) -> Option<Role> {
        let (member, _) = self.member_roles.member(workspace, user)?;
        Some(member.role)
    }

    /// Whether `workspace` lets you do any of this to anyone.
    pub(super) fn moderates(&self, workspace: WorkspaceId) -> bool {
        let any = [
            Power::ManageRoles,
            Power::TimeOut,
            Power::RemoveMember,
            Power::BanMember,
        ];
        let place = (self.workspaces.iter()).find(|w| w.id == workspace);
        place.is_some_and(|w| any.into_iter().any(|power| w.standing.may(power)))
    }

    /// What you may do about `user` in `workspace`: nothing until how they stand there is
    /// known, or if they've left.
    pub(super) fn may_moderate(&self, user: &UserDto, workspace: WorkspaceId) -> Vec<PersonAction> {
        let mine = (self.workspaces.iter()).find(|w| w.id == workspace);
        let theirs = self.member_roles.member(workspace, user.id);
        let (Some(mine), Some((member, _))) = (mine, theirs) else {
            return Vec::new();
        };
        let moderation = self.client.server_has_moderation();
        moderation_actions(self.client.user_id(), mine.standing, member, moderation)
    }

    /// `action`, one of [`Self::may_moderate`]'s, was chosen for `user`.
    pub(super) fn moderate(
        &mut self,
        action: PersonAction,
        user: UserDto,
        workspace: WorkspaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            PersonAction::SetRole(role) => self.give_role(&user, workspace, role, cx),
            PersonAction::TimeOut => self.ask_how_long_out(user, workspace, window, cx),
            PersonAction::Remove => self.ask_to_put_out(&user, workspace, false, window, cx),
            PersonAction::Ban => self.ask_to_put_out(&user, workspace, true, window, cx),
            _ => {}
        }
    }

    /// Make `user` a `role` in `workspace`; a toast offers Undo, unless roles of the
    /// workspace's own went with it: the old role wouldn't bring those back.
    fn give_role(
        &mut self,
        user: &UserDto,
        workspace: WorkspaceId,
        role: Role,
        cx: &mut Context<Self>,
    ) {
        let (client, id, person) = (self.client.clone(), user.id, user.clone());
        let before = self.known_role(workspace, id);
        let what = format!("{}'s role wasn't changed", shown_name(user));
        let job = async move { client.set_role(workspace, id, role).await };
        self.host_job(job, what, cx, move |this, went, cx| {
            this.look_again_at(workspace, id, cx);
            let text = given(shown_name(&person), role, &went);
            let undo = before
                .filter(|_| went.is_empty())
                .map(|before| -> OnUndo<Self> {
                    Rc::new(move |this, _, cx| this.give_role(&person, workspace, before, cx))
                });
            this.show_toast(text, undo, cx);
        });
    }

    /// Time out…: the members panel asks how long, and why.
    fn ask_how_long_out(
        &mut self,
        user: UserDto,
        workspace: WorkspaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.workspaces.iter().position(|w| w.id == workspace) else {
            return;
        };
        self.open_members_with(ws, None, None, window, cx);
        if let Some(panel) = self.members_panel() {
            panel.update(cx, |panel, cx| panel.start_time_out(user, cx));
        }
    }

    /// Remove `user` from `workspace`, or `ban` them from it, once you've said yes.
    fn ask_to_put_out(
        &mut self,
        user: &UserDto,
        workspace: WorkspaceId,
        ban: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(place) = (self.workspaces.iter()).find(|w| w.id == workspace) else {
            return;
        };
        let (id, name, place) = (user.id, shown_name(user).to_owned(), place.name.clone());
        let (ask, done) = match ban {
            true => (asks::ban(&name, &place), "banned"),
            false => (asks::remove_member(&name, &place), "removed"),
        };
        let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
            let client = this.client.clone();
            let job = async move {
                match ban {
                    true => client.ban(workspace, id, "").await,
                    false => client.remove_member(workspace, id).await,
                }
            };
            let said = format!("{name} was {done} from {place}");
            let what = format!("{name} wasn't {done}");
            this.host_job(job, what, cx, move |this, (), cx| {
                this.look_again_at(workspace, id, cx);
                this.show_toast(said, None, cx);
            });
        });
        self.ask(confirmation, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_role_says_which_of_the_workspace_s_own_went_with_it() {
        assert_eq!(given("Kim", Role::Admin, &[]), "Kim is an admin now");
        let host = WentRoleDto {
            id: yapp_domain::RoleId::new(),
            name: "Host".into(),
        };
        assert_eq!(
            given("Kim", Role::Member, &[host]),
            "Kim is a member now, and no longer has Host"
        );
    }
}
