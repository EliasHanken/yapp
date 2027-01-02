//! The page as people have it: which entries by which switch, by keyboard, in a narrow
//! window, from the places that open it, and while where they stand changes.

use gpui::{Entity, TestAppContext, VisualTestContext, size};
use tokio::sync::oneshot;
use yapp_domain::{Switch, Switches};

use super::*;
use crate::a11y_tree::{self, A11yNode};
use crate::form::testing::{Asked, ClosesWindow, offline_client};
use crate::paged::at_the_edge::AtTheEdge;
use crate::paged::find::testing::{Drawn, unlisted};
use crate::shell_fixture::{Opened, open, workspace};

mod half_made;
mod inside;
mod keys_in_lists;
mod links;
mod lists;
mod look;
mod narrow;
mod secrets;
mod sound_form;
mod time_out;
mod walk;

/// Someone with only `switches`.
fn only(switches: &[Switch]) -> Standing {
    Standing::said(Role::Member, Level::Staff, Switches::of(switches))
}

/// A page kept open over an offline client whose server has everything.
struct Page<'a> {
    view: Entity<RunPanel>,
    _closes: ClosesWindow,
    cx: &'a mut VisualTestContext,
    client: ClientHandle,
    workspace: WorkspaceId,
    _kept: (tokio::runtime::Runtime, tempfile::TempDir),
}

fn page(cx: &mut TestAppContext, me: Standing, first: RunPage) -> Page<'_> {
    page_on(cx, me, first, true)
}

/// [`page`], on a server that `has_all` there is, or is an older one.
fn page_on(cx: &mut TestAppContext, me: Standing, first: RunPage, has_all: bool) -> Page<'_> {
    page_of(cx, offline_client(), me, first, has_all)
}

/// [`page_on`], over this client.
fn page_of(
    cx: &mut TestAppContext,
    served: (tokio::runtime::Runtime, ClientHandle, tempfile::TempDir),
    me: Standing,
    first: RunPage,
    has_all: bool,
) -> Page<'_> {
    page_in(cx, served, WorkspaceId::new(), me, first, has_all)
}

/// [`page_of`], of this workspace.
fn page_in(
    cx: &mut TestAppContext,
    (rt, client, dir): (tokio::runtime::Runtime, ClientHandle, tempfile::TempDir),
    workspace: WorkspaceId,
    me: Standing,
    first: RunPage,
    has_all: bool,
) -> Page<'_> {
    cx.update(crate::keys::bind_keys);
    if has_all {
        client.pretend_all_to_run(workspace, me);
    }
    let target = RunTarget {
        workspace,
        workspace_name: "Gamers".into(),
        standing: me,
        private_channel: None,
        open_channel: None,
        landing: None,
        page: first,
    };
    let (handle, theirs) = (crate::job::Jobs::on(rt.handle()), client.clone());
    let (view, cx) = cx.add_window_view(|window, cx| {
        let page = RunPanel::new(handle, theirs, Theme::load(true), target, window, cx);
        // As the shell opens it.
        window.focus(&page.focus_handle(cx), cx);
        page
    });
    cx.run_until_parked();
    Page {
        view,
        _closes: ClosesWindow::of(cx),
        cx,
        client,
        workspace,
        _kept: (rt, dir),
    }
}

impl Page<'_> {
    /// The server said how the workspace looks.
    fn pretend_look(&mut self) {
        let look = self.view.read_with(self.cx, |p, _| p.setup.look.clone());
        look.expect("the owner's")
            .update(self.cx, |page, cx| page.pretend_loaded(cx));
    }

    /// The list, as a screen reader says it.
    fn entries(&mut self) -> Vec<String> {
        let tree = a11y_tree::tree(self.cx);
        let tabs = tree.with_role("Tab").into_iter();
        tabs.filter_map(|n| n.label.clone()).collect()
    }

    fn on(&mut self) -> RunPage {
        self.view.read_with(self.cx, |p, _| p.frame.tab)
    }

    fn focused(&mut self) -> Option<A11yNode> {
        let tree = a11y_tree::tree(self.cx);
        let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
        on.cloned()
    }
}

/// What a page is for is there for a screen reader, and no sentence is there twice.
#[gpui::test]
fn a_screen_reader_finds_what_each_page_explains_once(cx: &mut TestAppContext) {
    for tab in RunPage::GROUPS.concat() {
        let p = page(cx, Standing::built_in(Role::Owner), tab);
        let tree = a11y_tree::tree(p.cx);
        assert!(tree.has("Note", tab.description()), "{tab:?}");
        assert_eq!(tree.notes_said_twice(), Vec::<&str>::new(), "{tab:?}");
    }
}

/// In the smallest window "Deleted" was cut to "Dele…".
#[gpui::test]
fn the_logs_kinds_are_whole_words_in_the_smallest_window(cx: &mut TestAppContext) {
    let p = page(cx, Standing::built_in(Role::Owner), RunPage::Log);
    p.cx.simulate_resize(size(px(crate::NARROWEST_WINDOW), px(400.0)));
    p.cx.run_until_parked();
    for kind in ["All", "Bans", "Deleted", "Roles", "Reports"] {
        let drawn = p.cx.debug_bounds(format!("log-kind-{kind}").leak());
        let drawn = drawn.expect("drawn").size.width;
        let words = p.cx.update(|window, cx| {
            let small = crate::appearance::theme(window, cx).size.small;
            let mut font = crate::ui_font::ui_font();
            font.weight = gpui::FontWeight::SEMIBOLD;
            crate::ui_font::width_of(window.text_system(), kind, small, font)
        });
        // Its frame, and the same room at both sides.
        let around = (Theme::space(2) + px(1.0)) * 2.0;
        assert!(drawn >= words + around, "{kind}: {drawn} for {words}");
    }
}

