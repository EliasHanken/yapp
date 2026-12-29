//! The Send ▾ menu in the shell: its submenus, and the ways back from them.

use gpui::{Focusable as _, MouseButton, NavigationDirection, TestAppContext};
use time::macros::datetime;
use yapp_domain::{ClientMessageId, Role};

use super::*;
use crate::a11y_tree;
use crate::shell_fixture::{Opened, open, workspace};

/// #general with a draft, and two messages waiting to be sent in it.
fn waiting(cx: &mut TestAppContext) -> Opened<'_> {
    waiting_to_send(&["standup", "lunch"], cx)
}

/// #general with a draft, and `bodies` waiting to be sent in it; #design beside it.
fn waiting_to_send<'a>(bodies: &[&str], cx: &'a mut TestAppContext) -> Opened<'a> {
    let home = workspace("Home", Role::Member, &["general", "design"]);
    let channel = home.channels[0].id;
    let mut o = open(cx, vec![home], vec![]);
    let list = bodies.iter().map(|body| ScheduledMessageDto {
        id: ScheduledMessageId::new(),
        channel_id: channel,
        client_message_id: ClientMessageId::new(),
        body: (*body).into(),
        reply_to: None,
        thread_root: None,
        silent: false,
        send_at: datetime!(2999-12-17 8:00 UTC),
        failed: None,
    });
    let list = list.collect();
    o.shell(|s, window, cx| {
        s.client.pretend_scheduled(list);
        s.focus_composer(window, cx);
    });
    o.cx.simulate_input("half a thought");
    o
}

fn open_on(o: &mut Opened<'_>, page: SendPage) {
    o.shell(|s, window, cx| s.toggle_send_menu(page, None, window, cx));
}

/// The menu's rows, and the one the keys are on; nothing while it's closed.
fn rows(o: &mut Opened<'_>) -> (Vec<String>, Option<String>) {
    let tree = a11y_tree::tree(o.cx);
    let on = tree.active.clone();
    let on = on.and_then(|key| tree.nodes.iter().find(|n| n.key == key)?.label.clone());
    let rows = tree.with_role("MenuItem").into_iter();
    (rows.filter_map(|n| n.label.clone()).collect(), on)
}

/// The menus on screen, by name.
fn menus(o: &mut Opened<'_>) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let mut names: Vec<_> = (tree.with_role("Menu").iter())
        .filter_map(|menu| menu.label.clone())
        .collect();
    names.sort();
    names
}

/// The items of the menu called `menu`.
fn items_in(o: &mut Opened<'_>, menu: &str) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let items = tree.children_of(tree.labelled(menu)).into_iter();
    let items = items.filter(|n| n.role == "MenuItem");
    items.filter_map(|item| item.label.clone()).collect()
}

const FIRST: &str = "Send options";
const LIST: &str = "Scheduled messages";

#[gpui::test]
fn each_submenu_leads_back_to_the_item_it_was_opened_from(cx: &mut TestAppContext) {
    let mut o = waiting(cx);
    open_on(&mut o, SendPage::Main);
    let first = ["Send silently", "Send later…", "Scheduled (2)"];
    assert_eq!(items_in(&mut o, FIRST), first);
    o.cx.simulate_keystrokes("down down right");
    assert_eq!(menus(&mut o), ["Send later", FIRST]);
    o.cx.simulate_keystrokes("left");
    assert_eq!(rows(&mut o).1.as_deref(), Some("Send later…"));

    o.cx.simulate_keystrokes("down enter down enter");
    let one = menus(&mut o)
        .into_iter()
        .find(|name| name.starts_with("lunch"));
    let one = one.expect("the second of them");
    assert_eq!(items_in(&mut o, &one), ["Change…", "Cancel sending"]);
    o.cx.simulate_keystrokes("escape");
    assert_eq!(menus(&mut o), [LIST, FIRST]);
    let listed = items_in(&mut o, LIST);
    assert_eq!(rows(&mut o).1.as_ref(), Some(&listed[1]));
    o.cx.simulate_keystrokes("escape escape");
    assert!(menus(&mut o).is_empty());
}

/// Each menu of it, with the keys: ↓ comes by every row, and what's chosen is what's lit.
#[gpui::test]
fn every_menu_can_be_walked(cx: &mut TestAppContext) {
    let mut o = waiting(cx);
    let one = o.shell(|s, _, _| s.client.scheduled()[0].id);
    for show in [
        SendPage::Main,
        SendPage::Later,
        SendPage::Scheduled,
        SendPage::One(one),
    ] {
        open_on(&mut o, show);
        let (mut listed, _) = rows(&mut o);
        let mut came_by = Vec::new();
        for _ in 0..listed.len() {
            o.cx.simulate_keystrokes("down");
            came_by.extend(rows(&mut o).1);
        }
        listed.sort();
        came_by.sort();
        assert_eq!(came_by, listed, "{show:?}");
        assert!(!listed.is_empty());
        o.cx.simulate_keystrokes("escape");
        assert!(menus(&mut o).is_empty());
    }
}

#[gpui::test]
fn one_opened_by_itself_has_nowhere_to_go_back_to(cx: &mut TestAppContext) {
    let mut o = waiting(cx);
    // Not even once it was left with a submenu open.
    open_on(&mut o, SendPage::Main);
    o.cx.simulate_keystrokes("down down right");
    open_on(&mut o, SendPage::Later);
    assert_eq!(menus(&mut o), ["Send later"]);
    open_on(&mut o, SendPage::Later);
    assert!(
        menus(&mut o).is_empty(),
        "pressed again, its button closes it"
    );
    for by_itself in [SendPage::Later, SendPage::Scheduled] {
        open_on(&mut o, by_itself);
        assert_eq!(menus(&mut o).len(), 1);
        o.cx.simulate_keystrokes("escape");
        assert!(menus(&mut o).is_empty());
    }
}

