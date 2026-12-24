//! Giving the person on a card roles, or taking them, on the card itself.

use gpui::{AppContext as _, Context, Window};
use yapp_domain::{Standing, UserId, WorkspaceId};
use yapp_protocol::http::MemberDto;
use yapp_protocol::roles::RoleDto;

use crate::person_roles::{PersonRoles, PersonRolesEvent, offers_roles};
use crate::shell::Shell;

/// What setting someone's roles needs to know.
pub(super) struct Settable {
    place: (WorkspaceId, Standing),
    member: MemberDto,
    roles: Vec<RoleDto>,
}

impl Shell {
    /// `user` in the workspace on screen, if they're here and their roles are yours to set.
    pub(super) fn settable_on_card(&self, user: UserId) -> Option<Settable> {
        let workspace = self.workspaces.get(self.ws_ix)?;
        let (member, roles) = self.member_roles.member(workspace.id, user)?;
        let may = offers_roles(&self.client, workspace.standing, member);
        may.then(|| Settable {
            place: (workspace.id, workspace.standing),
            member: member.clone(),
            roles: roles.to_vec(),
        })
    }

    pub(super) fn toggle_roles_on_card(
        &mut self,
        user: UserId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let settable = self.settable_on_card(user);
        let Some(card) = self.profile_card.open.as_mut() else {
            return;
        };
        if card.setting_roles.take().is_some() {
            cx.notify();
            return;
        }
        let Some(Settable {
            place,
            member,
            roles,
        }) = settable
        else {
            return;
        };
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let setting = cx.new(|_| PersonRoles::new(rt, client, theme, place, member, roles));
        cx.subscribe_in(
            &setting,
            window,
            move |this, _, event, window, cx| match event {
                PersonRolesEvent::Changed => this.look_again_at(place.0, user, cx),
                PersonRolesEvent::Done => {
                    if let Some(card) = this.profile_card.open.as_mut() {
                        card.setting_roles = None;
                        window.focus(&card.focus, cx);
                    }
                    cx.notify();
                }
            },
        )
        .detach();
        card.setting_roles = Some(setting);
        cx.notify();
    }

    /// The person on the open card came again: the switches show them as they are now, or go
    /// when their roles are no longer yours to set.
    pub(crate) fn refresh_card_roles(&mut self, cx: &mut Context<Self>) {
        let open = self.profile_card.open.as_ref();
        let Some((user, setting)) =
            open.and_then(|card| Some((card.user.id, card.setting_roles.clone()?)))
        else {
            return;
        };
        match self.settable_on_card(user) {
            Some(now) => {
                let standing = now.place.1;
                setting.update(cx, |setting, cx| {
                    setting.refresh(standing, now.member, now.roles, cx);
                });
            }
            None => {
                if let Some(card) = self.profile_card.open.as_mut() {
                    card.setting_roles = None;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use gpui::{Entity, TestAppContext, VisualTestContext};
    use yapp_client_core::cache::WorkspaceView;
    use yapp_domain::{Role, Switch};

    use super::*;
    use crate::profile_card::Opener;
    use crate::role_look::tests::{a_member, a_role, built_ins};

    fn switches(cx: &mut VisualTestContext) -> usize {
        cx.run_until_parked();
        crate::a11y_tree::tree(cx).with_role("Switch").len()
    }

    /// An admin's window with Kim's card open.
    #[gpui::test]
    fn roles_are_set_on_the_card_while_theyre_yours_to_set(cx: &mut TestAppContext) {
        cx.update(crate::keys::bind_keys);
        let (rt, client, _dir) = crate::form::testing::offline_client();
        client.pretend_roles();
        let handle = crate::job::Jobs::on(rt.handle());
        let (shell, cx): (Entity<Shell>, _) = cx.add_window_view(|window, cx| {
            Shell::new(handle, client, false, None, Rc::default(), window, cx)
        });
        let (ws, mut kim) = (WorkspaceId::new(), a_member("Kim", Role::Member, &[]));
        let user = kim.user.id;
        let mut roles = built_ins();
        roles.push(a_role("Host", &[Switch::MovePeople]));
        cx.update(|window, cx| {
            shell.update(cx, |s, cx| {
                s.workspaces = vec![WorkspaceView {
                    id: ws,
                    name: "Games".into(),
                    standing: Standing::built_in(Role::Admin),
                    channels: Vec::new(),
                }];
                s.open_profile_card(
                    kim.user.clone(),
                    Opener::Mention,
                    Default::default(),
                    window,
                    cx,
                );
                assert!(s.settable_on_card(user).is_none(), "not known yet");
                (s.member_roles).one_arrived_for_tests(ws, kim.clone(), roles.clone());
                s.toggle_roles_on_card(user, window, cx);
            })
        });
        assert_eq!(switches(cx), 1);

        // They're an admin by now, so no longer below you.
        kim.role = Role::Admin;
        kim.level = Some(yapp_domain::Level::Admin);
        shell.update(cx, |s, cx| {
            (s.member_roles).one_arrived_for_tests(ws, kim, roles);
            s.refresh_card_roles(cx);
            cx.notify();
        });
        assert_eq!(switches(cx), 0);
    }
}
