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
use yapp_client_core::OwnLook;
use yapp_client_core::cache::WorkspaceView;
use yapp_domain::{
    ChannelId, ChannelKind, ChannelMedium, Level, Power, ProfileColour, Standing, WorkspaceId,
};

use crate::avatar::{Paint, colour_name};
use crate::confirm::{Confirmation, asks};
use crate::icons::{Icon, icon};
use crate::keys;
use crate::report_sheet::ReportSubject;
use crate::role_look::COLOURS;
use crate::running::{RunPage, pages};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::menu::{Edge, Menu, MenuEvent, MenuItem, ShowMenu};
use crate::ui::pill;
use crate::unread::badge;
use crate::workspace_banner::has_banner;
use crate::workspace_icon::picture_of;

/// Something to do with the workspace, chosen from its menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    /// What's unread, everywhere, one conversation at a time. It takes you there, so only
    /// the open workspace's name offers it.
    CatchUp,
    MarkRead,
    InvitePeople,
    NewChannel,
    NewSection,
    /// The page that runs it, for those who help with that.
    Run,
    /// What the pointer on its icon shows. Only the icon has it.
    WhatsThere,
    Members,
    Welcome,
    /// Its icon, its colour and its name.
    ChangeLook,
    /// Opens what only you see of it.
    OnlyForYou,
    /// See it in this colour; `None` for the one everyone sees.
    OwnColour(Option<ProfileColour>),
    /// Show the picture on its icon, or its made-up one instead.
    OwnPicture,
    OwnBanner,
    /// Tell the server's admins how it looks.
    ReportLook,
    /// Gather the channels you haven't opened for a while, or put them back.
    Quiet,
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
    /// More is yours to run here than what every member may do.
    runs: bool,
    /// Reports waiting for a moderator; none unless you're one.
    reports: u32,
    /// The server has welcome pages.
    welcome: bool,
    /// The server lets a workspace choose how it looks.
    looks: bool,
    /// It's the open one, and you may arrange its channels in sections, on a server that
    /// has them.
    sections: bool,
    /// Quiet is on.
    quiet: bool,
    /// How you chose to see it, and whether there's a picture or a banner to hide.
    own: OwnLook,
    has_picture: bool,
    has_banner: bool,
}

/// The rows, in groups with a line between two; only what you may do.
fn actions(f: &Facts) -> Vec<Vec<Action>> {
    use Action::*;
    let may = |power| f.standing.may(power);
    let making: Vec<Action> = [
        (may(Power::ManageInvites), InvitePeople),
        (may(Power::ManageChannels), NewChannel),
        (f.sections, NewSection),
    ]
    .into_iter()
    .filter_map(|(may, action)| may.then_some(action))
    .collect();
    let groups = [
        // On top: this is the one place that says it by name.
        f.runs.then(|| vec![Run]),
        f.unread.then_some(match f.from {
            Hangs::Name => vec![CatchUp, MarkRead],
            Hangs::Rail => vec![MarkRead],
        }),
        (!making.is_empty()).then_some(making),
        Some(
            [
                (f.from == Hangs::Rail, WhatsThere),
                (true, Members),
                (f.welcome, Welcome),
                (f.looks && may(Power::ChangeLook), ChangeLook),
            ]
            .into_iter()
            .filter_map(|(there, action)| there.then_some(action))
            .collect(),
        ),
        Some(vec![OnlyForYou, Quiet]),
        // An owner has to hand the workspace over first, which YAPP can't do yet, and
        // changes its look instead of reporting it.
        (f.standing.level() != Level::Owner).then(|| match f.looks {
            true => vec![ReportLook, Leave],
            false => vec![Leave],
        }),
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
            menu = menu.item(item(action, name, f));
        }
    }
    menu
}