/// And the lines on the page itself, where there's nothing yet and under what you fill in.
#[gpui::test]
fn and_every_line_that_says_what_to_know(cx: &mut TestAppContext) {
    type Filled = fn(&mut RunPanel, &mut Context<RunPanel>);
    const AS_IT_IS: Filled = |_, _| ();
    let pages: [(RunPage, Filled, &[&str]); 9] = [
        (
            RunPage::Reports,
            |p, _| p.reports = Some(Remote::Loaded(Vec::new())),
            &["Nothing to look at. Reported messages and people show up here."],
        ),
        (
            RunPage::Held,
            |p, _| {
                p.peace.held = Some(Remote::Loaded(Vec::new()));
                p.peace.filter = Some(Remote::Loaded(yapp_protocol::peace::WordFilterResponse {
                    entries: Vec::new(),
                    note: String::new(),
                }));
            },
            &[
                "Nothing is held.",
                "No words yet. Messages with a word here are blocked, or held for a moderator.",
                "Matches whole words, whatever their case, accents or look-alike letters. \
                 Moderators, admins and the owner aren't filtered.",
            ],
        ),
        (
            RunPage::People,
            |p, _| p.peace.timeouts = Some(Remote::Loaded(Vec::new())),
            &[
                "No one is timed out.",
                "If a raid starts: pause invites, make newcomers read-only and slow every \
                 channel, until you lift it.",
            ],
        ),
        (
            RunPage::Apps,
            AS_IT_IS,
            &[
                "Apps add commands, buttons and panels to Gamers. Each runs as a bot that may \
                 only do what you approve here.",
            ],
        ),
        (
            RunPage::Webhooks,
            AS_IT_IS,
            &[
                "A webhook is a secret URL that GitHub, CI or a script posts to. Its messages \
                 appear in a channel of Gamers from its own bot.",
                "There's no text channel here for it to post in yet.",
            ],
        ),
        (
            RunPage::Welcome,
            |p, cx| {
                let editor = p.welcome_editor.clone().expect("the owner's");
                editor.update(cx, |e, cx| e.pretend_rules_changed(cx));
            },
            &[
                "The rules changed: everyone else will be asked to agree to them before they \
                 post again.",
                "For everyone here who hasn't chosen their own in Settings.",
            ],
        ),
        (
            RunPage::Emoji,
            |p, _| p.emoji = Some(Remote::Loaded(Vec::new())),
            &[
                "No custom emoji yet.",
                "PNG, JPEG, GIF or WebP, up to 256 KB. Leave the name empty to use the file's.",
            ],
        ),
        (
            RunPage::Bans,
            |p, _| p.bans = Some(Remote::Loaded(Vec::new())),
            &["No one is banned."],
        ),
        (
            RunPage::Log,
            |p, _| {
                p.log = Some(Remote::Loaded(AuditLogResponse {
                    entries: Vec::new(),
                    has_more: false,
                }))
            },
            &[
                "Nothing yet. Removals, bans, role changes, deleted messages and join links show \
                 up here.",
            ],
        ),
    ];
    for (tab, fill, says) in pages {
        let p = page(cx, Standing::built_in(Role::Owner), tab);
        p.view.update(p.cx, |p, cx| {
            fill(p, cx);
            cx.notify();
        });
        let tree = a11y_tree::tree(p.cx);
        tree.explains(says);
        assert_eq!(tree.notes_said_twice(), Vec::<&str>::new(), "{tab:?}");
    }
}

/// Why someone is banned or timed out is read, for each: the same reason may be two people's.
#[gpui::test]
fn why_someone_is_kept_out_is_read(cx: &mut TestAppContext) {
    use time::macros::datetime;
    use yapp_protocol::http::BanDto;
    use yapp_protocol::peace::TimeoutDto;

    use crate::shell_fixture::person;
    let at = datetime!(2026-12-18 12:00 UTC);
    let p = page(cx, Standing::built_in(Role::Owner), RunPage::Bans);
    p.view.update(p.cx, |p, cx| {
        let ban = |name| BanDto {
            user: person(name),
            banned_by: Some(person("Mo")),
            reason: "spam".into(),
            at,
        };
        p.bans = Some(Remote::Loaded(["Bob", "Tom"].map(ban).into()));
        cx.notify();
    });
    let tree = a11y_tree::tree(p.cx);
    assert!(tree.has("Note", "by Mo: spam"));
    assert_eq!(tree.times_said("by Mo: spam"), 2);

    let p = page(cx, Standing::built_in(Role::Owner), RunPage::People);
    p.view.update(p.cx, |p, cx| {
        let out = TimeoutDto {
            user: person("Bob"),
            until: at,
            reason: "shouting".into(),
        };
        p.peace.timeouts = Some(Remote::Loaded(vec![out]));
        cx.notify();
    });
    let tree = a11y_tree::tree(p.cx);
    let why = tree.with_role("Note").into_iter();
    let why = why.filter_map(|n| n.label.as_deref());
    let why: Vec<_> = why.filter(|l| l.starts_with("Timed out until ")).collect();
    assert_eq!(why.len(), 1, "{why:?}");
    assert!(why[0].ends_with(": shouting"), "{why:?}");
}

