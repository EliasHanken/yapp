//! The Roles page as assistive technology and the keyboard get it: the list, a role with
//! its cards, its preview and who has it, and that it offers nothing the server refuses.

use gpui::{Entity, TestAppContext, VisualTestContext};
use yapp_client_core::{ClientHandle, role_rules};
use yapp_domain::{Level, Role, RoleIcon, RoleId, Standing, Switch, Switches, UserId, WorkspaceId};
use yapp_protocol::http::MemberDto;
use yapp_protocol::roles::{BuiltInRole, RoleDto, StillRoleDto};

use super::catalog::Category;
use super::{Open, RolesPage};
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
    assert!(card("People, 1 of 4").ends_with("breaks the rules"));
    let switches = labels(&tree, "Switch");
    assert_eq!(switches.len(), 8, "Messages and People: {switches:?}");

    page.update(|p, cx| p.fold(Category::People, cx));
    let cards = labels(&page.tree(), "Button");
    let folded = "People, 1 of 4. Time people out";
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
    assert!(turns(&tree, "Time people out") && !turns(&tree, "Lift bans"));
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

/// Whether each switch on the page can be turned, by the start of its label.
fn turns(tree: &A11yTree, name: &str) -> bool {
    let all = tree.with_role("Switch").into_iter();
    let mut named = all.filter(|s| s.label.as_deref().is_some_and(|l| l.starts_with(name)));
    let found = named.next();
    found.unwrap_or_else(|| panic!("{name}")).accepts("Click")
}

/// Saving takes a moment, and the page stays usable meanwhile.
#[gpui::test]
fn what_you_change_while_its_saved_isnt_lost(cx: &mut TestAppContext) {
    let mut page = shown(cx, admin());
    let helper = page.helper;
    page.open(Open::Role(helper));
    page.update(|p, cx| {
        p.flip(Switch::MovePeople, cx);
        p.pick_icon(RoleIcon::Bell, cx);
        let sent = p.drafts[&helper].clone();
        // On its way: one taken back, one more, and another name.
        p.flip(Switch::MovePeople, cx);
        p.flip(Switch::DeleteMessages, cx);
        p.saved(helper, &sent);
        cx.notify();
    });
    page.page.read_with(page.cx, |p, _| {
        let role = p.open_role().unwrap();
        let saved = role_rules::turns_on(role);
        assert!(saved.has(Switch::MovePeople) && !saved.has(Switch::DeleteMessages));
        assert_eq!(role.icon, RoleIcon::Bell);
        let left = &p.drafts[&helper];
        assert_eq!(left.count(), 2);
        let wanted = left.over(role).switches;
        assert!(!wanted.has(Switch::MovePeople) && wanted.has(Switch::DeleteMessages));
    });
    let said = labels(&page.tree(), "Status");
    assert!(said[0].starts_with("Saved, but for"), "{said:?}");

    page.update(|p, cx| {
        let sent = p.drafts[&helper].clone();
        p.saved(helper, &sent);
        cx.notify();
    });
    let said = labels(&page.tree(), "Status");
    assert_eq!(said[0], "Saved. It counts from now on.");
    assert!(page.page.read_with(page.cx, |p, _| p.drafts.is_empty()));
}

/// The list comes again with what someone else did, and yours is on top of it.
#[gpui::test]
fn what_someone_else_saved_shows_under_what_you_changed(cx: &mut TestAppContext) {
    let mut page = shown(cx, admin());
    let helper = page.helper;
    page.open(Open::Role(helper));
    page.update(|p, cx| {
        p.flip(Switch::TimeOut, cx);
        let (mut roles, people) = (p.roles().to_vec(), p.people().to_vec());
        let role = roles.iter_mut().find(|r| r.id == helper).unwrap();
        role.switches = Some(vec![Switch::TimeOut, Switch::MovePeople]);
        (role.name, role.version) = ("Host".into(), 5);
        p.arrived(roles, people, cx);
        cx.notify();
    });
    page.page.read_with(page.cx, |p, cx| {
        let role = p.open_role().unwrap();
        let sent = p.drafts[&helper].request(role);
        assert_eq!(sent.from, Some(5));
        assert_eq!(sent.switches, Some(vec![Switch::MovePeople]));
        assert_eq!(p.name.read(cx).text(), "Host");
    });
}

