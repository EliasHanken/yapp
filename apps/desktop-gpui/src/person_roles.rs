//! The roles of one person, each of the workspace's own with a switch: "Roles for Kim". It
//! counts at once, and the same switch takes it back. What may be given or taken is
//! [`yapp_client_core::role_rules`]'s to say; the lines about it are here, for the Roles
//! page too.

use std::collections::HashMap;

use gpui::{
    Context, Div, EventEmitter, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role as AriaRole, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div, prelude::FluentBuilder as _,
    px,
};
use yapp_client_core::ClientHandle;
use yapp_client_core::role_rules::{may_give, may_take, turns_on};
use yapp_domain::{Power, Role, RoleId, Standing, Switch, Switches, UserId, WorkspaceId};
use yapp_protocol::http::MemberDto;
use yapp_protocol::roles::{RoleDto, StillRoleDto, WentRoleDto};

use crate::blocking::shown_name;
use crate::errors;
use crate::role_look::{glyph, listed, tile};
use crate::settings::ai_tools::notice_line;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::switch::switch_row;

/// Whether to offer setting `to`'s roles, to you at `standing`.
pub(crate) fn offers_roles(client: &ClientHandle, standing: Standing, to: &MemberDto) -> bool {
    client.server_has_roles() && may_set_roles(client.user_id(), standing, to)
}

