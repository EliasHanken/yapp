//! "Roles for Kim" in the members panel: every role of the workspace's own with a switch,
//! under the person's row. It counts at once, and the same switch takes it back.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Role as AriaRole, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use yapp_domain::{Power, Role, Standing, Switches, UserId};
use yapp_protocol::http::MemberDto;
use yapp_protocol::roles::{RoleDto, WentRoleDto};

use super::MembersPanel;
use crate::blocking::shown_name;
use crate::role_look::{glyph, tile};
use crate::settings::roles::{listed, may_give, may_take, taken_line, turns_on};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::switch::switch_row;

/// Whether `me`, at `standing`, may give `to` roles at all, or take them.
pub(super) fn may_set_roles(me: UserId, standing: Standing, to: &MemberDto) -> bool {
    standing.may(Power::ManageRoles)
        && !to.user.bot
        && (to.user.id == me || standing.level().outranks(Some(to.stands_at())))
}

/// What having `role` means for `who`, in a line.
fn means(role: &RoleDto, who: &str) -> String {
    let on: Switches = turns_on(role);
    let does: Vec<&str> = on.iter().map(|s| s.words()).collect();
    match (does.is_empty(), on.make_staff()) {
        (true, _) => "No extra powers".to_owned(),
        (false, true) => format!("Makes {who} staff: {}", does.join(", ")),
        (false, false) => format!("May {}", does.join(", ")),
    }
}

/// What to say once `who` was given the built-in `role`, with the roles that `went`.
pub(super) fn lowered_line(who: &str, role: Role, went: &[WentRoleDto]) -> Option<String> {
    let now = match role {
        Role::Admin => "an admin",
        Role::Moderator => "a moderator",
        _ => "a member",
    };
    (!went.is_empty()).then(|| {
        format!(
            "{who} is {now} now, and no longer has {}. You can give a role back here.",
            listed(went)
        )
    })
}

impl MembersPanel {
    pub(super) fn show_roles_of(&mut self, user: UserId, cx: &mut Context<Self>) {
        self.roles_of = Some(user);
        self.roles_note = None;
        cx.notify();
    }

    fn set_role_held(
        &mut self,
        member: &MemberDto,
        role: &RoleDto,
        held: bool,
        cx: &mut Context<Self>,
    ) {
        let (user, who) = (member.user.id, shown_name(&member.user).to_owned());
        let (id, name) = (role.id, role.name.clone());
        let (client, ws) = (self.client.clone(), self.target.workspace);
        self.roles_note = None;
        self.act_then(
            async move { client.set_role_held(ws, user, id, held).await },
            move |this, went, cx| {
                match held {
                    true => this.gave.insert((id, user)),
                    false => this.gave.remove(&(id, user)),
                };
                this.roles_note = Some(match held {
                    true => format!("{who} has {name} now."),
                    false => taken_line(&who, &name, &went),
                });
                this.load(cx);
            },
            cx,
        );
    }