#[test]
fn each_switch_opens_its_pages_and_no_others() {
    use RunPage::*;
    let (_rt, client, _dir) = offline_client();
    let pages = |me, client: &ClientHandle| pages::pages_for(me, client);
    let owner = Standing::built_in(Role::Owner);
    let old: Vec<_> = vec![People, Channels, Invites, Apps, Emoji, Bans, Log];
    assert_eq!(pages(owner, &client), old, "an older server");

    client.pretend_all_to_run(WorkspaceId::new(), owner);
    assert_eq!(pages(owner, &client), RunPage::GROUPS.concat());
    assert_eq!(pages(only(&[]), &client), [People]);
    for switch in Switch::ALL {
        let theirs: &[RunPage] = match switch {
            Switch::InvitePeople => &[People, Invites],
            Switch::AddEmoji => &[People, Emoji, Sounds],
            Switch::HandleReports => &[Reports, Held, People],
            Switch::ReadAuditLog => &[People, Log],
            Switch::RemovePeople => &[People, Bans],
            Switch::ManageChannels => &[People, Channels],
            Switch::ManageApps => &[People, Apps, Webhooks, GitHub],
            Switch::ChangeLook => &[People, Look],
            Switch::ManageWorkspace => &[
                Held, People, Channels, AiTools, GitHub, Look, Welcome, Sounds,
            ],
            Switch::ManageRoles => &[People, Roles],
            // On People, from someone's menu or in Keep the peace, or not here at all.
            _ => &[People],
        };
        assert_eq!(pages(only(&[switch]), &client), theirs, "{switch:?}");
        let more = theirs.iter().any(|p| !matches!(p, People | Invites));
        assert_eq!(
            pages::helps_run(only(&[switch]), &client),
            more,
            "{switch:?}"
        );
    }
}

#[gpui::test]
fn the_list_has_what_is_yours_and_says_how_many_wait(cx: &mut TestAppContext) {
    let mut p = page(cx, only(&[Switch::HandleReports]), RunPage::Reports);
    assert_eq!(p.entries(), ["Reports", "Held", "People"]);
    p.client.pretend_open_reports(p.workspace, 2);
    p.view.update(p.cx, |p, cx| {
        p.reports = Some(Remote::Loading);
        cx.notify();
    });
    assert_eq!(p.entries(), ["Reports, 2 waiting", "Held", "People"]);
}

#[gpui::test]
fn a_page_that_is_not_yours_opens_on_people(cx: &mut TestAppContext) {
    let mut p = page(cx, only(&[]), RunPage::Roles);
    assert_eq!(p.on(), RunPage::People);
    let tree = a11y_tree::tree(p.cx);
    assert!(
        tree.has("Dialog", "Gamers, People"),
        "nothing for them to run"
    );
}

/// Whatever there is to choose is listed, so typing finds it; what's listed is there.
#[gpui::test]
fn all_that_is_on_the_pages_is_found(cx: &mut TestAppContext) {
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::Reports);
    p.pretend_look();
    for tab in RunPage::GROUPS.concat() {
        p.cx.update(|_, cx| cx.set_global(Drawn::default()));
        p.view.update(p.cx, |p, cx| p.select_tab(tab, cx));
        p.cx.run_until_parked();
        assert_eq!(p.on(), tab);
        let listed: Vec<_> = tab.settings().iter().map(|(name, _)| *name).collect();
        let drawn = p.cx.update(|_, cx| cx.global::<Drawn>().0.clone());
        for name in &listed {
            assert!(drawn.contains(name), "{name} isn't on {tab:?}");
        }
        // The page's own things: these are all it is for.
        let itself = matches!(
            tab,
            RunPage::Invites | RunPage::Log | RunPage::Webhooks | RunPage::GitHub | RunPage::Roles
        );
        let tree = a11y_tree::tree(p.cx);
        if !itself {
            assert_eq!(
                unlisted(&tree, &listed, &[]),
                Vec::<String>::new(),
                "{tab:?}"
            );
        }
    }
}

#[gpui::test]
fn it_is_worked_from_the_keyboard(cx: &mut TestAppContext) {
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::Invites);
    let page = p.view.read_with(p.cx, |p, _| p.frame.page.clone());
    assert!(
        p.cx.update(|window, _| page.is_focused(window)),
        "it begins there"
    );
    p.cx.simulate_keystrokes("tab tab");
    let first = p.focused().expect("something has the keys");
    assert_ne!(first.role, "Tab", "the page's own, not the list: {first:?}");
    p.cx.simulate_keystrokes("cmd-f");
    p.cx.simulate_input("forbidden words");
    p.cx.simulate_keystrokes("enter");
    p.cx.run_until_parked();
    assert_eq!(p.on(), RunPage::Held);
    p.cx.simulate_keystrokes("cmd-f");
    p.cx.simulate_input("nothing like it");
    p.cx.run_until_parked();
    assert_eq!(p.entries(), Vec::<String>::new());
}

#[gpui::test]
fn cmd_s_saves_the_role_being_changed(cx: &mut TestAppContext) {
    let p = page(cx, Standing::built_in(Role::Owner), RunPage::Roles);
    let roles = p.view.read_with(p.cx, |p, _| p.setup.roles.clone());
    let roles = roles.expect("theirs");
    p.cx.simulate_keystrokes("cmd-s");
    let saving =
        |cx: &mut VisualTestContext| roles.read_with(cx, |r, _| roles::tests::is_saving(r));
    assert!(!saving(p.cx), "nothing to save");
    roles.update(p.cx, roles::tests::change_a_role);
    p.cx.run_until_parked();
    p.cx.simulate_keystrokes("cmd-s");
    assert!(saving(p.cx));
}