/// Whether `me`, at `standing`, may give `to` roles at all, or take one they gave them.
fn may_set_roles(me: UserId, standing: Standing, to: &MemberDto) -> bool {
    let level = to.stands_at();
    let gave = !to.given_by_you.is_empty() && standing.level().is_at_least(level);
    standing.may(Power::ManageRoles)
        && !to.user.bot
        && (to.user.id == me || standing.level().outranks(Some(level)) || gave)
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
pub(crate) fn lowered_line(who: &str, role: Role, went: &[WentRoleDto]) -> Option<String> {
    let now = match role {
        Role::Admin => "an admin",
        Role::Moderator => "a moderator",
        _ => "a member",
    };
    (!went.is_empty()).then(|| {
        format!(
            "{who} is {now} now, and no longer has {}. You can give a role back here.",
            named(went)
        )
    })
}

/// What to say once `who` lost the role `name`, with the roles that `went` along: those
/// they gave themselves with a right to manage roles they no longer have.
pub(crate) fn taken_line(who: &str, name: &str, went: &[WentRoleDto]) -> String {
    match went {
        [] => format!("{who} no longer has {name}."),
        went => format!("{who} no longer has {name}, nor {}.", named(went)),
    }
}

pub(crate) fn named(roles: &[WentRoleDto]) -> String {
    let names: Vec<&str> = roles.iter().map(|r| r.name.as_str()).collect();
    listed(&names)
}

/// `person` has the role `id` now (`held`), or no longer has it nor those that `went`:
/// shown at once, before the list comes again.
pub(crate) fn now_holds(person: &mut MemberDto, id: RoleId, held: bool, went: &[WentRoleDto]) {
    let stays = |r: &RoleId| *r != id && went.iter().all(|w| w.id != *r);
    for roles in [&mut person.roles, &mut person.given_by_you] {
        roles.retain(stays);
        if held {
            roles.push(id);
        }
    }
}

/// "Bob can still time people out, through Bouncer."
fn still_line(who: &str, role: &StillRoleDto) -> String {
    let words: Vec<&str> = role.switches.iter().copied().map(Switch::words).collect();
    format!("{who} can still {}, through {}.", listed(&words), role.name)
}

/// [`still_line`] with a button to take that role too; `None` for the button if you may not.
pub(crate) fn still_row(
    who: &str,
    role: &StillRoleDto,
    take: Option<impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static>,
    t: &Theme,
) -> Stateful<Div> {
    let line = SharedString::from(still_line(who, role));
    let take = take.map(|take| {
        let id = SharedString::from(format!("role-too-{}", role.id));
        let label = SharedString::from(format!("Take {} from {who} too", role.name));
        button::secondary_button(id, "Take it too", t)
            .aria_label(label)
            .on_click(take)
    });
    div()
        .id(SharedString::from(format!("role-still-{}", role.id)))
        .role(AriaRole::Status)
        .aria_label(line.clone())
        .flex()
        .items_center()
        .gap(Theme::space(3))
        .child(div().flex_1().min_w_0().child(line))
        .children(take)
}

pub(crate) enum PersonRolesEvent {
    /// They have others than before: whoever lists people asks again.
    Changed,
    Done,
}

impl EventEmitter<PersonRolesEvent> for PersonRoles {}

pub(crate) struct PersonRoles {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    workspace: WorkspaceId,
    standing: Standing,
    member: MemberDto,
    roles: Vec<RoleDto>,
    /// What came of the last change.
    note: Option<Result<String, String>>,
    /// Roles they gave themselves that still do what the one just taken did.
    still: Vec<StillRoleDto>,
    /// What's under way, by role: whether they're to have it.
    changing: HashMap<RoleId, bool>,
    _tasks: Vec<Task<()>>,
}

impl PersonRoles {
    pub(crate) fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        (workspace, standing): (WorkspaceId, Standing),
        member: MemberDto,
        roles: Vec<RoleDto>,
    ) -> PersonRoles {
        PersonRoles {
            theme,
            rt,
            client,
            workspace,
            standing,
            member,
            roles,
            note: None,
            still: Vec::new(),
            changing: HashMap::new(),
            _tasks: Vec::new(),
        }
    }

    pub(crate) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    pub(crate) fn user(&self) -> UserId {
        self.member.user.id
    }

    pub(crate) fn say(&mut self, note: String, cx: &mut Context<Self>) {
        self.note = Some(Ok(note));
        cx.notify();
    }

    /// The person and the roles as the server has them by now, and where you stand.
    pub(crate) fn refresh(
        &mut self,
        standing: Standing,
        member: MemberDto,
        roles: Vec<RoleDto>,
        cx: &mut Context<Self>,
    ) {
        (self.standing, self.member, self.roles) = (standing, member, roles);
        cx.notify();
    }

    fn set_held(&mut self, id: RoleId, held: bool, cx: &mut Context<Self>) {
        let Some(role) = self.roles.iter().find(|r| r.id == id) else {
            return;
        };
        if self.changing.contains_key(&id) {
            return;
        }
        let (name, user) = (role.name.clone(), self.user());
        if self.changing.is_empty() {
            (self.note, self.still) = (None, Vec::new());
        }
        self.changing.insert(id, held);
        let (client, ws) = (self.client.clone(), self.workspace);
        let job = (self.rt).spawn(async move { client.set_role_held(ws, user, id, held).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.changing.remove(&id);
                match result {
                    Ok(Ok(said)) => this.has_changed((id, &name), held, said, cx),
                    Ok(Err(e)) => this.note = Some(Err(errors::user_message(&e, "the server"))),
                    Err(e) => this.note = Some(Err(e.to_string())),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// They have the role now (`held`), or no longer: show it without waiting for the list.
    fn has_changed(
        &mut self,
        (id, name): (RoleId, &str),
        held: bool,
        said: yapp_protocol::roles::RolesWentResponse,
        cx: &mut Context<Self>,
    ) {
        let who = shown_name(&self.member.user).to_owned();
        now_holds(&mut self.member, id, held, &said.went);
        // What went wrong with another one stays until the next press.
        if !matches!(self.note, Some(Err(_))) {
            self.note = Some(Ok(match held {
                true => format!("{who} has {name} now."),
                false => taken_line(&who, name, &said.went),
            }));
        }
        self.still.retain(|role| role.id != id);
        self.still.extend(said.still);
        cx.emit(PersonRolesEvent::Changed);
    }

    fn may(&self, role: &RoleDto, has: bool) -> bool {
        let me = self.client.user_id();
        match has {
            true => may_take(me, self.standing, role, &self.member),
            false => may_give(me, self.standing, role, &self.member),
        }
    }

    fn row(&self, role: &RoleDto, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let id = role.id;
        let has = self.member.roles.contains(&id);
        // While it's under way the switch is where it was put, and waits there.
        let going = self.changing.get(&id).copied();
        let may = going.is_none() && self.may(role, has);
        let has = going.unwrap_or(has);
        switch_row(
            SharedString::from(format!("role-of-{id}")),
            tile(glyph(role.icon).0, role.colour, 24.0, &t),
            role.name.clone(),
            Some(means(role, shown_name(&self.member.user)).into()),
            has,
            may,
            &t,
        )
        .when(may, |d| {
            d.on_click(cx.listener(move |this, _, _, cx| this.set_held(id, !has, cx)))
        })
    }

    fn still_rows(&self, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let who = shown_name(&self.member.user);
        let row = |still: &StillRoleDto| {
            let id = still.id;
            let role = self.roles.iter().find(|r| r.id == id);
            let may = role.is_some_and(|r| self.may(r, true)) && !self.changing.contains_key(&id);
            let take = may.then(|| cx.listener(move |this, _, _, cx| this.set_held(id, false, cx)));
            still_row(who, still, take, &self.theme)
        };
        self.still.iter().map(row).collect()
    }
}

impl Render for PersonRoles {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let own: Vec<&RoleDto> = (self.roles.iter())
            .filter(|r| r.built_in.is_none())
            .collect();
        let none = own.is_empty().then(|| {
            crate::settings::helper_text(
                "There are no roles here yet. Make one on the Roles page.",
                &t,
            )
        });
        let rows: Vec<_> = own.into_iter().map(|role| self.row(role, cx)).collect();
        let title = SharedString::from(format!("Roles for {}", shown_name(&self.member.user)));
        crate::settings::choice_card(&t)
            .id("roles-of")
            .role(AriaRole::Group)
            .aria_label(title.clone())
            .child(div().font_weight(FontWeight::MEDIUM).child(title))
            .child(crate::settings::helper_text("It counts at once.", &t))
            .children(notice_line("roles-of-note", self.note.clone(), &t))
            .children(self.still_rows(cx))
            .child(div().flex().flex_col().gap(px(2.0)).children(rows))
            .children(none)
            .child(
                div().flex().justify_end().pt(Theme::space(1)).child(
                    button::secondary_button("roles-of-done", "Done", &t)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(PersonRolesEvent::Done))),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use yapp_domain::Level;
    use yapp_protocol::roles::RolesWentResponse;

    use super::*;
    use crate::role_look::tests::{a_member, a_role, built_ins};

    #[test]
    fn a_role_says_what_it_means_for_them() {
        let says = |switches: &[Switch]| means(&a_role("Host", switches), "Kim");
        assert_eq!(says(&[]), "No extra powers");
        assert_eq!(says(&[Switch::MovePeople]), "May move people");
        let staff = says(&[Switch::MovePeople, Switch::TimeOut]);
        assert_eq!(staff, "Makes Kim staff: move people, time people out");
    }

    #[test]
    fn roles_are_set_for_people_below_you_yourself_and_who_you_gave_one() {
        let has = Switches::of(&[Switch::ManageRoles]);
        let standing = Standing::said(Role::Member, Level::Staff, has);
        let me = a_member("Me", Role::Member, &[RoleId::new()]);
        let tom = a_member("Tom", Role::Member, &[]);
        let ada = a_member("Ada", Role::Admin, &[]);
        let may = |to: &MemberDto| may_set_roles(me.user.id, standing, to);
        assert!(may(&me) && may(&tom) && !may(&ada));
        let mut kim = a_member("Kim", Role::Member, &[RoleId::new()]);
        assert!(!may(&kim), "level with you");
        kim.given_by_you = kim.roles.clone();
        assert!(may(&kim), "by what you gave them");
        let times_out =
            Standing::said(Role::Member, Level::Staff, Switches::of(&[Switch::TimeOut]));
        assert!(!may_set_roles(me.user.id, times_out, &tom), "not theirs");
        let mut bot = tom;
        bot.user.bot = true;
        assert!(!may(&bot), "an app's bot has no roles");
    }

    fn went(names: &[&str]) -> Vec<WentRoleDto> {
        let one = |n: &&str| WentRoleDto {
            id: RoleId::new(),
            name: (*n).into(),
        };
        names.iter().map(one).collect()
    }

    #[test]
    fn what_went_along_is_named() {
        assert_eq!(taken_line("Kim", "Lead", &[]), "Kim no longer has Lead.");
        let line = taken_line("Kim", "Lead", &went(&["Copy", "Host"]));
        assert_eq!(line, "Kim no longer has Lead, nor Copy and Host.");
        assert_eq!(listed(&["A", "B", "C"]), "A, B and C");
        let line = lowered_line("Erin", Role::Member, &went(&["Everything"])).unwrap();
        assert!(line.starts_with("Erin is a member now, and no longer has Everything."));
        assert_eq!(lowered_line("Erin", Role::Moderator, &[]), None);
    }

    struct Shown<'a> {
        roles: Entity<PersonRoles>,
        cx: &'a mut VisualTestContext,
        _keep: (tokio::runtime::Runtime, tempfile::TempDir),
    }

    /// Roles for `member`, seen by a helper who has all that `roles` turn on.
    fn shown<'a>(cx: &'a mut TestAppContext, member: MemberDto, own: Vec<RoleDto>) -> Shown<'a> {
        cx.update(crate::keys::bind_keys);
        let (rt, client, dir) = crate::form::testing::offline_client();
        let has = own.iter().fold(Switches::NONE, |on, r| on.and(turns_on(r)));
        let has = has.and(Switches::of(&[Switch::ManageRoles]));
        let helper = Standing::said(Role::Member, Level::Staff, has);
        let mut roles = built_ins();
        roles.extend(own);
        let handle = crate::job::Jobs::on(rt.handle());
        let (roles, cx) = cx.add_window_view(|_, _| {
            let place = (WorkspaceId::new(), helper);
            PersonRoles::new(handle, client, Theme::load(false), place, member, roles)
        });
        Shown {
            roles,
            cx,
            _keep: (rt, dir),
        }
    }

    impl Shown<'_> {
        /// Labels of what has `role`, and whether each can be pressed.
        fn all(&mut self, role: &str) -> Vec<(String, bool)> {
            self.cx.run_until_parked();
            let tree = crate::a11y_tree::tree(self.cx);
            let nodes = tree.with_role(role).into_iter();
            nodes
                .filter_map(|n| Some((n.label.clone()?, n.accepts("Click"))))
                .collect()
        }
    }

    #[gpui::test]
    fn what_you_gave_can_be_taken_back_later_from_someone_it_made_level(cx: &mut TestAppContext) {
        let (timer, guard) = (
            a_role("Timer", &[Switch::TimeOut]),
            a_role("Guard", &[Switch::TimeOut]),
        );
        let mut kim = a_member("Kim", Role::Member, &[timer.id, guard.id]);
        kim.given_by_you = vec![timer.id];
        let mut shown = shown(cx, kim, vec![timer, guard]);
        let switches = shown.all("Switch");
        assert_eq!(switches.len(), 2, "not the built-in ones: {switches:?}");
        assert!(switches[0].0.starts_with("Timer") && switches[0].1);
        assert!(switches[1].0.starts_with("Guard") && !switches[1].1);
    }

    /// Neither waits for the other, and nothing is dropped without a word.
    #[gpui::test]
    fn two_switches_are_turned_at_once(cx: &mut TestAppContext) {
        let (timer, mover) = (
            a_role("Timer", &[Switch::TimeOut]),
            a_role("Mover", &[Switch::MovePeople]),
        );
        let ids = [timer.id, mover.id];
        let mut shown = shown(cx, a_member("Tom", Role::Member, &[]), vec![timer, mover]);
        shown.roles.update(shown.cx, |r, cx| {
            for id in ids {
                r.set_held(id, true, cx);
            }
            assert_eq!(r.changing.len(), 2);
        });
        assert!(
            shown.all("Switch").iter().all(|(_, pressed)| !pressed),
            "each waits where it was put"
        );
        shown.roles.update(shown.cx, |r, cx| {
            r.changing.clear();
            r.note = Some(Err("The server didn't answer.".into()));
            r.has_changed((ids[1], "Mover"), true, RolesWentResponse::default(), cx);
            cx.notify();
        });
        assert_eq!(shown.all("Alert").len(), 1, "what went wrong stays");
    }

    /// The list of workspaces came again: you manage roles no more.
    #[gpui::test]
    fn the_switches_follow_where_you_stand(cx: &mut TestAppContext) {
        let timer = a_role("Timer", &[Switch::TimeOut]);
        let tom = a_member("Tom", Role::Member, &[]);
        let mut shown = shown(cx, tom.clone(), vec![timer.clone()]);
        assert!(shown.all("Switch")[0].1);
        shown.roles.update(shown.cx, |r, cx| {
            r.refresh(Standing::built_in(Role::Member), tom, vec![timer], cx);
        });
        assert!(!shown.all("Switch")[0].1);
    }

    #[gpui::test]
    fn what_still_lets_them_is_said_with_a_way_to_take_it(cx: &mut TestAppContext) {
        let (timer, own) = (
            a_role("Timer", &[Switch::TimeOut]),
            a_role("Bouncer", &[Switch::TimeOut]),
        );
        let (id, still) = (timer.id, own.id);
        let mut bob = a_member("Bob", Role::Member, &[id, still]);
        bob.level = Some(Level::Member);
        let mut shown = shown(cx, bob, vec![timer, own]);
        let said = RolesWentResponse {
            still: vec![StillRoleDto {
                id: still,
                name: "Bouncer".into(),
                switches: vec![Switch::TimeOut],
            }],
            ..RolesWentResponse::default()
        };
        shown.roles.update(shown.cx, |r, cx| {
            r.has_changed((id, "Timer"), false, said, cx);
            cx.notify();
        });
        let lines = shown.all("Status");
        assert_eq!(lines[0].0, "Bob no longer has Timer.");
        assert_eq!(
            lines[1].0,
            "Bob can still time people out, through Bouncer."
        );
        let buttons = shown.all("Button");
        let take = ("Take Bouncer from Bob too".to_owned(), true);
        assert!(buttons.contains(&take), "{buttons:?}");
    }
}
