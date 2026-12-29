//! What each may do to whom, and how rows read. The page as a whole is in `whole`.

use super::*;

mod seen_before;
mod whole;
use crate::form::testing::{distinct, offline_client, tab_stops};
use gpui::TestAppContext;
use yapp_protocol::http::UserDto;

/// Whether the panel offers "Everyone can move people" to someone who is `role`, on a
/// server that has it or not.
fn offers_the_voice_switch(cx: &mut TestAppContext, role: Role, server_has: bool) -> bool {
    let (rt, client, _dir) = offline_client();
    let target = RunTarget {
        workspace: WorkspaceId::new(),
        workspace_name: "Gamers".into(),
        standing: Standing::before_roles(role),
        private_channel: None,
        open_channel: None,
        landing: None,
        page: RunPage::Channels,
    };
    if server_has {
        client.pretend_hosting(target.workspace, target.standing, true);
    }
    let handle = crate::job::Jobs::on(rt.handle());
    let (_, cx) = cx.add_window_view(|window, cx| {
        RunPanel::new(handle, client, Theme::load(true), target, window, cx)
    });
    let tree = crate::a11y_tree::tree(cx);
    let switch = (tree.with_role("CheckBox").into_iter())
        .find(|n| (n.label.as_deref()).is_some_and(|l| l.starts_with("Everyone can move")));
    if let Some(switch) = switch {
        assert_eq!(
            switch.toggled.as_deref(),
            Some("True"),
            "as the server said"
        );
    }
    switch.is_some()
}

#[gpui::test]
fn who_may_move_people_is_for_the_owner_and_admins_to_say(cx: &mut TestAppContext) {
    assert!(offers_the_voice_switch(cx, Role::Owner, true));
    assert!(offers_the_voice_switch(cx, Role::Admin, true));
    assert!(!offers_the_voice_switch(cx, Role::Moderator, true));
    assert!(
        !offers_the_voice_switch(cx, Role::Owner, false),
        "an older server"
    );
}

#[gpui::test]
fn the_games_switch_says_what_it_cant_stop(cx: &mut TestAppContext) {
    let (rt, client, _dir) = offline_client();
    let page = |role: Role, workspace| RunTarget {
        workspace,
        workspace_name: "Gamers".into(),
        standing: Standing::before_roles(role),
        private_channel: None,
        open_channel: None,
        landing: None,
        page: RunPage::Channels,
    };
    let mut switch = |role: Role, workspace| {
        let (rt, client) = (crate::job::Jobs::on(rt.handle()), client.clone());
        let (_, cx) = cx.add_window_view(|window, cx| {
            let theme = Theme::load(true);
            RunPanel::new(rt, client, theme, page(role, workspace), window, cx)
        });
        let tree = crate::a11y_tree::tree(cx);
        let mut named = tree.nodes.iter().filter(|n| n.toggled.is_some());
        named.find_map(|n| {
            let label = n.label.clone()?;
            let ours = label.starts_with("Play together in channels");
            ours.then_some((n.toggled.clone()?, label))
        })
    };
    let community = WorkspaceId::new();
    assert_eq!(switch(Role::Owner, community), None, "an older server");
    client.pretend_game_seats(vec![]);
    assert_eq!(switch(Role::Moderator, community), None);
    let (on, _) = switch(Role::Owner, community).expect("there");
    assert_eq!(on, "True", "until somebody turns it off");
    client.pretend_games_off(Some(community));
    let (on, says) = switch(Role::Admin, community).expect("there");
    assert_eq!(on, "False");
    let alone = "People can still play by themselves.";
    assert!(says.ends_with(alone), "{says}");
}

#[gpui::test]
fn tab_walks_the_page_and_wraps_inside_it(cx: &mut TestAppContext) {
    cx.update(crate::keys::bind_keys);
    let (rt, client, _dir) = offline_client();
    let target = RunTarget {
        workspace: WorkspaceId::new(),
        workspace_name: "Gamers".into(),
        standing: Standing::before_roles(Role::Member),
        private_channel: None,
        open_channel: None,
        landing: None,
        page: crate::running::RunPage::People,
    };
    let handle = crate::job::Jobs::on(rt.handle());
    let (view, cx) = cx.add_window_view(|window, cx| {
        RunPanel::new(handle, client, Theme::load(true), target, window, cx)
    });
    // Two members, without asking the (absent) server.
    view.update(cx, |p, cx| {
        p._tasks.clear();
        p.members = Remote::Loaded(vec![member(Role::Owner), member(Role::Member)]);
        cx.notify();
    });
    // Opened as the shell opens it: the page has focus.
    let (dialog, page) = view.read_with(cx, |p, cx| (p.frame.focus.clone(), p.focus_handle(cx)));
    assert!(page == view.read_with(cx, |p, _| p.frame.page.clone()));
    cx.update(|window, cx| window.focus(&page, cx));
    cx.run_until_parked();

    let stops = tab_stops(cx, &dialog, 12);
    let on_none = stops.contains(&dialog) || stops.contains(&page);
    assert!(!on_none, "every Tab lands on a control");
    let reached = distinct(&stops);
    assert!(reached >= 2, "Tab reaches more than one control");
    assert_eq!(
        stops[reached], stops[0],
        "and wraps round inside the dialog"
    );
}