#[gpui::test]
fn after_cancelling_one_the_keys_are_on_its_place_in_the_list(cx: &mut TestAppContext) {
    let mut o = waiting(cx);
    open_on(&mut o, SendPage::Scheduled);
    let (listed, _) = rows(&mut o);
    o.cx.simulate_keystrokes("down enter end enter");
    assert_eq!(menus(&mut o), [LIST]);
    assert_eq!(rows(&mut o).1.as_ref(), Some(&listed[0]));
}

/// The first of them has been sent.
fn sent_the_first(o: &mut Opened<'_>) {
    o.shell(|s, _, _| {
        let left = s.client.scheduled().split_off(1);
        s.client.pretend_scheduled(left);
    });
    o.run_jobs();
}

#[gpui::test]
fn a_message_sent_meanwhile_never_puts_you_on_another(cx: &mut TestAppContext) {
    let mut o = waiting_to_send(&["standup", "lunch", "dinner"], cx);
    let lunch = o.shell(|s, _, _| s.client.scheduled()[1].id);
    let about = |o: &mut Opened<'_>| {
        let mut names = menus(o).into_iter();
        names
            .find(|name| name != LIST)
            .map(|name| name[..5].to_owned())
    };
    open_on(&mut o, SendPage::Scheduled);
    o.cx.simulate_keystrokes("down down");
    sent_the_first(&mut o);
    o.cx.simulate_keystrokes("enter");
    assert_eq!(about(&mut o).as_deref(), Some("lunch"));
    // Now that one goes out: nothing is open about another.
    sent_the_first(&mut o);
    assert_eq!(menus(&mut o), [LIST]);
    o.shell(|s, window, cx| s.send_chose(SendAction::Cancel(lunch), window, cx));
    assert!(o.until(|s| s.toasts.showing().is_some()));
    let said = o.shell(|s, _, _| s.toasts.showing().map(|(text, _)| text.to_string()));
    assert_eq!(said.as_deref(), Some(SENT_ALREADY));
}

/// With Activity to go back to, but the menu open over it all.
#[gpui::test]
fn the_back_key_is_the_open_menus_first(cx: &mut TestAppContext) {
    let mut o = waiting(cx);
    let client = o.shell(|s, _, _| s.client.clone());
    let none = client.pretend_inbox(Some(Vec::new()));
    o.rt.block_on(none).expect("an empty list kept");
    let button = MouseButton::Navigate(NavigationDirection::Back);
    for mouse in [false, true] {
        o.shell(|s, window, cx| {
            let general = s.workspaces[0].channels[0].id;
            s.open_activity(window, cx);
            s.keeping_activity(cx, |s, cx| s.select_channel(general, cx));
        });
        open_on(&mut o, SendPage::Main);
        o.cx.simulate_keystrokes("down down right");
        let back = |o: &mut Opened<'_>| match mouse {
            true => {
                let away = point(px(400.0), px(200.0));
                (o.cx).simulate_mouse_down(away, button, Default::default());
            }
            false => o.cx.simulate_keystrokes("cmd-["),
        };
        back(&mut o);
        assert_eq!(menus(&mut o), [FIRST], "mouse: {mouse}");
        back(&mut o);
        assert!(menus(&mut o).is_empty());
        assert!(o.shell(|s, _, _| !s.activity_open()), "mouse: {mouse}");
        back(&mut o);
        assert!(o.shell(|s, _, _| s.activity_open()));
    }
}

#[gpui::test]
fn going_somewhere_else_closes_the_menus(cx: &mut TestAppContext) {
    let mut o = waiting(cx);
    let client = o.shell(|s, _, _| s.client.clone());
    let none = client.pretend_inbox(Some(Vec::new()));
    o.rt.block_on(none).expect("an empty list kept");
    let went: [fn(&mut Shell, &mut Window, &mut Context<Shell>); 3] = [
        |s, _, cx| s.select_channel(s.workspaces[0].channels[1].id, cx),
        |s, window, cx| s.open_activity(window, cx),
        |s, window, cx| s.open_requests(window, cx),
    ];
    for go in went {
        let general = o.shell(|s, _, cx| {
            let general = s.workspaces[0].channels[0].id;
            s.select_channel(general, cx);
            general
        });
        open_on(&mut o, SendPage::Main);
        o.shell(go);
        assert!(menus(&mut o).is_empty());
        o.shell(|s, _, cx| s.select_channel(general, cx));
        o.shell(|s, window, cx| {
            s.channel_keyed(
                general,
                crate::channel_menu::opening::Place::Sidebar,
                window,
                cx,
            )
        });
        assert!(o.shell(|s, _, _| s.channel_menu.target().is_some()));
        o.shell(go);
        assert!(o.shell(|s, _, _| s.channel_menu.target().is_none()));
    }
    // From channel to channel, you go on writing.
    let general = o.shell(|s, _, _| s.workspaces[0].channels[0].id);
    o.shell(|s, _, cx| s.select_channel(general, cx));
    open_on(&mut o, SendPage::Main);
    o.shell(went[0]);
    let writing = o.shell(|s, window, cx| {
        let composer = s.composer(crate::composer::ComposeTarget::Channel);
        let input = &composer.expect("a message box").input;
        input.focus_handle(cx).is_focused(window)
    });
    assert!(writing);
}