/// What only you see of it: its colour, and whether its picture and its banner show.
fn only_for_you(f: &Facts) -> Menu<Action> {
    let menu = Menu::new("workspace-only-for-you", "Only for you").width(224.0);
    let everyones = MenuItem::new(Action::OwnColour(None), "The colour everyone sees")
        .checked(f.own.colour.is_none());
    let mut menu = COLOURS
        .into_iter()
        .fold(menu.item(everyones), |menu, colour| {
            let dot = Paint::chosen(Some(colour)).map(Paint::fill);
            let dot = div()
                .size(px(12.0))
                .rounded_full()
                .when_some(dot, |d, fill| d.bg(fill));
            menu.item(
                MenuItem::new(Action::OwnColour(Some(colour)), colour_name(colour))
                    .lead(dot)
                    .checked(f.own.colour == Some(colour)),
            )
        });
    if f.has_picture || f.has_banner {
        menu = menu.separator();
    }
    if f.has_picture {
        menu = menu.item(
            MenuItem::new(Action::OwnPicture, "Show its picture").checked(!f.own.hides_picture),
        );
    }
    if f.has_banner {
        menu = menu
            .item(MenuItem::new(Action::OwnBanner, "Show its banner").checked(!f.own.hides_banner));
    }
    menu
}

fn item(action: Action, name: &str, f: &Facts) -> MenuItem<Action> {
    let run = format!("Run {name}…");
    let (glyph, label) = match action {
        Action::CatchUp => (Icon::Show, "Catch up"),
        Action::MarkRead => (Icon::Check, "Mark all as read"),
        Action::InvitePeople => (Icon::Invites, "Invite people"),
        Action::NewChannel => (Icon::Add, "New channel"),
        Action::NewSection => (Icon::Add, "New section"),
        Action::Quiet => (Icon::Hide, "Put quiet channels away"),
        Action::Run => (Icon::Settings, run.as_str()),
        Action::WhatsThere => (Icon::Show, "What's going on"),
        Action::Members => (Icon::Members, "Members"),
        Action::Welcome => (Icon::Info, "Welcome page and rules"),
        Action::ChangeLook => (Icon::Appearance, "Change the look…"),
        Action::ReportLook => (Icon::Report, "Report how it looks…"),
        Action::OnlyForYou => (Icon::Profile, "Only for you"),
        // In the submenu, which makes its own.
        Action::OwnColour(_) | Action::OwnPicture | Action::OwnBanner => (Icon::Appearance, ""),
        Action::Leave => (Icon::SignOut, "Leave workspace"),
    };
    let item = MenuItem::new(action, label.to_owned()).icon(glyph);
    match (action, f.reports) {
        (Action::Run, 1) => item.detail("1 report waiting"),
        (Action::Run, n) if n > 1 => item.detail(format!("{n} reports waiting")),
        (Action::Leave, _) => item.danger(),
        (Action::WhatsThere, _) => item.shortcut(keys::WHATS_THERE.shown()),
        (Action::OnlyForYou, _) => item.submenu(only_for_you(f)),
        (Action::Quiet, _) => item
            .checked(f.quiet)
            .detail("Those you haven't opened for two weeks"),
        _ => item,
    }
}

impl Shell {
    fn workspace_facts(&self, ws: &WorkspaceView, from: Hangs) -> Facts {
        let look = self.client.look(ws.id);
        Facts {
            from,
            standing: ws.standing,
            unread: ws.channels.iter().any(|c| c.unread > 0),
            runs: pages::helps_run(ws.standing, &self.client),
            reports: self.client.open_reports(ws.id),
            welcome: self.client.server_has_welcome(),
            looks: self.client.server_has_looks(),
            // They're made where you see them.
            sections: self.may_arrange_here() && self.is_open_workspace(ws.id),
            quiet: self.channel_list.quiet(),
            own: self.client.own_look(ws.id),
            has_picture: picture_of(&look).is_some(),
            has_banner: has_banner(&look) && !self.client.looks_shown().hides_banners,
        }
    }

    /// Run the workspace `ix`, from the first page there is for you.
    pub(crate) fn run_from_first(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.workspaces.get(ix) else {
            return;
        };
        if let Some(first) = pages::pages_for(ws.standing, &self.client).first() {
            self.open_run(ix, *first, window, cx);
        }
    }