/// Its save bar comes under the switch you turn.
#[gpui::test]
fn a_roles_switch_stays_in_sight_as_you_turn_it(cx: &mut TestAppContext) {
    let p = page(cx, Standing::built_in(Role::Owner), RunPage::Roles);
    let roles = p.view.read_with(p.cx, |p, _| p.setup.roles.clone());
    let roles = roles.expect("theirs");
    roles.update(p.cx, roles::tests::open_a_role);
    p.cx.run_until_parked();
    let inner = p.view.read_with(p.cx, |p, _| p.frame.inner.scroll.clone());
    AtTheEdge::new(inner, p.cx).turns_in_sight("role-switch-time_out");
}

#[gpui::test]
fn all_of_it_is_in_the_narrowest_window(cx: &mut TestAppContext) {
    let p = page(cx, Standing::built_in(Role::Owner), RunPage::Reports);
    let room = size(px(crate::NARROWEST_WINDOW), px(560.0));
    p.cx.simulate_resize(room);
    for tab in RunPage::GROUPS.concat() {
        p.view.update(p.cx, |p, cx| p.select_tab(tab, cx));
        p.cx.run_until_parked();
        let drawn = p.cx.debug_bounds("run").expect("drawn");
        assert!(drawn.size.width < room.width, "{tab:?}: {drawn:?}");
        if let Some(words) = p.cx.debug_bounds("check-row-words") {
            assert!(words.right() < drawn.right(), "{tab:?}: {words:?}");
        }
    }
}

/// Its page is made there too, to list and revoke whatever tokens exist.
#[gpui::test]
fn ai_tools_wait_for_the_server_to_have_something_to_show(cx: &mut TestAppContext) {
    let owner = Standing::built_in(Role::Owner);
    let mut p = page_on(cx, owner, RunPage::AiTools, false);
    assert!(p.view.read_with(p.cx, |p, _| p.setup.ai_tools.is_some()));
    assert!(!p.entries().contains(&"AI tools".into()));
    assert_eq!(p.on(), RunPage::People);
}

#[gpui::test]
fn the_ai_tools_page_says_what_it_allows(cx: &mut TestAppContext) {
    use crate::settings::ai_tools::workspace::WHAT_IT_ALLOWS;
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::AiTools);
    assert!(p.entries().contains(&"AI tools".into()));
    let tree = a11y_tree::tree(p.cx);
    let says = |n: &A11yNode| n.label.as_deref() == Some(WHAT_IT_ALLOWS);
    assert!(tree.nodes.iter().any(says));
}

#[gpui::test]
fn the_github_page_says_who_asks_github_and_turns_its_cards_off(cx: &mut TestAppContext) {
    let p = page(cx, Standing::built_in(Role::Owner), RunPage::GitHub);
    let tree = a11y_tree::tree(p.cx);
    for said in [github::WHAT_IT_DOES, github::THE_LIMIT] {
        let says = |n: &A11yNode| n.label.as_deref() == Some(said);
        assert!(tree.nodes.iter().any(says), "{said}");
    }
    let switch = tree.labelled("Show cards for GitHub links in Gamers");
    assert!(switch.accepts("Click"));
}

/// The shell in a workspace of yours whose server has everything.
fn shell(cx: &mut TestAppContext, role: Role) -> Opened<'_> {
    let mut o = open(
        cx,
        vec![workspace("Gamers", role, &["general"])],
        Vec::new(),
    );
    o.shell(|s, _, cx| {
        let (id, me) = (s.workspaces[0].id, s.workspaces[0].standing);
        s.client.pretend_all_to_run(id, me);
        s.select_channel(s.workspaces[0].channels[0].id, cx);
    });
    o
}

fn opened_on(o: &mut Opened<'_>) -> Option<RunPage> {
    o.shell(|s, _, cx| s.run_panel().map(|p| p.read(cx).frame.tab))
}

#[gpui::test]
fn what_opened_the_members_panel_opens_the_page_for_it(cx: &mut TestAppContext) {
    use crate::palette::Command;
    use crate::workspace_menu::Action;
    let mut o = shell(cx, Role::Owner);
    let general = o.shell(|s, _, _| s.workspaces[0].channels[0].id);
    let id = o.shell(|s, _, _| s.workspaces[0].id);
    type Way<'a> = (&'a str, RunPage, Box<dyn Fn(&mut Opened<'_>)>);
    let command = |c: Command| -> Box<dyn Fn(&mut Opened<'_>)> {
        Box::new(move |o| o.shell(|s, window, cx| s.run_command(c, window, cx)))
    };
    let menu = |a: Action| -> Box<dyn Fn(&mut Opened<'_>)> {
        Box::new(move |o| o.shell(|s, window, cx| s.do_in_workspace(0, a, window, cx)))
    };
    let ways: Vec<Way<'_>> = vec![
        ("Members", RunPage::People, command(Command::Members)),
        ("Invite", RunPage::Invites, command(Command::InvitePeople)),
        ("the menu's Members", RunPage::People, menu(Action::Members)),
        (
            "the menu's Invite",
            RunPage::Invites,
            menu(Action::InvitePeople),
        ),
        ("the menu's Run", RunPage::Reports, menu(Action::Run)),
        (
            "a channel's Invite people",
            RunPage::Invites,
            Box::new(move |o| {
                o.shell(|s, window, cx| s.open_members_for(general, true, window, cx))
            }),
        ),
        (
            "an app's card",
            RunPage::Apps,
            Box::new(|o| o.shell(|s, window, cx| s.open_app_settings(UserId::new(), window, cx))),
        ),
    ];
    for (way, page, go) in ways {
        go(&mut o);
        assert_eq!(opened_on(&mut o), Some(page), "{way}");
        o.shell(|s, window, cx| s.close_modal(window, cx));
        assert_eq!(opened_on(&mut o), None, "{way}");
    }
    // While reports wait, Members leads to them: the red count on it is theirs.
    o.shell(|s, _, _| s.client.pretend_open_reports(id, 1));
    o.shell(|s, window, cx| s.run_command(Command::Members, window, cx));
    assert_eq!(opened_on(&mut o), Some(RunPage::Reports));
}

