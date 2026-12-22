//! The Roles page as assistive technology and the keyboard get it: the list, a role with
//! its cards, its preview and who has it, and that it offers nothing the server refuses.

use gpui::{Entity, TestAppContext, VisualTestContext};
use yapp_client_core::ClientHandle;
use yapp_domain::{Level, Role, RoleId, Standing, Switch, Switches, UserId, WorkspaceId};
use yapp_protocol::http::MemberDto;
use yapp_protocol::roles::{BuiltInRole, RoleDto, WentRoleDto};

use super::{Open, RolesPage, listed, taken_line};
use crate::a11y_tree::{self, A11yTree};
use crate::remote::Remote;
use crate::role_look::tests::{a_member, a_role, built_ins};
use crate::theme::Theme;

struct Shown<'a> {
    page: Entity<RolesPage>,
    cx: &'a mut VisualTestContext,
    helper: RoleId,
    _rt: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

/// The page for someone at `standing`, with the built-in roles and Helper, which Kim and
/// Per have; Tom has none.
fn shown(cx: &mut TestAppContext, standing: Standing) -> Shown<'_> {
    cx.update(crate::text_input::bind_keys);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let client = rt
        .block_on(ClientHandle::open_offline(
            &dir.path().join("c.sqlite3"),
            UserId::new(),
        ))
        .unwrap();
    client.pretend_roles();
    let handle = rt.handle().clone();
    let helper = a_role("Helper", &[Switch::TimeOut, Switch::HandleReports]);
    let id = helper.id;
    let mut roles = built_ins();
    roles.push(helper);
    let people = vec![
        a_member("Ada", Role::Owner, &[]),
        a_member("Kim", Role::Member, &[id]),
        a_member("Per", Role::Member, &[id]),
        a_member("Tom", Role::Member, &[]),
    ];
    let (page, cx) = cx.add_window_view(move |_, cx| {
        let ws = WorkspaceId::new();
        let mut page = RolesPage::new(handle, client, Theme::load(false), ws, standing, cx);
        page.arrived(roles, people, cx);
        page
    });
    cx.run_until_parked();
    Shown {
        page,
        cx,
        helper: id,
        _rt: rt,
        _dir: dir,
    }
}

impl Shown<'_> {
    fn open(&mut self, open: Open) -> A11yTree {
        self.page.update(self.cx, |p, cx| p.open_a_role(open, cx));
        self.tree()
    }

    fn built_in(&mut self, which: BuiltInRole) -> A11yTree {
        let id = self.page.read_with(self.cx, |p, _| {
            let mut roles = p.roles().iter();
            roles.find(|r| r.built_in == Some(which)).unwrap().id
        });
        self.open(Open::Role(id))
    }

    fn tree(&mut self) -> A11yTree {
        self.cx.run_until_parked();
        a11y_tree::tree(self.cx)
    }

    fn update(&mut self, change: impl FnOnce(&mut RolesPage, &mut gpui::Context<RolesPage>)) {
        self.page.update(self.cx, change);
        self.cx.run_until_parked();
    }
}

fn labels(tree: &A11yTree, role: &str) -> Vec<String> {
    let nodes = tree.with_role(role).into_iter();
    nodes.filter_map(|n| n.label.clone()).collect()
}

fn admin() -> Standing {
    Standing::built_in(Role::Admin)
}

#[gpui::test]
fn the_list_says_how_many_have_each_role(cx: &mut TestAppContext) {
    let mut page = shown(cx, admin());
    let buttons = labels(&page.tree(), "Button");
    for row in [
        "Helper, 2 people",
        "Owner, 1 person",
        "Moderator, 0 people",
        "Everyone, 4 people",
        "New role",
    ] {
        assert!(buttons.iter().any(|b| b == row), "{row}: {buttons:?}");
    }
}

#[gpui::test]
fn a_role_opens_with_its_cards_folded_but_the_first_two_with_something_on(cx: &mut TestAppContext) {
    let mut page = shown(cx, admin());
    let helper = page.helper;
    let tree = page.open(Open::Role(helper));
    let cards = labels(&tree, "Button");
    let card = |title: &str| {
        let found = cards.iter().find(|b| b.starts_with(title));
        found
            .cloned()
            .unwrap_or_else(|| panic!("{title}: {cards:?}"))
    };
    assert!(card("Voice rooms, Off. Hosting games").ends_with("calls"));
    assert!(card("Messages, 1 of 4").ends_with("Keeping channels readable"));
    assert!(card("People, 1 of 3").ends_with("breaks the rules"));
    let switches = labels(&tree, "Switch");
    assert_eq!(switches.len(), 7, "Messages and People: {switches:?}");

    page.update(|p, cx| p.fold(super::Category::People, cx));
    let cards = labels(&page.tree(), "Button");
    let folded = "People, 1 of 3. Time people out";
    assert!(cards.iter().any(|b| b == folded), "{cards:?}");
}

