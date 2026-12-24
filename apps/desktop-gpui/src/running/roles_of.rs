//! "Roles for Kim" on the People page, under the person's row ([`PersonRoles`]).

use gpui::{AppContext as _, Context, Entity};
use yapp_domain::UserId;

use super::RunPanel;
use crate::person_roles::{PersonRoles, PersonRolesEvent};
use crate::remote::Remote;

impl RunPanel {
    /// Show `user`'s roles under their row, saying `note` if there's something to say.
    pub(super) fn show_roles_of(
        &mut self,
        user: UserId,
        note: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Remote::Loaded(members) = &self.members else {
            return;
        };
        let Some(member) = members.iter().find(|m| m.user.id == user).cloned() else {
            return;
        };
        let place = (self.target.workspace, self.target.standing);
        let (rt, client, roles) = (self.rt.clone(), self.client.clone(), self.roles.clone());
        let theme = self.theme;
        let shown = cx.new(|cx| {
            let mut shown = PersonRoles::new(rt, client, theme, place, member, roles);
            if let Some(note) = note {
                shown.say(note, cx);
            }
            shown
        });
        cx.subscribe(&shown, |this, _, event: &PersonRolesEvent, cx| {
            match event {
                PersonRolesEvent::Changed => this.load(cx),
                PersonRolesEvent::Done => this.roles_of = None,
            }
            cx.notify();
        })
        .detach();
        self.roles_of = Some(shown);
        cx.notify();
    }

    /// The list came again: the card shows its person as they are now, or goes with them.
    pub(super) fn refresh_roles_of(&mut self, cx: &mut Context<Self>) {
        let (Some(shown), Remote::Loaded(members)) = (&self.roles_of, &self.members) else {
            return;
        };
        let user = shown.read(cx).user();
        match members.iter().find(|m| m.user.id == user).cloned() {
            Some(member) => {
                let (standing, roles) = (self.target.standing, self.roles.clone());
                shown.update(cx, |shown, cx| shown.refresh(standing, member, roles, cx));
            }
            None => self.roles_of = None,
        }
    }

    /// The card under `user`'s row, while it's theirs that are being set.
    pub(super) fn render_roles_of(
        &self,
        user: UserId,
        cx: &Context<Self>,
    ) -> Option<Entity<PersonRoles>> {
        let shown = self.roles_of.as_ref();
        shown.filter(|shown| shown.read(cx).user() == user).cloned()
    }
}

#[cfg(test)]
mod tests {
    use yapp_domain::{Role, Standing, Switch};

    use super::*;
    use crate::role_look::tests::{a_member, a_role, built_ins};
    use crate::theme::Theme;

    fn labels(cx: &mut gpui::VisualTestContext, role: &str) -> Vec<String> {
        cx.run_until_parked();
        let tree = crate::a11y_tree::tree(cx);
        let nodes = tree.with_role(role).into_iter();
        nodes.filter_map(|n| n.label.clone()).collect()
    }

    /// "Roles…" is in someone's menu only when there's a server with roles and it's yours
    /// to set theirs.
    #[gpui::test]
    fn the_menu_has_roles_only_when_theyre_yours_to_set(cx: &mut gpui::TestAppContext) {
        cx.update(crate::keys::bind_keys);
        let (rt, client, _dir) = crate::form::testing::offline_client();
        let kim = a_member("Kim", Role::Member, &[]);
        let target = super::super::RunTarget {
            workspace: yapp_domain::WorkspaceId::new(),
            workspace_name: "Gamers".into(),
            standing: Standing::built_in(Role::Admin),
            private_channel: None,
            open_channel: None,
            landing: None,
            page: crate::running::RunPage::People,
        };
        let (handle, known) = (crate::job::Jobs::on(rt.handle()), client.clone());
        let (view, cx) = cx.add_window_view(|window, cx| {
            RunPanel::new(handle, client, Theme::load(false), target, window, cx)
        });
        cx.update(|window, cx| {
            view.update(cx, |p, cx| {
                p._tasks.clear();
                p.members = Remote::Loaded(vec![kim.clone()]);
                p.person_keyed(&kim, window, cx);
            })
        });
        let offered = |cx: &mut gpui::VisualTestContext| {
            let items = labels(cx, "MenuItem");
            assert!(!items.is_empty(), "the menu is open");
            items.iter().any(|l| l.starts_with("Roles"))
        };
        assert!(!offered(cx), "a server without them");
        known.pretend_roles();
        view.update(cx, |_, cx| cx.notify());
        assert!(offered(cx));
        view.update(cx, |p, cx| {
            p.target.standing = Standing::built_in(Role::Member);
            cx.notify();
        });
        assert!(!offered(cx), "not a member's to set");
    }

    /// The panel of a moderator, with Kim, who has Host.
    #[gpui::test]
    fn someones_roles_are_in_their_row_and_set_in_a_card_under_it(cx: &mut gpui::TestAppContext) {
        cx.update(crate::keys::bind_keys);
        let (rt, client, _dir) = crate::form::testing::offline_client();
        client.pretend_roles();
        let host = a_role("Host", &[Switch::MovePeople]);
        let kim = a_member("Kim", Role::Member, &[host.id]);
        let user = kim.user.id;
        let mut roles = built_ins();
        roles.push(host);
        let target = super::super::RunTarget {
            workspace: yapp_domain::WorkspaceId::new(),
            workspace_name: "Gamers".into(),
            standing: Standing::built_in(Role::Moderator),
            private_channel: None,
            open_channel: None,
            landing: None,
            page: crate::running::RunPage::People,
        };
        let handle = crate::job::Jobs::on(rt.handle());
        let (view, cx) = cx.add_window_view(|window, cx| {
            RunPanel::new(handle, client, Theme::load(false), target, window, cx)
        });
        // Without asking the (absent) server.
        view.update(cx, |p, cx| {
            p._tasks.clear();
            p.people_arrived(Remote::Loaded(vec![kim.clone()]), roles.clone(), cx);
            cx.notify();
        });
        assert!(labels(cx, "Label").iter().any(|l| l == "Role: Host"));
        assert!(labels(cx, "Switch").is_empty());

        view.update(cx, |p, cx| p.show_roles_of(user, None, cx));
        assert!(labels(cx, "Group").iter().any(|l| l == "Roles for Kim"));
        assert_eq!(labels(cx, "Switch").len(), 1);

        // The list comes again with another name, and then without them.
        let mut renamed = kim;
        renamed.user.display_name = "Kimmy".into();
        view.update(cx, |p, cx| {
            p.members = Remote::Loaded(vec![renamed]);
            p.refresh_roles_of(cx);
        });
        assert!(labels(cx, "Group").iter().any(|l| l == "Roles for Kimmy"));
        view.update(cx, |p, cx| {
            p.members = Remote::Loaded(Vec::new());
            p.refresh_roles_of(cx);
            cx.notify();
        });
        assert!(labels(cx, "Switch").is_empty());
    }
}