/// The page they're on goes when it's no longer theirs; one still theirs stays, with what
/// isn't saved.
#[gpui::test]
fn the_pages_follow_where_you_stand(cx: &mut TestAppContext) {
    let mut o = shell(cx, Role::Owner);
    let panel = o.shell(|s, window, cx| s.open_run(0, RunPage::Roles, window, cx));
    let panel = panel.expect("open");
    let webhooks = |o: &mut Opened<'_>| {
        let page = panel.read_with(o.cx, |p, _| p.setup.webhooks.clone());
        page.map(|p| p.entity_id())
    };
    let kept = webhooks(&mut o);
    assert!(kept.is_some());
    for (role, on, theirs) in [
        (Role::Admin, RunPage::Roles, true),
        (Role::Moderator, RunPage::People, false),
    ] {
        let mut list = standing::tests::listed(o.shell(|s, _, _| s.workspaces[0].id), role);
        let now = Standing::built_in(role);
        let has = Switch::ALL.into_iter().filter(|s| now.switches().has(*s));
        list.workspaces[0].standing = Some(yapp_protocol::roles::StandingDto {
            level: now.level(),
            switches: has.collect(),
            roles: Vec::new(),
        });
        let client = o.shell(|s, _, _| s.client.clone());
        o.rt.block_on(client.list_for_tests(list)).unwrap();
        o.shell(|s, _, cx| s.channels_changed(cx));
        assert_eq!(opened_on(&mut o), Some(on), "{role:?}");
        assert_eq!(webhooks(&mut o), kept.filter(|_| theirs), "{role:?}");
    }
}

#[gpui::test]
fn trying_out_a_role_shows_only_its_pages(cx: &mut TestAppContext) {
    let mut o = shell(cx, Role::Owner);
    o.shell(|s, window, cx| {
        s.open_run(0, RunPage::Roles, window, cx);
        let trial = crate::trying_out::Trial {
            workspace: s.workspaces[0].id,
            standing: only(&[Switch::ReadAuditLog]),
            roles: Vec::new(),
            who: "a Clerk".into(),
        };
        s.try_out(trial, window, cx);
    });
    let panel = o.shell(|s, window, cx| s.open_run(0, RunPage::Roles, window, cx));
    let panel = panel.expect("open");
    assert_eq!(opened_on(&mut o), Some(RunPage::People));
    let tree = a11y_tree::tree(o.cx);
    let tabs = tree.with_role("Tab").into_iter();
    let tabs: Vec<_> = tabs.filter_map(|n| n.label.clone()).collect();
    assert_eq!(tabs, ["People", "Log"]);
    // What's pressed says so, as everywhere while it's tried out.
    panel.update(o.cx, |p, cx| {
        p.busy = false;
        let (client, ws) = (p.client.clone(), p.target.workspace);
        let job = async move { client.remove_member(ws, UserId::new()).await };
        p.act(job, After::Stay, cx);
    });
    let said = crate::form::testing::run_jobs_until(&o.rt, o.cx, |cx| {
        panel.read_with(cx, |p, _| p.error.is_some())
    });
    assert!(said);
    let why = panel.read_with(o.cx, |p, _| p.error.clone()).unwrap();
    assert!(why.contains("trying out"), "{why}");
    // And back on the page it was started from.
    o.shell(|s, window, cx| s.stop_trying_out(window, cx));
    assert_eq!(opened_on(&mut o), Some(RunPage::Roles));
}

#[gpui::test]
fn a_report_is_one_card_with_everything_within_reach(cx: &mut TestAppContext) {
    let mut p = page(
        cx,
        only(&[
            Switch::HandleReports,
            Switch::DeleteMessages,
            Switch::RemovePeople,
        ]),
        RunPage::Reports,
    );
    let mut group = reports::tests::message_group(false);
    let mut carol = member(Role::Member);
    carol.user = group.target.clone().expect("someone");
    group.reports.push(group.reports[0].clone());
    p.view.update(p.cx, |p, cx| {
        p._tasks.clear();
        p.members = Remote::Loaded(vec![carol]);
        p.reports = Some(Remote::Loaded(vec![group]));
        cx.notify();
    });
    assert_eq!(p.entries()[0], "Reports, 1 waiting");
    let tree = a11y_tree::tree(p.cx);
    let card = tree.labelled("A message by Carol");
    assert_eq!(card.role, "Group");
    let mut order = Vec::new();
    p.cx.update(|window, cx| window.focus(&p.view.read(cx).frame.page.clone(), cx));
    for _ in 0..5 {
        p.cx.simulate_keystrokes("tab");
        order.extend(p.focused().and_then(|n| n.label));
    }
    let actions = [
        "Dismiss the report about Carol",
        "Delete Carol's message",
        "Remove Carol",
        "Ban Carol",
    ];
    assert_eq!(order[1..], actions, "after Close, by Tab alone");
}

