//! A workspace's menu: the open one's from its name over the sidebar (a click, Enter, a
//! right-click or ⇧F10), any of them from its icon in the rail (a right-click or ⇧F10).
//! Which rows it has, by your role, is plain data ([`actions`]).
//! Everything in it can also be done elsewhere; this is where people look for it.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, Role as Aria, StatefulInteractiveElement as _, Styled as _, Window, div,
    px,
};
use yapp_client_core::cache::WorkspaceView;
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, Level, Power, Standing, WorkspaceId};

use crate::confirm::{Confirmation, asks};
use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::menu::{Menu, MenuEvent, MenuItem, ShowMenu};

/// Something to do with the workspace, chosen from its menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    /// What's unread, everywhere, one conversation at a time. It takes you there, so only
    /// the open workspace's name offers it.
    CatchUp,
    MarkRead,
    InvitePeople,
    NewChannel,
    Members,
    Welcome,
    /// Leave it (asks first).
    Leave,
}

/// What the menu is open for: a workspace, and where it hangs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MenuFor {
    pub workspace: WorkspaceId,
    pub from: Hangs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hangs {
    /// The open workspace's name.
    Name,
    /// Its icon in the rail.
    Rail,
}

/// What the menu needs to know about the workspace and you.
#[derive(Debug, Clone, Copy)]
struct Facts {
    from: Hangs,
    standing: Standing,
    /// Something in one of its channels is unread.
    unread: bool,
    /// Reports waiting for a moderator; none unless you're one.
    reports: u32,
    /// The server has welcome pages.
    welcome: bool,
}

/// The rows, in groups with a line between two; only what you may do.
fn actions(f: &Facts) -> Vec<Vec<Action>> {
    use Action::*;
    let may = |power| f.standing.may(power);
    let making: Vec<Action> = [
        (may(Power::ManageInvites), InvitePeople),
        (may(Power::ManageChannels), NewChannel),
    ]
    .into_iter()
    .filter_map(|(may, action)| may.then_some(action))
    .collect();
    let groups = [
        f.unread.then_some(match f.from {
            Hangs::Name => vec![CatchUp, MarkRead],
            Hangs::Rail => vec![MarkRead],
        }),
        (!making.is_empty()).then_some(making),
        Some(match f.welcome {
            true => vec![Members, Welcome],
            false => vec![Members],
        }),
        // An owner has to hand the workspace over first, which YAPP can't do yet.
        (f.standing.level() != Level::Owner).then_some(vec![Leave]),
    ];
    groups.into_iter().flatten().collect()
}

fn menu(name: &str, f: &Facts) -> Menu<Action> {
    let mut menu = Menu::new("workspace-menu", name.to_owned()).width(224.0);
    for (i, group) in actions(f).into_iter().enumerate() {
        if i > 0 {
            menu = menu.separator();
        }
        for action in group {
            menu = menu.item(item(action, f));
        }
    }
    menu
}

fn item(action: Action, f: &Facts) -> MenuItem<Action> {
    let (glyph, label) = match action {
        Action::CatchUp => (Icon::Show, "Catch up"),
        Action::MarkRead => (Icon::Check, "Mark all as read"),
        Action::InvitePeople => (Icon::Invites, "Invite people"),
        Action::NewChannel => (Icon::Add, "New channel"),
        Action::Members => (Icon::Members, "Members"),
        Action::Welcome => (Icon::Info, "Welcome page and rules"),
        Action::Leave => (Icon::SignOut, "Leave workspace"),
    };
    let item = MenuItem::new(action, label).icon(glyph);
    match (action, f.reports) {
        (Action::Members, 1) => item.detail("1 report waiting"),
        (Action::Members, n) if n > 1 => item.detail(format!("{n} reports waiting")),
        (Action::Leave, _) => item.danger(),
        _ => item,
    }
}

impl Shell {
    fn workspace_facts(&self, ws: &WorkspaceView, from: Hangs) -> Facts {
        Facts {
            from,
            standing: ws.standing,
            unread: ws.channels.iter().any(|c| c.unread > 0),
            reports: self.client.open_reports(ws.id),
            welcome: self.client.server_has_welcome(),
        }
    }