#[gpui::test]
fn turning_a_switch_changes_the_preview_and_brings_the_save_bar(cx: &mut TestAppContext) {
    let mut page = shown(cx, admin());
    let helper = page.helper;
    let tree = page.open(Open::Role(helper));
    let says = |tree: &A11yTree| {
        let groups = labels(tree, "Group");
        groups
            .into_iter()
            .find(|g| g.starts_with("Preview"))
            .unwrap()
    };
    assert_eq!(
        says(&tree),
        "Preview: a Helper can: Handle reports, Time people out"
    );
    let bar = |page: &mut Shown| page.page.update(page.cx, |p, cx| p.save_bar(cx).is_some());
    assert!(!bar(&mut page), "nothing changed");

    page.update(|p, cx| p.flip(Switch::MovePeople, cx));
    let tree = page.tree();
    assert!(says(&tree).contains("Move people between rooms"));
    assert!(bar(&mut page));

    // Another role and back: it's kept, and the list says so.
    page.update(|p, cx| p.close_role(cx));
    let rows = labels(&page.tree(), "Button");
    assert!(rows.iter().any(|r| r == "Helper, 2 people, not saved"));
    let tree = page.open(Open::Role(helper));
    assert!(says(&tree).contains("Move people"));

    page.update(|p, cx| p.undo(cx));
    assert!(!bar(&mut page));
    assert!(!says(&page.tree()).contains("Move people"));
}

#[gpui::test]
fn a_new_name_waits_for_save_and_undo_puts_the_old_one_back(cx: &mut TestAppContext) {
    let mut page = shown(cx, admin());
    let helper = page.helper;
    page.open(Open::Role(helper));
    let field = page.page.read_with(page.cx, |p, _| p.name.clone());
    field.update(page.cx, |i, cx| i.set_text("Admin", cx));
    page.cx.run_until_parked();
    let draft = |page: &Shown| page.page.read_with(page.cx, |p, _| p.drafts.len());
    assert_eq!(draft(&page), 1);
    // A name that's refused is said on the page, and nothing is sent.
    page.update(|p, cx| p.save(cx));
    let alerts = labels(&page.tree(), "Alert");
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    page.update(|p, cx| p.undo(cx));
    let name = field.read_with(page.cx, |i, _| i.text().to_owned());
    assert_eq!((name.as_str(), draft(&page)), ("Helper", 0));
}

#[gpui::test]
fn everyone_has_only_everyday_cards_and_the_admins_role_none_to_change(cx: &mut TestAppContext) {
    let mut page = shown(cx, admin());
    let tree = page.built_in(BuiltInRole::Everyone);
    let buttons = labels(&tree, "Button");
    let has = |buttons: &[String], start: &str| buttons.iter().any(|b| b.starts_with(start));
    assert!(has(&buttons, "Voice rooms") && has(&buttons, "Community"));
    assert!(!has(&buttons, "Messages") && !has(&buttons, "Delete"));
    assert!(!labels(&tree, "Group").iter().any(|g| g == "Who has it"));

    let tree = page.built_in(BuiltInRole::Admin);
    let turned: Vec<_> = tree.with_role("Switch");
    assert!(!turned.is_empty() && turned.iter().all(|s| !s.accepts("Click")));
}

#[gpui::test]
fn someone_who_manages_roles_is_offered_only_what_they_have(cx: &mut TestAppContext) {
    let has = Switches::of(&[Switch::ManageRoles, Switch::TimeOut, Switch::HandleReports]);
    let mut page = shown(cx, Standing::said(Role::Member, Level::Staff, has));
    // Kim and Per are staff by the role, as this person is: it isn't theirs to change.
    let helper = page.helper;
    let tree = page.open(Open::Role(helper));
    assert!(tree.with_role("Switch").iter().all(|s| !s.accepts("Click")));
    let buttons = labels(&tree, "Button");
    assert!(
        !buttons.iter().any(|b| b.starts_with("Take ")),
        "{buttons:?}"
    );
    assert!(!buttons.iter().any(|b| b == "Delete"));
    assert!(buttons.iter().any(|b| b == "Give Helper to Tom"));
    assert!(!buttons.iter().any(|b| b == "Give Helper to Ada"));

    page.update(|p, cx| {
        let Remote::Loaded(here) = &mut p.here else {
            unreachable!()
        };
        here.people.retain(|m: &MemberDto| m.roles.is_empty());
        cx.notify();
    });
    let tree = page.tree();
    let switch = |name: &str| {
        let all = tree.with_role("Switch").into_iter();
        let mut named = all.filter(|s| s.label.as_deref().is_some_and(|l| l.starts_with(name)));
        named
            .next()
            .unwrap_or_else(|| panic!("{name}"))
            .accepts("Click")
    };
    assert!(switch("Time people out") && !switch("Lift bans"));
}

#[gpui::test]
fn a_new_role_starts_from_what_its_for(cx: &mut TestAppContext) {
    let mut page = shown(cx, admin());
    page.update(|p, cx| {
        p.starting = true;
        cx.notify();
    });
    let buttons = labels(&page.tree(), "Button");
    for start in [
        "Group. ",
        "Game host. ",
        "Event host. ",
        "Helper. ",
        "Bot manager. ",
    ] {
        assert!(buttons.iter().any(|b| b.starts_with(start)), "{start}");
    }
}

#[test]
fn what_went_along_is_named() {
    let went = |names: &[&str]| -> Vec<WentRoleDto> {
        let named = names.iter().map(|n| WentRoleDto {
            id: RoleId::new(),
            name: (*n).into(),
        });
        named.collect()
    };
    assert_eq!(taken_line("Kim", "Lead", &[]), "Kim no longer has Lead.");
    let two = went(&["Copy", "Host"]);
    let line = taken_line("Kim", "Lead", &two);
    assert_eq!(line, "Kim no longer has Lead, nor Copy and Host.");
    assert_eq!(listed(&went(&["A", "B", "C"])), "A, B and C");
}

/// Roles as the tests above have them are what the server sends to staff.
#[test]
fn a_role_without_its_switches_turns_nothing_on() {
    let role = RoleDto {
        switches: None,
        ..a_role("Group", &[])
    };
    assert!(super::turns_on(&role).is_empty());
}