#[gpui::test]
fn someone_is_found_by_name_and_by_role(cx: &mut TestAppContext) {
    let mut p = page(cx, Standing::built_in(Role::Owner), RunPage::People);
    let people = |names: &[(&str, Role)]| -> Vec<MemberDto> {
        let people = names.iter().map(|(name, role)| {
            let mut m = member(*role);
            m.user.display_name = (*name).into();
            m
        });
        people.collect()
    };
    let mut names = vec![("Ada", Role::Owner), ("Kim", Role::Moderator)];
    names.extend(["Per", "Tom", "Liv", "Eva", "Jon"].map(|n| (n, Role::Member)));
    let shown = |p: &mut Page<'_>| -> Vec<String> {
        let tree = a11y_tree::tree(p.cx);
        let rows = tree.with_role("Button").into_iter();
        let rows = rows.filter_map(|n| n.label.clone());
        rows.filter_map(|l| l.strip_prefix("Actions for ").map(str::to_owned))
            .collect()
    };
    let set = |p: &mut Page<'_>, list: Vec<MemberDto>| {
        p.view.update(p.cx, |p, cx| {
            p._tasks.clear();
            p.people_arrived(Remote::Loaded(list), Vec::new(), cx);
            cx.notify();
        });
        p.cx.run_until_parked();
    };
    set(&mut p, people(&names));
    assert!(
        !a11y_tree::tree(p.cx).has("ComboBox", "Role"),
        "few enough to see"
    );
    names.extend([("Kai", Role::Member), ("Bo", Role::Member)]);
    set(&mut p, people(&names));
    assert_eq!(shown(&mut p).len(), names.len());
    p.view
        .update(p.cx, |p, cx| p.finding.look_for("k", None, cx));
    assert_eq!(shown(&mut p), ["Kim", "Kai"]);
    p.view
        .update(p.cx, |p, cx| p.finding.look_for("k", Some("Moderator"), cx));
    assert_eq!(shown(&mut p), ["Kim"]);
    // The last moderator is one no more: nobody is hidden behind a role that's gone.
    names[1].1 = Role::Member;
    set(&mut p, people(&names));
    assert_eq!(shown(&mut p), ["Kim", "Kai"]);
}

/// Someone kept out of the channel behind the page: only those who could have kept them
/// out are offered to let them back in.
#[gpui::test]
fn someone_kept_out_of_the_open_channel_is_let_back_in_from_their_row(cx: &mut TestAppContext) {
    use crate::keeping_out::known::tests::a_ban;
    let bob = member(Role::Member);
    for (switches, offered) in [
        (&[Switch::KeepOut][..], true),
        (&[Switch::TimeOut][..], false),
    ] {
        let p = page(cx, only(switches), RunPage::People);
        let (general, them) = (ChannelId::new(), bob.clone());
        p.view.update(p.cx, |p, cx| {
            p._tasks.clear();
            p.target.open_channel = Some((general, "#general".into()));
            p.members = Remote::Loaded(vec![them.clone()]);
            cx.notify();
        });
        p.cx.run_until_parked();
        p.cx.update(|window, cx| {
            p.view.update(cx, |p, cx| {
                let before = p.kept_out.ask(general);
                p.person_keyed(&them, window, cx);
                let number = p.kept_out.ask(general);
                assert_eq!(number, before + 2, "the menu asked as it opened");
                p.kept_out.arrived(number, vec![a_ban(&them.user, None)]);
                cx.notify();
            })
        });
        p.cx.run_until_parked();
        let tree = a11y_tree::tree(p.cx);
        for label in ["Let back into #general", "Change how long…"] {
            assert_eq!(
                tree.has("MenuItem", label),
                offered,
                "{label}: {switches:?}"
            );
        }
    }
}

/// What a server on this computer says of the workspace.
#[derive(Default)]
struct Said {
    note: &'static str,
    asked: Vec<String>,
    /// It answers nothing it's asked now.
    broken: bool,
    /// What it's asked about next that it answers late: once the other end is dropped.
    late: Option<(&'static str, oneshot::Receiver<()>)>,
}

impl Said {
    /// What it says about `what`, the last part of an address. There's nothing in its lists.
    fn answer(&self, what: &str) -> (u16, String) {
        let answer = match what {
            _ if self.broken => return (500, "{}".into()),
            "word-filter" => serde_json::json!({ "entries": [], "note": self.note }),
            "audit" => serde_json::json!({ "entries": [], "has_more": false }),
            "reports" => serde_json::json!({ "groups": [] }),
            "bans" | "emoji" | "held" | "invites" | "members" | "timeouts" => {
                serde_json::json!({ what: [] })
            }
            _ => return (500, "{}".into()),
        };
        (200, answer.to_string())
    }