#[gpui::test]
fn a_role_someone_gave_you_says_why_it_takes_no_more(cx: &mut TestAppContext) {
    let has = [Switch::ManageRoles, Switch::TimeOut, Switch::HandleReports];
    let has = Switches::of(&has).and(Switches::of(&[Switch::MovePeople]));
    let mut page = shown(cx, Standing::said(Role::Member, Level::Staff, has));
    let helper = page.helper;
    page.update(|p, cx| {
        let mut you = a_member("You", Role::Member, &[helper]);
        you.user.id = p.me;
        let roles = p.roles().to_vec();
        p.arrived(roles, vec![you], cx);
    });
    page.open(Open::Role(helper));
    page.update(|p, cx| {
        p.unfolded = Category::ALL.into_iter().map(Category::title).collect();
        cx.notify();
    });
    let tree = page.tree();
    assert!(turns(&tree, "Time people out"), "off again");
    assert!(!turns(&tree, "Move people between rooms"));
    let why = page.page.read_with(page.cx, |p, _| {
        let role = p.open_role().unwrap();
        let may = role_rules::may_change((p.me, p.standing), role, p.people());
        p.why_not(role, may)
    });
    assert!(why.is_some_and(|w| w.starts_with("Someone else gave you this role")));

    page.update(|p, cx| {
        let mut people = p.people().to_vec();
        people[0].given_by_you = vec![helper];
        let roles = p.roles().to_vec();
        p.arrived(roles, people, cx);
        cx.notify();
    });
    let tree = page.tree();
    assert!(turns(&tree, "Move people between rooms"), "your own giving");
}

#[gpui::test]
fn a_helper_takes_back_what_they_gave_after_coming_back(cx: &mut TestAppContext) {
    let has = Switches::of(&[Switch::ManageRoles, Switch::TimeOut, Switch::HandleReports]);
    let mut page = shown(cx, Standing::said(Role::Member, Level::Staff, has));
    let helper = page.helper;
    page.update(|p, cx| {
        let (roles, mut people) = (p.roles().to_vec(), p.people().to_vec());
        let kim = people.iter_mut().find(|m| m.user.username == "kim");
        kim.unwrap().given_by_you = vec![helper];
        p.arrived(roles, people, cx);
    });
    let buttons = labels(&page.open(Open::Role(helper)), "Button");
    assert!(buttons.iter().any(|b| b == "Take Helper from Kim"));
    assert!(!buttons.iter().any(|b| b == "Take Helper from Per"));
}

#[gpui::test]
fn a_role_that_still_does_the_same_can_be_taken_too(cx: &mut TestAppContext) {
    let mut page = shown(cx, admin());
    let helper = page.helper;
    page.open(Open::Role(helper));
    page.update(|p, cx| {
        let kim = p.people().iter().find(|m| m.user.username == "kim");
        let still = StillRoleDto {
            id: helper,
            name: "Helper".into(),
            switches: vec![Switch::TimeOut, Switch::HandleReports],
        };
        p.still = Some((kim.unwrap().user.id, vec![still]));
        cx.notify();
    });
    let tree = page.tree();
    let said = labels(&tree, "Status");
    let line = "Kim can still time people out and handle reports, through Helper.";
    assert!(said.iter().any(|s| s == line), "{said:?}");
    let buttons = labels(&tree, "Button");
    assert!(buttons.iter().any(|b| b == "Take Helper from Kim too"));
}

/// The page with its save bar under it, as Settings shows them.
struct WithBar(Entity<RolesPage>);

impl gpui::Render for WithBar {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::ParentElement as _;
        let bar = self.0.update(cx, |page, cx| page.save_bar(cx));
        gpui::div().child(self.0.clone()).children(bar)
    }
}

#[gpui::test]
fn the_keys_stay_on_the_page_when_the_save_bar_goes(cx: &mut TestAppContext) {
    let page = shown(cx, admin());
    let (entity, helper) = (page.page.clone(), page.helper);
    let (_rt, _dir) = (page._rt, page._dir);
    let cx = page.cx;
    entity.update(cx, |p, cx| {
        p.open_a_role(Open::Role(helper), cx);
        p.flip(Switch::MovePeople, cx);
        // Folded, so that the bar is in the window.
        p.unfolded.clear();
    });
    cx.update(|window, cx| {
        let page = entity.clone();
        window.replace_root(cx, |_, _| WithBar(page));
    });
    cx.run_until_parked();
    cx.simulate_resize(gpui::size(gpui::px(900.0), gpui::px(2400.0)));
    cx.run_until_parked();
    let undo = cx.debug_bounds("role-undo").expect("the bar is there");
    // As when it's pressed from the keyboard: the button itself has the keys.
    cx.update(|window, cx| window.blur(cx));
    cx.simulate_click(undo.center(), gpui::Modifiers::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds("role-undo").is_none(), "gone");
    let keys = cx.update(|window, cx| entity.read(cx).focus.is_focused(window));
    assert!(keys);
}