    /// The menu of `ws` where it hangs `from`, if it's open there.
    pub(crate) fn render_workspace_menu(
        &self,
        ws: &WorkspaceView,
        from: Hangs,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let here = MenuFor {
            workspace: ws.id,
            from,
        };
        if self.workspace_menu.target() != Some(&here) {
            return None;
        }
        self.workspace_menu.render(
            menu(&ws.name, &self.workspace_facts(ws, from)),
            |this: &mut Self| &mut this.workspace_menu,
            |this, event, window, cx| this.workspace_menu_chose(event, window, cx),
            &self.theme,
            cx,
        )
    }

    /// The open workspace's name over the sidebar, a button that opens its menu.
    pub(crate) fn render_workspace_name(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let c = t.colors;
        let ws = self.workspaces.get(self.ws_ix)?;
        let name = || {
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(ws.name.clone())
        };
        if self.fixture {
            return Some(name().px(Theme::space(2)).into_any_element());
        }
        let here = MenuFor {
            workspace: ws.id,
            from: Hangs::Name,
        };
        let menu = self.render_workspace_menu(ws, Hangs::Name, cx);
        Some(
            div()
                .id("workspace-name")
                .role(Aria::Button)
                .aria_label(format!("{}, workspace menu", ws.name))
                .aria_expanded(menu.is_some())
                .map(reachable)
                .relative()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(Theme::space(1))
                .px(Theme::space(2))
                .py(px(4.0))
                .rounded(px(t.radius.sm))
                .border_1()
                .border_color(gpui::transparent_black())
                .cursor_pointer()
                .hover(|s| s.bg(c.hover))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .on_click(cx.listener(move |this, click, window, cx| {
                    this.workspace_menu.button_clicked(here, click, window, cx);
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, press, window, cx| {
                        this.workspace_menu.right_clicked(here, press, window, cx);
                        cx.notify();
                    }),
                )
                .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
                    this.workspace_menu.keyed(here, window, cx);
                    cx.notify();
                }))
                .child(name())
                .child(icon(Icon::Unfold, 14.0, c.muted).flex_none())
                .children(menu)
                .into_any_element(),
        )
    }

    fn workspace_menu_chose(
        &mut self,
        event: MenuEvent<Action>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let target = self.workspace_menu.close(window, cx);
        let (MenuEvent::Chose(action), Some(target)) = (event, target) else {
            return;
        };
        let id = target.workspace;
        let Some(ix) = self.workspaces.iter().position(|w| w.id == id) else {
            return;
        };
        match action {
            Action::CatchUp => self.catch_up(window, cx),
            Action::MarkRead => self.mark_workspace_read(ix, cx),
            Action::InvitePeople => self.invite_people(ix, window, cx),
            Action::NewChannel => self.new_channel_in(ix, window, cx),
            Action::Members => self.open_members_with(ix, None, None, window, cx),
            Action::Welcome => self.open_welcome_in(ix, window, cx),
            Action::Leave => self.ask_to_leave_workspace(id, ix, window, cx),
        }
    }

    /// Make an invite link to the workspace at `ix`.
    pub(crate) fn invite_people(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let landing = self.landing_in(ix);
        self.open_members_with(ix, None, landing, window, cx);
    }

    /// Where an invite to the workspace at `ix` opens: the open channel, if it's there and
    /// anyone may read it.
    pub(crate) fn landing_in(&self, ix: usize) -> Option<ChannelId> {
        (self.current_channel())
            .filter(|_| ix == self.ws_ix)
            .filter(|ch| ch.kind == ChannelKind::Public && ch.medium == ChannelMedium::Text)
            .map(|ch| ch.id)
    }

    /// Leave workspace `id` (at `ix`), once you've said yes.
    fn ask_to_leave_workspace(
        &mut self,
        id: WorkspaceId,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ask = asks::leave_workspace(&self.workspaces[ix].name);
        let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
            let (client, me) = (this.client.clone(), this.client.user_id());
            let job = this
                .rt
                .spawn(async move { client.remove_member(id, me).await });
            cx.spawn(async move |this, cx| {
                let result = job.await;
                let _ = this.update(cx, |this, cx| {
                    const WHAT: &str = "Not left";
                    match result {
                        Ok(Ok(())) => this.channels_changed(cx),
                        Ok(Err(e)) => this.show_failure(Some(WHAT), &e, cx),
                        Err(e) => this.show_problem(format!("{WHAT}: {e}")),
                    }
                    cx.notify();
                });
            })
            .detach();
        });
        self.ask(confirmation, window, cx);
    }

    /// Before each draw: a menu whose workspace is gone closes, as does one from the name
    /// once another workspace is open, and a closed one gives the keys back.
    pub(crate) fn settle_workspace_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hangs = |menu: &MenuFor| match menu.from {
            Hangs::Name => {
                (self.workspaces.get(self.ws_ix)).is_some_and(|w| w.id == menu.workspace)
            }
            Hangs::Rail => self.workspaces.iter().any(|w| w.id == menu.workspace),
        };
        if self
            .workspace_menu
            .target()
            .is_some_and(|menu| !hangs(menu))
        {
            self.workspace_menu.dismiss();
        }
        self.workspace_menu.settle(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::Action::*;
    use super::*;
    use crate::a11y_tree;
    use crate::shell::ModalKind;
    use crate::shell_fixture::{Opened, message, open, person, workspace};
    use yapp_domain::Role;

    fn facts(role: Role) -> Facts {
        Facts {
            from: Hangs::Name,
            standing: Standing::before_roles(role),
            unread: false,
            reports: 0,
            welcome: true,
        }
    }

    #[test]
    fn everyone_gets_only_what_they_may_do() {
        let rows = |role| actions(&facts(role)).concat();
        assert_eq!(rows(Role::Member), [Members, Welcome, Leave]);
        assert_eq!(rows(Role::Moderator), [Members, Welcome, Leave]);
        assert_eq!(
            rows(Role::Admin),
            [InvitePeople, NewChannel, Members, Welcome, Leave]
        );
        assert_eq!(
            rows(Role::Owner),
            [InvitePeople, NewChannel, Members, Welcome],
            "an owner can't leave"
        );
    }

    #[test]
    fn marking_read_and_the_welcome_page_show_only_when_theres_something_to_do() {
        let f = Facts {
            unread: true,
            welcome: false,
            ..facts(Role::Member)
        };
        assert_eq!(
            actions(&f),
            [vec![CatchUp, MarkRead], vec![Members], vec![Leave]]
        );
        let from_its_icon = Facts {
            from: Hangs::Rail,
            ..f
        };
        assert_eq!(
            actions(&from_its_icon)[0],
            [MarkRead],
            "from an icon nothing takes you away"
        );
    }

    fn rows(o: &mut Opened<'_>) -> Vec<String> {
        let tree = a11y_tree::tree(o.cx);
        let rows = tree.with_role("MenuItem").into_iter();
        rows.filter_map(|n| n.label.clone()).collect()
    }

    /// Put the keys on the workspace's name, as Tab does.
    fn focus_name(o: &mut Opened<'_>) {
        for _ in 0..40 {
            o.cx.simulate_keystrokes("tab");
            let tree = a11y_tree::tree(o.cx);
            let on = tree
                .nodes
                .iter()
                .find(|n| Some(&n.key) == tree.focus.as_ref());
            if on.and_then(|n| n.label.as_deref()) == Some("Home, workspace menu") {
                return;
            }
        }
        panic!("Tab never reached the workspace's name");
    }

    #[gpui::test]
    fn the_name_opens_the_menu_by_keyboard_and_does_what_you_choose(cx: &mut TestAppContext) {
        let home = workspace("Home", Role::Member, &["general", "random"]);
        let hello = message(home.channels[1].id, 1, &person("Mira"), "hello");
        let mut o = open(cx, vec![home], vec![hello]);
        focus_name(&mut o);
        o.press("enter");
        assert_eq!(rows(&mut o)[..2], ["Catch up", "Mark all as read"]);
        o.cx.simulate_keystrokes("escape");
        assert!(rows(&mut o).is_empty());

        o.cx.simulate_keystrokes("shift-f10");
        o.cx.simulate_keystrokes("end enter");
        a11y_tree::tree(o.cx).labelled("Leave Home?");
        o.cx.simulate_keystrokes("escape");

        o.press("enter");
        o.cx.simulate_keystrokes("home down enter");
        assert!(
            o.until(|s| s.workspaces[0]
                .channels
                .iter()
                .all(|c| c.unread == 0 || s.client.unread(c.id).unwrap() == 0)),
            "marked read"
        );
    }

    #[gpui::test]
    fn an_admin_invites_people_from_it(cx: &mut TestAppContext) {
        let mut o = open(
            cx,
            vec![workspace("Home", Role::Admin, &["general"])],
            vec![],
        );
        focus_name(&mut o);
        o.press("enter");
        assert_eq!(rows(&mut o)[..2], ["Invite people", "New channel"]);
        o.cx.simulate_keystrokes("home enter");
        assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Members)));
    }
}
