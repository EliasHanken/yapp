//! What a message author's menu lets you do about them in the workspace (#144), as the
//! members panel does: give them a role, time them out, remove or ban them. Offered once
//! their role is known (`crate::member_roles`), and only what yours allows; the server
//! checks it all again. Remove and Ban ask first, Time out asks how long in the members
//! panel, and a new role is said in a toast with Undo.

use std::rc::Rc;

use gpui::{Context, Window};
use yapp_domain::{Role, UserId, WorkspaceId};
use yapp_protocol::http::{MemberDto, UserDto};

use super::{PersonAction, moderation_actions};
use crate::blocking::shown_name;
use crate::confirm::{Confirmation, asks};
use crate::member_roles::RoleHere;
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

impl Shell {
    /// `user`'s role in `workspace`, if they have one and it's known.
    fn known_role(&self, workspace: WorkspaceId, user: UserId) -> Option<Role> {
        match self.member_roles.role_here(workspace, user) {
            RoleHere::Known(role) => role,
            RoleHere::Unknown => None,
        }
    }

    /// What you may do about `user` in `workspace`: nothing until their role is known,
    /// or if they've left.
    pub(super) fn may_moderate(&self, user: &UserDto, workspace: WorkspaceId) -> Vec<PersonAction> {
        let mine = (self.workspaces.iter()).find(|w| w.id == workspace);
        let (Some(mine), Some(role)) = (mine, self.known_role(workspace, user.id)) else {
            return Vec::new();
        };
        let member = MemberDto {
            user: user.clone(),
            role,
        };
        let moderation = self.client.server_has_moderation();
        moderation_actions(self.client.user_id(), mine.role, &member, moderation)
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

    /// Make `user` a `role` in `workspace`; a toast offers Undo.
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
        self.host_job(job, what, cx, move |this, (), cx| {
            this.reload_roles(cx);
            let text = format!("{} is {} now", shown_name(&person), as_said(role));
            let undo = before.map(|before| -> OnUndo<Self> {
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
                this.reload_roles(cx);
                this.show_toast(said, None, cx);
            });
        });
        self.ask(confirmation, window, cx);
    }

    /// Someone's role changed here: ask again for those the open channel needs (you may
    /// have gone to another workspace since).
    fn reload_roles(&mut self, cx: &mut Context<Self>) {
        self.member_roles.forget();
        if let Some(channel) = self.channel {
            self.load_member_roles(channel, cx);
        }
        self.load_roles_in_voice(cx);
    }
}