    /// The card under `member`'s row, while it's theirs that are being set.
    pub(super) fn render_roles_of(
        &self,
        member: &MemberDto,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.roles_of != Some(member.user.id) {
            return None;
        }
        let t = self.theme;
        let c = t.colors;
        let who = shown_name(&member.user);
        let own: Vec<&RoleDto> = (self.roles.iter())
            .filter(|r| r.built_in.is_none())
            .collect();
        let none = own.is_empty().then(|| {
            crate::settings::helper_text(
                "There are no roles here yet. Make one in Settings › Roles.",
                &t,
            )
        });
        let rows: Vec<_> = own
            .into_iter()
            .map(|role| {
                let has = member.roles.contains(&role.id);
                let gave = self.gave.contains(&(role.id, member.user.id));
                let may = match has {
                    true => may_take(self.me, self.target.standing, role, member, gave),
                    false => may_give(self.me, self.target.standing, role, member),
                };
                let (role, member) = (role.clone(), member.clone());
                switch_row(
                    SharedString::from(format!("role-of-{}", role.id)),
                    tile(glyph(role.icon).0, role.colour, 24.0, &t),
                    role.name.clone(),
                    Some(means(&role, who).into()),
                    has,
                    may,
                    &t,
                )
                .when(may, |d| {
                    d.on_click(cx.listener(move |this, _, _, cx| {
                        this.set_role_held(&member, &role, !has, cx)
                    }))
                })
            })
            .collect();
        let note = self.roles_note.clone().map(|said| {
            div()
                .id("roles-of-note")
                .role(AriaRole::Status)
                .aria_label(SharedString::from(said.clone()))
                .text_color(c.muted)
                .child(said)
        });
        let title = SharedString::from(format!("Roles for {who}"));
        Some(
            crate::settings::choice_card(&t)
                .id("roles-of")
                .role(AriaRole::Group)
                .aria_label(title.clone())
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
                .child(crate::settings::helper_text("It counts at once.", &t))
                .children(note)
                .child(div().flex().flex_col().gap(px(2.0)).children(rows))
                .children(none)
                .child(div().flex().justify_end().pt(Theme::space(1)).child(
                    button::secondary_button("roles-of-done", "Done", &t).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.roles_of = None;
                            this.roles_note = None;
                            cx.notify();
                        },
                    )),
                ))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use yapp_domain::{Level, RoleId, Switch};

    use super::*;
    use crate::role_look::tests::{a_member, a_role};

    #[test]
    fn a_role_says_what_it_means_for_them() {
        let says = |switches: &[Switch]| means(&a_role("Host", switches), "Kim");
        assert_eq!(says(&[]), "No extra powers");
        assert_eq!(says(&[Switch::MovePeople]), "May move people");
        let staff = says(&[Switch::MovePeople, Switch::TimeOut]);
        assert_eq!(staff, "Makes Kim staff: move people, time people out");
    }

    #[test]
    fn roles_are_set_for_people_below_you_and_yourself() {
        let has = Switches::of(&[Switch::ManageRoles]);
        let standing = Standing::said(Role::Member, Level::Staff, has);
        let me = a_member("Me", Role::Member, &[RoleId::new()]);
        let tom = a_member("Tom", Role::Member, &[]);
        let ada = a_member("Ada", Role::Admin, &[]);
        let may = |to: &MemberDto| may_set_roles(me.user.id, standing, to);
        assert!(may(&me) && may(&tom) && !may(&ada));
        let member = Standing::built_in(Role::Member);
        assert!(!may_set_roles(me.user.id, member, &tom));
    }

    #[test]
    fn someone_lowered_is_said_with_what_went() {
        let went = [WentRoleDto {
            id: RoleId::new(),
            name: "Everything".into(),
        }];
        let line = lowered_line("Erin", Role::Member, &went).unwrap();
        assert!(line.starts_with("Erin is a member now, and no longer has Everything."));
        assert_eq!(lowered_line("Erin", Role::Moderator, &[]), None);
    }

    fn labels(cx: &mut gpui::VisualTestContext, role: &str) -> Vec<String> {
        let tree = crate::a11y_tree::tree(cx);
        let nodes = tree.with_role(role).into_iter();
        nodes.filter_map(|n| n.label.clone()).collect()
    }

    /// The panel of an admin, with Kim, who has Host, and the roles Host and Everything.
    #[gpui::test]
    fn someones_roles_are_in_their_row_and_set_in_a_card_under_it(cx: &mut gpui::TestAppContext) {
        cx.update(crate::text_input::bind_keys);
        let (rt, client, _dir) = crate::form::testing::offline_client();
        client.pretend_roles();
        let host = a_role("Host", &[Switch::MovePeople]);
        let whole = a_role("Whole place", &[Switch::ManageRoles]);
        let kim = a_member("Kim", Role::Member, &[host.id]);
        let user = kim.user.id;
        let mut roles = crate::role_look::tests::built_ins();
        roles.extend([host, whole]);
        let target = super::super::MembersTarget {
            workspace: yapp_domain::WorkspaceId::new(),
            workspace_name: "Gamers".into(),
            standing: Standing::built_in(Role::Moderator),
            private_channel: None,
            landing: None,
        };
        let handle = rt.handle().clone();
        let (view, cx) = cx.add_window_view(|_, cx| {
            MembersPanel::new(handle, client, Theme::load(false), target, cx)
        });
        // Without asking the (absent) server.
        view.update(cx, |p, cx| {
            p._tasks.clear();
            p.members = crate::remote::Remote::Loaded(vec![kim]);
            p.roles = roles;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(labels(cx, "Label").iter().any(|l| l == "Role: Host"));
        assert!(labels(cx, "Switch").is_empty());

        view.update(cx, |p, cx| p.show_roles_of(user, cx));
        cx.run_until_parked();
        assert!(labels(cx, "Group").iter().any(|l| l == "Roles for Kim"));
        let switches = labels(cx, "Switch");
        assert_eq!(switches.len(), 2, "not the built-in ones: {switches:?}");
        assert!(switches[0].starts_with("Host"), "{switches:?}");
        assert!(switches[1].contains("Makes Kim staff"), "{switches:?}");
    }
}