    /// The next time it's asked about `what` it answers as it would then, but only once
    /// what this returns is dropped.
    fn is_late_with(&mut self, what: &'static str) -> oneshot::Sender<()> {
        let (go, wait) = oneshot::channel();
        self.late = Some((what, wait));
        go
    }
}

type Server = std::sync::Arc<std::sync::Mutex<Said>>;

/// [`page`], over that server.
fn page_served(cx: &mut TestAppContext, me: Standing, first: RunPage) -> (Page<'_>, Server) {
    let server = Server::default();
    let at = server.clone();
    let served = crate::form::testing::client_served(move |asked| {
        let mut said = at.lock().unwrap();
        let path = asked.path.split('?').next().unwrap_or_default();
        let what = path.rsplit('/').next().unwrap_or_default();
        let answer = said.answer(what);
        let late = said.late.take_if(|(late, _)| *late == what);
        said.asked.push(asked.path);
        async move {
            if let Some((_, go)) = late {
                let _ = go.await;
            }
            answer
        }
    });
    (page_of(cx, served, me, first, true), server)
}

impl Page<'_> {
    fn until(&mut self, done: impl Fn(&RunPanel, &App) -> bool) -> bool {
        let view = self.view.clone();
        crate::form::testing::run_jobs_until(&self._kept.0, self.cx, |cx| view.read_with(cx, &done))
    }

    /// Wait until the server was asked about what it is late with.
    fn asked_what_is_late(&mut self, server: &Server) {
        assert!(self.until(|_, _| server.lock().unwrap().late.is_none()));
    }

    /// Wait for every answer that's on its way.
    fn all_answered(&mut self) {
        assert!(self.until(|p, _| p._tasks.iter().all(gpui::Task::is_ready)));
    }
}

fn is_here<T>(section: &Option<Remote<T>>) -> bool {
    section.as_ref().is_some_and(|s| s.loaded().is_some())
}