/// Someone joined, perhaps: everybody's apps hear only that something changed.
#[gpui::test]
fn who_is_here_is_asked_again_and_shown_as_before_until_answered(cx: &mut TestAppContext) {
    let (rt, client, _dir) = offline_client();
    let target = RunTarget {
        workspace: WorkspaceId::new(),
        workspace_name: "Gamers".into(),
        standing: Standing::before_roles(Role::Member),
        private_channel: None,
        open_channel: None,
        landing: None,
        page: crate::running::RunPage::People,
    };
    let handle = crate::job::Jobs::on(rt.handle());
    let (view, cx) = cx.add_window_view(|window, cx| {
        RunPanel::new(handle, client, Theme::load(true), target, window, cx)
    });
    view.update(cx, |p, cx| {
        p._tasks.clear();
        p.pretend_members(vec![member(Role::Owner), member(Role::Member)], cx);
        let before = p.people_asks;
        p.channels_changed(cx);
        let ask = p.people_asks;
        assert_eq!(ask, before + 1);
        let shown = |p: &RunPanel| p.members.loaded().map(Vec::len);

        p.people_answered(ask, Remote::Failed("no answer".into()), Vec::new(), cx);
        assert_eq!(shown(p), Some(2));
        p.people_answered(before, Remote::Loaded(Vec::new()), Vec::new(), cx);
        assert_eq!(shown(p), Some(2), "an older answer");
        let more = vec![
            member(Role::Owner),
            member(Role::Member),
            member(Role::Member),
        ];
        p.people_answered(ask, Remote::Loaded(more), Vec::new(), cx);
        assert_eq!(shown(p), Some(3));
    });
}

/// For tests of what leads here and from here.
impl RunPanel {
    /// `members` are the workspace's, as if the server had said so.
    pub(crate) fn pretend_members(&mut self, members: Vec<MemberDto>, cx: &mut Context<Self>) {
        self.people_arrived(Remote::Loaded(members), Vec::new(), cx);
        cx.notify();
    }

    pub(crate) fn on_page(&self) -> RunPage {
        self.frame.tab
    }

    /// A webhook was made here: its address is shown once.
    pub(crate) fn pretend_new_url(&mut self, cx: &mut Context<Self>) {
        let webhooks = self.setup.webhooks.clone().expect("theirs");
        webhooks.update(cx, |page, cx| page.pretend_new_url(cx));
    }

    pub(crate) fn has_the_keys(&self, window: &Window, cx: &App) -> bool {
        self.frame.focus.contains_focused(window, cx)
    }

    pub(crate) fn has_failed_to_load(&self) -> bool {
        matches!(self.members, Remote::Failed(_))
    }

    /// Open the menu of `user`'s row by its key, as if they were the only one here.
    pub(crate) fn open_menu_for_tests(
        &mut self,
        user: UserDto,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let them = MemberDto {
            user,
            ..member(Role::Member)
        };
        self.members = Remote::Loaded(vec![them.clone()]);
        self.person_keyed(&them, window, cx);
    }
}

pub(crate) fn member(role: Role) -> MemberDto {
    MemberDto {
        user: UserDto {
            id: UserId::new(),
            username: "x".into(),
            display_name: "X".into(),
            avatar: None,
            bot: false,
        },
        role,
        roles: Vec::new(),
        level: None,
        given_by_you: Vec::new(),
    }
}

#[test]
fn the_owner_gives_any_role_and_removes_everyone_else() {
    let me = UserId::new();
    let m = actions_for(
        me,
        Standing::before_roles(Role::Owner),
        &member(Role::Member),
        true,
    );
    assert_eq!(
        m,
        MemberActions {
            roles: vec![Role::Admin, Role::Moderator],
            remove: true,
            ban: true,
        }
    );
    let a = actions_for(
        me,
        Standing::before_roles(Role::Owner),
        &member(Role::Admin),
        true,
    );
    assert_eq!(a.roles, [Role::Moderator, Role::Member]);
    let md = actions_for(
        me,
        Standing::before_roles(Role::Owner),
        &member(Role::Moderator),
        true,
    );
    assert_eq!(md.roles, [Role::Admin, Role::Member]);
    let mut myself = member(Role::Owner);
    myself.user.id = me;
    assert_eq!(
        actions_for(me, Standing::before_roles(Role::Owner), &myself, true),
        MemberActions::default()
    );
}

/// Beta slice 5a: a server without moderators isn't offered one.
#[test]
fn no_moderator_role_on_a_server_without_moderation() {
    let m = actions_for(
        UserId::new(),
        Standing::before_roles(Role::Owner),
        &member(Role::Member),
        false,
    );
    assert_eq!(m.roles, [Role::Admin]);
}