    fn is_open_workspace(&self, id: WorkspaceId) -> bool {
        (self.workspaces.get(self.ws_ix)).is_some_and(|w| w.id == id)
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
        // An icon is narrower than the menu, with nothing to its left.
        let edge = match from {
            Hangs::Name => Edge::Right,
            Hangs::Rail => Edge::Left,
        };
        self.workspace_menu.render_along(
            edge,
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
        // Those who may answer them learn of reports here; the menu says how many on Run.
        let reports = self.client.open_reports(ws.id);
        let waiting = badge(reports).map(|n| {
            pill::count(n, pill::Count::ForYou, &t).debug_selector(|| "reports-waiting".into())
        });
        let says = match reports {
            0 => format!("{}, workspace menu", ws.name),
            1 => format!("{}, workspace menu, 1 report waiting", ws.name),
            n => format!("{}, workspace menu, {n} reports waiting", ws.name),
        };
        Some(
            div()
                .id("workspace-name")
                .debug_selector(|| "workspace-name".into())
                .role(Aria::Button)
                .aria_label(says)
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
                .children(waiting)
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
        if matches!(event, MenuEvent::Opened(_)) {
            return;
        }
        let target = self.workspace_menu.close(window, cx);
        let (MenuEvent::Chose(action), Some(target)) = (event, target) else {
            return;
        };
        let id = target.workspace;
        let Some(ix) = self.workspaces.iter().position(|w| w.id == id) else {
            return;
        };
        self.do_in_workspace(ix, action, window, cx);
    }

    /// Do `action` in the workspace at `ix`.
    pub(crate) fn do_in_workspace(
        &mut self,
        ix: usize,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            Action::CatchUp => self.catch_up(window, cx),
            Action::MarkRead => self.mark_workspace_read(ix, cx),
            Action::InvitePeople => self.invite_people(ix, window, cx),
            Action::NewChannel => self.new_channel_in(self.workspaces[ix].id, window, cx),
            Action::NewSection => self.new_section(None, window, cx),
            Action::Quiet => self.toggle_quiet(cx),
            Action::Run => self.run_from_first(ix, window, cx),
            Action::WhatsThere => self.toggle_whats_there(self.workspaces[ix].id, window, cx),
            Action::Members => {
                self.open_run(ix, RunPage::People, window, cx);
            }
            Action::Welcome => self.open_welcome_in(ix, window, cx),
            Action::ChangeLook => {
                self.open_run(ix, RunPage::Look, window, cx);
            }
            // It opens beside the menu, which chooses nothing.
            Action::OnlyForYou => {}
            Action::OwnColour(colour) => self.see_it_as(ix, |own| own.colour = colour, cx),
            Action::OwnPicture => {
                self.see_it_as(ix, |own| own.hides_picture = !own.hides_picture, cx)
            }
            Action::OwnBanner => self.see_it_as(ix, |own| own.hides_banner = !own.hides_banner, cx),
            Action::ReportLook => {
                let ws = &self.workspaces[ix];
                let subject = ReportSubject::Look {
                    workspace: ws.id,
                    name: ws.name.clone(),
                };
                self.open_report(subject, window, cx)
            }
            Action::Leave => self.ask_to_leave_workspace(self.workspaces[ix].id, ix, window, cx),
        }
    }

    /// Change how you see the workspace at `ix`. Nobody else does, and nobody is told.
    fn see_it_as(&mut self, ix: usize, change: impl FnOnce(&mut OwnLook), cx: &mut Context<Self>) {
        let id = self.workspaces[ix].id;
        let mut own = self.client.own_look(id);
        change(&mut own);
        if let Err(e) = self.client.set_own_look(id, own) {
            self.show_failure(Some("Not changed"), &e, cx);
        }
        cx.notify();
    }

    /// Make an invite link to the workspace at `ix`.
    pub(crate) fn invite_people(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let landing = self.landing_in(ix);
        self.open_run_with(ix, RunPage::Invites, None, landing, window, cx);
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
            Hangs::Name => self.is_open_workspace(menu.workspace),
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
    use yapp_domain::{LookPictureId, Role};
    use yapp_protocol::look::{BannerDto, IconDto, LookDto};

    fn facts(role: Role) -> Facts {
        Facts {
            from: Hangs::Name,
            standing: Standing::before_roles(role),
            unread: false,
            runs: role != Role::Member,
            reports: 0,
            welcome: true,
            looks: false,
            sections: false,
            quiet: false,
            own: OwnLook::default(),
            has_picture: false,
            has_banner: false,
        }
    }

    #[test]
    fn everyone_gets_only_what_they_may_do() {
        let rows = |role| actions(&facts(role)).concat();
        assert_eq!(
            rows(Role::Member),
            [Members, Welcome, OnlyForYou, Quiet, Leave]
        );
        assert_eq!(
            rows(Role::Moderator),
            [Run, Members, Welcome, OnlyForYou, Quiet, Leave]
        );
        assert_eq!(
            rows(Role::Admin),
            [
                Run,
                InvitePeople,
                NewChannel,
                Members,
                Welcome,
                OnlyForYou,
                Quiet,
                Leave
            ]
        );
        assert_eq!(
            rows(Role::Owner),
            [
                Run,
                InvitePeople,
                NewChannel,
                Members,
                Welcome,
                OnlyForYou,
                Quiet
            ],
            "an owner can't leave"
        );
        let sections = |role| {
            let f = Facts {
                sections: true,
                ..facts(role)
            };
            actions(&f).concat().contains(&NewSection)
        };
        assert!(sections(Role::Admin), "on a server that has them");
    }

    #[test]
    fn the_look_is_changed_by_those_who_may_and_reported_by_the_others() {
        let rows = |role| {
            let f = Facts {
                looks: true,
                ..facts(role)
            };
            actions(&f).concat()
        };
        assert!(rows(Role::Owner).contains(&ChangeLook));
        assert!(!rows(Role::Owner).contains(&ReportLook));
        assert!(rows(Role::Admin).contains(&ChangeLook));
        assert!(!rows(Role::Member).contains(&ChangeLook));
        assert_eq!(rows(Role::Member)[4..], [ReportLook, Leave]);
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
            [
                vec![CatchUp, MarkRead],
                vec![Members],
                vec![OnlyForYou, Quiet],
                vec![Leave]
            ]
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

    #[gpui::test]
    fn how_you_see_it_is_yours_to_choose_with_the_keys(cx: &mut TestAppContext) {
        let home = workspace("Home", Role::Member, &["general"]);
        let id = home.id;
        let mut o = open(cx, vec![home], vec![]);
        let picture = LookDto {
            colour: Some(ProfileColour::Rose),
            icon: IconDto::Picture {
                picture: LookPictureId::new(),
            },
            banner: BannerDto::Drawn,
            ..LookDto::default()
        };
        o.shell(|s, _, cx| {
            s.client.pretend_look(id, picture);
            cx.notify();
        });
        o.tab_to("Workspace Home, open");
        for (keys, own) in [
            (
                "home down down enter",
                (Some(ProfileColour::Teal), false, false),
            ),
            ("end enter", (Some(ProfileColour::Teal), false, true)),
            ("end up enter", (Some(ProfileColour::Teal), true, true)),
            ("home enter", (None, true, true)),
        ] {
            o.cx.simulate_keystrokes("shift-f10");
            let rows = rows(&mut o);
            let at = rows
                .iter()
                .position(|r| r == "Only for you")
                .expect("there");
            o.cx.simulate_keystrokes("home");
            for _ in 0..at {
                o.cx.simulate_keystrokes("down");
            }
            o.cx.simulate_keystrokes("right");
            o.cx.run_until_parked();
            o.cx.simulate_keystrokes(keys);
            o.cx.run_until_parked();
            let now = o.shell(|s, _, _| s.client.own_look(id));
            let now = (now.colour, now.hides_picture, now.hides_banner);
            assert_eq!(now, own, "{keys}");
        }
        let seen = o.shell(|s, _, _| s.client.look_for_you(id));
        assert_eq!(
            (seen.colour, seen.icon, seen.banner),
            (Some(ProfileColour::Rose), IconDto::Name, BannerDto::None)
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
        assert_eq!(
            rows(&mut o)[..3],
            ["Run Home…", "Invite people", "New channel"]
        );
        o.cx.simulate_keystrokes("home down enter");
        assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Run)));
    }
}