/// Fetched again while the first answer is still on its way: that one comes last.
#[gpui::test]
fn an_older_answer_never_replaces_a_newer_one(cx: &mut TestAppContext) {
    type Shown = fn(&RunPanel) -> bool;
    let sections: [(&'static str, Shown); 9] = [
        ("members", |p| p.members.loaded().is_some()),
        ("invites", |p| is_here(&p.invites)),
        ("emoji", |p| is_here(&p.emoji)),
        ("bans", |p| is_here(&p.bans)),
        ("audit", |p| is_here(&p.log)),
        ("reports", |p| is_here(&p.reports)),
        ("timeouts", |p| is_here(&p.peace.timeouts)),
        ("held", |p| is_here(&p.peace.held)),
        ("word-filter", |p| is_here(&p.peace.filter)),
    ];
    let mut replaced = Vec::new();
    for (what, shown) in sections {
        let (mut p, server) = page_served(cx, Standing::built_in(Role::Owner), RunPage::People);
        let go = {
            let mut said = server.lock().unwrap();
            said.broken = true;
            said.is_late_with(what)
        };
        p.asked_what_is_late(&server);
        server.lock().unwrap().broken = false;
        p.view.update(p.cx, |p, cx| p.load(cx));
        assert!(p.until(|p, _| shown(p)), "{what}");
        drop(go);
        p.all_answered();
        if !p.view.read_with(p.cx, |p, _| shown(p)) {
            replaced.push(what);
        }
    }
    assert!(replaced.is_empty(), "{replaced:?}");
}

/// The same for the log, also when another view of it was picked meanwhile, and the first one
/// again.
#[gpui::test]
fn the_log_shows_the_newest_answer_of_the_view_picked(cx: &mut TestAppContext) {
    for picks in [&[1][..], &[1, 0]] {
        let (mut p, server) = page_served(cx, Standing::built_in(Role::Owner), RunPage::Log);
        let go = {
            let mut said = server.lock().unwrap();
            said.broken = true;
            said.is_late_with("audit")
        };
        p.asked_what_is_late(&server);
        server.lock().unwrap().broken = false;
        for kinds in picks {
            p.view.update(p.cx, |p, cx| {
                p.pick_log_kinds(moderation::LogKinds(*kinds), cx)
            });
            assert!(p.until(|p, _| is_here(&p.log)), "{picks:?}");
        }
        drop(go);
        p.all_answered();
        assert!(p.view.read_with(p.cx, |p, _| is_here(&p.log)), "{picks:?}");
    }
}

#[gpui::test]
fn an_older_note_never_replaces_a_newer_one(cx: &mut TestAppContext) {
    let (mut p, server) = page_served(cx, only(&[Switch::ManageWorkspace]), RunPage::Held);
    let go = {
        let mut said = server.lock().unwrap();
        said.note = "Be kind";
        said.is_late_with("word-filter")
    };
    p.asked_what_is_late(&server);
    server.lock().unwrap().note = "Be nice";
    p.view.update(p.cx, |p, cx| p.load_peace(cx));
    assert!(p.until(|p, _| is_here(&p.peace.filter)));
    drop(go);
    p.all_answered();
    let field = p.view.read_with(p.cx, |p, _| p.peace.filter_note.clone());
    let note = field.read_with(p.cx, |i, _| i.text().to_owned());
    assert_eq!(note, "Be nice");
}

/// Anything that changes here fetches the page again, while you may be typing.
#[gpui::test]
fn a_note_being_written_outlasts_a_reload(cx: &mut TestAppContext) {
    let (mut p, server) = page_served(cx, only(&[Switch::ManageWorkspace]), RunPage::Held);
    let reload = |p: &mut Page<'_>, note: &'static str| {
        server.lock().unwrap().note = note;
        p.view.update(p.cx, |p, cx| p.load_peace(cx));
        p.all_answered();
        assert!(p.view.read_with(p.cx, |p, _| is_here(&p.peace.filter)));
        let field = p.view.read_with(p.cx, |p, _| p.peace.filter_note.clone());
        field.read_with(p.cx, |i, _| i.text().to_owned())
    };
    assert_eq!(reload(&mut p, "Be kind"), "Be kind");
    assert_eq!(
        reload(&mut p, "Be nice"),
        "Be nice",
        "nothing typed: it follows"
    );
    let field = p.view.read_with(p.cx, |p, _| p.peace.filter_note.clone());
    field.update(p.cx, |i, cx| i.set_text("Mind your", cx));
    assert_eq!(reload(&mut p, "Be nice"), "Mind your");
    assert_eq!(reload(&mut p, "Be good"), "Mind your");
    // Saved, it's what the server has, and follows again.
    assert_eq!(reload(&mut p, "Mind your"), "Mind your");
    assert_eq!(reload(&mut p, "Be kind"), "Be kind");
}

/// While a role was tried out nothing reached the page.
#[gpui::test]
fn it_is_fetched_again_when_it_comes_back(cx: &mut TestAppContext) {
    let (mut p, server) = page_served(cx, Standing::built_in(Role::Owner), RunPage::People);
    assert!(p.until(|p, _| p.members.loaded().is_some()));
    p.view.update(p.cx, |p, _| p.members = Remote::Loading);
    server.lock().unwrap().asked.clear();
    p.cx.update(|window, cx| p.view.update(cx, |p, cx| p.came_back(window, cx)));
    assert!(p.until(|p, _| p.members.loaded().is_some()));
    let asked = server.lock().unwrap().asked.clone();
    assert!(asked.iter().any(|path| path.contains("/reports")));
}

#[gpui::test]
fn what_went_wrong_doesnt_hide_the_save_bar(cx: &mut TestAppContext) {
    let p = page(cx, Standing::built_in(Role::Owner), RunPage::Roles);
    let roles = p.view.read_with(p.cx, |p, _| p.setup.roles.clone());
    roles
        .expect("theirs")
        .update(p.cx, roles::tests::change_a_role);
    p.view.update(p.cx, |p, cx| {
        p.error = Some("The server didn't answer".into());
        cx.notify();
    });
    let tree = a11y_tree::tree(p.cx);
    assert!(tree.has("Button", "Save"));
    let says = |n: &A11yNode| (n.label.as_deref()).is_some_and(|l| l.contains("didn't answer"));
    assert!(tree.nodes.iter().any(says));
}

/// Without the roles, a role that lets people make webhooks looks like any other.
#[gpui::test]
fn makers_arent_judged_by_roles_that_didnt_come(cx: &mut TestAppContext) {
    use crate::role_look::tests::{a_member, a_role, built_ins};
    let p = page(cx, Standing::built_in(Role::Owner), RunPage::Webhooks);
    let webhooks = p.view.read_with(p.cx, |p, _| p.setup.webhooks.clone());
    let webhooks = webhooks.expect("theirs");
    let host = a_role("Host", &[Switch::ManageApps]);
    let kim = a_member("Kim", Role::Member, &[host.id]);
    let mut all = built_ins();
    all.push(host);
    let mut marked = |roles: Vec<RoleDto>| {
        p.view.update(p.cx, |p, cx| {
            p._tasks.clear();
            p.people_arrived(Remote::Loaded(vec![kim.clone()]), roles, cx)
        });
        webhooks.read_with(p.cx, |w, _| w.marks_for_tests(kim.user.id))
    };
    assert_eq!(marked(Vec::new()), None);
    assert_eq!(marked(all), None);
    assert!(marked(built_ins()).is_some());
}

/// It follows the channel, and whether you may keep people out of it, while it's open.
#[gpui::test]
fn the_channel_behind_the_page_is_known_to_those_who_may(cx: &mut TestAppContext) {
    let both = vec![
        workspace("Gamers", Role::Moderator, &["general"]),
        workspace("Work", Role::Moderator, &["plans"]),
    ];
    let mut o = open(cx, both, Vec::new());
    o.shell(|s, _, cx| {
        s.client.channel_bans_for_tests(true);
        s.select_channel(s.workspaces[0].channels[0].id, cx);
    });
    let general = o.shell(|s, _, _| s.workspaces[0].channels[0].id);
    let behind = |o: &mut Opened<'_>| {
        o.shell(|s, _, cx| {
            s.run_panel()
                .and_then(|p| p.read(cx).target.open_channel.clone())
        })
    };
    let here = Some((general, "#general".to_owned()));
    o.shell(|s, window, cx| s.open_run(1, RunPage::People, window, cx).is_some());
    assert_eq!(behind(&mut o), None, "another workspace's");
    o.shell(|s, window, cx| s.open_run(0, RunPage::People, window, cx).is_some());
    assert_eq!(behind(&mut o), here);
    for (role, there) in [(Role::Member, None), (Role::Moderator, here)] {
        let mut list = standing::tests::listed(o.shell(|s, _, _| s.workspaces[0].id), role);
        let mut now = workspace("Gamers", role, &["general"]).channels;
        now[0].id = general;
        now[0].workspace_id = list.workspaces[0].id;
        list.workspaces[0].channels = now;
        let client = o.shell(|s, _, _| s.client.clone());
        o.rt.block_on(client.list_for_tests(list)).unwrap();
        o.shell(|s, _, cx| s.channels_changed(cx));
        assert_eq!(behind(&mut o), there, "{role:?}");
    }
    o.shell(|s, window, cx| s.close_modal(window, cx));
    let writing = o.shell(|s, window, cx| {
        let input = s.composer.input.clone();
        input.focus_handle(cx).is_focused(window)
    });
    assert!(writing, "the keys go to the message box");
}