/// With custom roles an admin gives the built-in ones below their own; someone who
/// manages roles without being one gives none of them.
#[test]
fn an_admin_gives_the_roles_below_their_own() {
    let on = |standing, theirs| actions_for(UserId::new(), standing, &member(theirs), true);
    let admin = Standing::built_in(Role::Admin);
    assert_eq!(on(admin, Role::Member).roles, [Role::Moderator]);
    assert_eq!(on(admin, Role::Moderator).roles, [Role::Member]);
    assert!(on(admin, Role::Admin).roles.is_empty());
    let has = yapp_domain::Switches::of(&[yapp_domain::Switch::ManageRoles]);
    let manager = Standing::said(Role::Member, Level::Staff, has);
    assert!(on(manager, Role::Member).roles.is_empty());
    // Nor instead of a role this app doesn't know.
    let mut newer = member(Role::Unknown);
    newer.level = Some(Level::Member);
    let done = actions_for(UserId::new(), manager, &newer, true);
    assert!(done.roles.is_empty());
}

#[test]
fn a_join_link_is_its_makers_and_of_those_above_them_to_end() {
    let admin = Standing::built_in(Role::Admin);
    assert!(may_undo(admin, true, Some(Level::Admin)));
    assert!(may_undo(admin, false, Some(Level::Staff)));
    assert!(may_undo(admin, false, None), "they left");
    assert!(!may_undo(admin, false, Some(Level::Owner)));
    assert!(!may_undo(admin, false, Some(Level::Admin)));
}

/// Beta slice 5a: each acts only on those below them; only the owner gives roles.
#[test]
fn admins_and_moderators_act_on_those_below_them() {
    let me = UserId::new();
    let on = |mine, theirs| actions_for(me, Standing::before_roles(mine), &member(theirs), true);
    let acts = MemberActions {
        roles: Vec::new(),
        remove: true,
        ban: true,
    };
    assert_eq!(on(Role::Admin, Role::Member), acts);
    assert_eq!(on(Role::Admin, Role::Moderator), acts);
    assert_eq!(on(Role::Admin, Role::Admin), MemberActions::default());
    assert_eq!(on(Role::Moderator, Role::Member), acts);
    assert_eq!(
        on(Role::Moderator, Role::Moderator),
        MemberActions::default()
    );
    assert_eq!(on(Role::Moderator, Role::Admin), MemberActions::default());
    assert_eq!(on(Role::Member, Role::Member), MemberActions::default());
}

#[test]
fn an_app_s_bot_is_managed_in_settings_not_here() {
    let mut bot = member(Role::Member);
    bot.user.bot = true;
    assert_eq!(
        actions_for(
            UserId::new(),
            Standing::before_roles(Role::Owner),
            &bot,
            true
        ),
        MemberActions::default()
    );
}

#[test]
fn people_and_apps_are_listed_apart_in_their_order() {
    let mut list = vec![
        member(Role::Owner),
        member(Role::Member),
        member(Role::Admin),
    ];
    list[1].user.bot = true;
    let (people, apps) = people_and_apps(&list);
    let ix = |v: &[(usize, &MemberDto)]| v.iter().map(|(i, _)| *i).collect::<Vec<_>>();
    assert_eq!(ix(&people), [0, 2]);
    assert_eq!(ix(&apps), [1]);
}

#[test]
fn invite_expiry_reads_naturally() {
    assert_eq!(expires_label(7 * 86_400), "expires in 7 days");
    assert_eq!(expires_label(86_400 + 5), "expires in 1 day");
    assert_eq!(expires_label(5 * 3_600 + 10), "expires in 5 hours");
    assert_eq!(expires_label(3_600), "expires in 1 hour");
    assert_eq!(expires_label(59 * 60), "expires in under an hour");
    assert_eq!(expires_label(-5), "expired");
}

/// A choice in a box as narrow as the sheet can get.
struct Narrow;

impl gpui::Render for Narrow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let words = "Between voice rooms, by dragging or from someone's menu.";
        div().flex().flex_col().w(px(240.0)).child(check_row(
            "choice",
            "Everyone can move people",
            words,
            true,
            &Theme::load(true),
        ))
    }
}

#[gpui::test]
fn a_choices_words_wrap_instead_of_running_out(cx: &mut gpui::TestAppContext) {
    let (_, cx) = cx.add_window_view(|_, _| Narrow);
    let words = cx.debug_bounds("check-row-words").expect("drawn");
    assert!(words.right() <= px(240.0), "{words:?}");
}

struct OneRow(UserDto);

impl gpui::Render for OneRow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (images, t) = (ProfileImages::default(), Theme::load(true));
        let offline = Some(Status::Offline);
        person_row(&self.0, None, None, offline, &images, false, &t)
    }
}

/// Bots aren't online or away, in any list.
#[gpui::test]
fn a_bots_row_has_no_status(cx: &mut gpui::TestAppContext) {
    for bot in [false, true] {
        let mut user = member(Role::Member).user;
        user.bot = bot;
        let (_, cx) = cx.add_window_view(|_, _| OneRow(user));
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("status").is_none(), bot, "bot: {bot}");
    }
}