#[gpui::test]
fn a_role_is_tried_out_as_its_on_the_page_with_what_everyone_may(cx: &mut TestAppContext) {
    let mut page = shown(cx, admin());
    let helper = page.helper;
    page.update(|p, cx| {
        let (mut roles, people) = (p.roles().to_vec(), p.people().to_vec());
        let everyone = roles
            .iter_mut()
            .find(|r| r.built_in == Some(BuiltInRole::Everyone));
        everyone.unwrap().switches = Some(vec![Switch::InvitePeople]);
        p.arrived(roles, people, cx);
        p.open_a_role(Open::Role(helper), cx);
        p.flip(Switch::HandleReports, cx);
    });
    let trial = |page: &mut Shown<'_>| {
        page.page
            .read_with(page.cx, |p, _| p.trial(p.open_role().unwrap()))
    };
    let of = trial(&mut page);
    let has = Switches::of(&[Switch::TimeOut, Switch::InvitePeople]);
    let expected = Standing::said(Role::Member, Level::Staff, has);
    assert_eq!((of.standing, of.who.as_str()), (expected, "a Helper"));
    page.built_in(BuiltInRole::Everyone);
    let of = trial(&mut page);
    assert_eq!(
        (of.standing.level(), of.who.as_str()),
        (Level::Member, "a member")
    );
    page.built_in(BuiltInRole::Admin);
    let of = trial(&mut page);
    assert_eq!(of.standing, Standing::built_in(Role::Admin));
}

impl Shown<'_> {
    /// Press `keys` and say what has them after, by its label.
    fn press(&mut self, keys: &str) -> Option<Open> {
        self.cx.simulate_keystrokes(keys);
        self.cx.run_until_parked();
        let page = self.page.clone();
        self.cx.update(|window, cx| {
            let page = page.read(cx);
            let rows = page.roles().iter().map(|r| Open::Role(r.id));
            let mut rows = rows.chain([Open::Owner]);
            rows.find(|open| page.row(*open).is_some_and(|row| row.is_focused(window)))
        })
    }

    fn is_open(&mut self) -> Option<Open> {
        self.page.read_with(self.cx, |p, _| p.open)
    }
}

#[gpui::test]
fn the_arrows_go_through_the_roles_and_into_one_and_back(cx: &mut TestAppContext) {
    cx.update(super::keys::bind_keys);
    let mut page = shown(cx, admin());
    let helper = Open::Role(page.helper);
    let entity = page.page.clone();
    (page.cx).update(|window, cx| window.focus(&entity.read(cx).focus.clone(), cx));
    assert_eq!(page.press("down"), Some(helper), "your own come first");
    assert_eq!(page.press("up"), Some(helper), "and it stops there");
    assert_eq!(page.press("down"), Some(Open::Owner));
    assert_eq!(page.press("right"), None);
    assert_eq!(page.is_open(), Some(Open::Owner));
    assert_eq!(page.press("left"), Some(Open::Owner), "back where it was");
    assert_eq!(page.is_open(), None);
    let last = page.press("down down down down down");
    assert!(last.is_some_and(|open| open != Open::Owner));
    // In a role the arrows are its fields' own.
    page.press("up up up up up right");
    assert_eq!(page.is_open(), Some(helper));
    (page.cx).update(|window, cx| {
        let name = gpui::Focusable::focus_handle(entity.read(cx).name.read(cx), cx);
        window.focus(&name, cx);
    });
    page.press("left");
    assert_eq!(page.is_open(), Some(helper));
    assert_eq!(page.press("down"), None, "no row takes the keys");
}

#[gpui::test]
fn a_role_that_makes_people_staff_says_so_beside_its_name(cx: &mut TestAppContext) {
    let mut page = shown(cx, admin());
    let helper = page.helper;
    let says = |tree: A11yTree| tree.has("Label", "Makes people staff");
    assert!(says(page.open(Open::Role(helper))));
    assert!(!says(page.built_in(BuiltInRole::Everyone)));
    page.open(Open::Role(helper));
    page.update(|p, cx| {
        p.flip(Switch::TimeOut, cx);
        p.flip(Switch::HandleReports, cx);
    });
    assert!(!says(page.tree()), "nothing on that does");
}

#[gpui::test]
fn a_new_roles_name_has_the_keys_to_type_over(cx: &mut TestAppContext) {
    let mut page = shown(cx, admin());
    let helper = page.helper;
    page.update(|p, cx| {
        p.open_a_role(Open::Role(helper), cx);
        p.keys_to = Some(super::keys::Keys::Name);
    });
    page.cx.simulate_input("Host");
    page.cx.run_until_parked();
    let draft = page
        .page
        .read_with(page.cx, |p, _| p.draft_of(p.open_role().unwrap()).name);
    assert_eq!(draft, "Host");
}

/// For the tests of Settings: a role on `page` with something to save.
pub(in crate::settings) fn change_a_role(page: &mut RolesPage, cx: &mut gpui::Context<RolesPage>) {
    let role = a_role("Helper", &[Switch::TimeOut]);
    let id = role.id;
    page.arrived(vec![role], Vec::new(), cx);
    page.open_a_role(Open::Role(id), cx);
    page.flip(Switch::MovePeople, cx);
}

pub(in crate::settings) fn is_saving(page: &RolesPage) -> bool {
    page.busy
}

/// Roles as the tests above have them are what the server sends to staff.
#[test]
fn a_role_without_its_switches_turns_nothing_on() {
    let role = RoleDto {
        switches: None,
        ..a_role("Group", &[])
    };
    assert!(role_rules::turns_on(&role).is_empty());
}
