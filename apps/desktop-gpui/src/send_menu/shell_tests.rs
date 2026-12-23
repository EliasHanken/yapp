//! The Send ▾ menu in the shell: its pages, and the ways back from them.

use gpui::TestAppContext;
use time::macros::datetime;
use yapp_domain::{ClientMessageId, Role};

use super::*;
use crate::a11y_tree;
use crate::shell_fixture::{Opened, open, workspace};

/// #general with a draft, and two messages waiting to be sent in it.
fn waiting(cx: &mut TestAppContext) -> Opened<'_> {
    let home = workspace("Home", Role::Member, &["general"]);
    let channel = home.channels[0].id;
    let mut o = open(cx, vec![home], vec![]);
    let list = ["standup", "lunch"].map(|body| ScheduledMessageDto {
        id: ScheduledMessageId::new(),
        channel_id: channel,
        client_message_id: ClientMessageId::new(),
        body: body.into(),
        reply_to: None,
        thread_root: None,
        silent: false,
        send_at: datetime!(2999-12-17 8:00 UTC),
        failed: None,
    });
    o.shell(|s, window, cx| {
        s.client.pretend_scheduled(list.into());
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

fn page(o: &mut Opened<'_>) -> Option<SendPage> {
    o.shell(|s, _, _| s.send_menu.is_open().then_some(s.send_page))
}

#[gpui::test]
fn each_page_leads_back_to_the_one_it_was_opened_from(cx: &mut TestAppContext) {
    let mut o = waiting(cx);
    open_on(&mut o, SendPage::Main);
    assert_eq!(
        rows(&mut o).0,
        ["Send silently", "Send later…", "Scheduled (2)"]
    );
    o.cx.simulate_keystrokes("down down right");
    assert_eq!(page(&mut o), Some(SendPage::Later));
    assert_eq!(rows(&mut o).0[0], "Back");
    o.cx.simulate_keystrokes("left");
    assert_eq!(rows(&mut o).1.as_deref(), Some("Send later…"));

    o.cx.simulate_keystrokes("down enter down down enter");
    assert!(matches!(page(&mut o), Some(SendPage::One(_))));
    assert_eq!(rows(&mut o).0, ["Back", "Change…", "Cancel sending"]);
    o.cx.simulate_keystrokes("escape");
    assert_eq!(page(&mut o), Some(SendPage::Scheduled));
    let (listed, on) = rows(&mut o);
    assert_eq!(on.as_ref(), Some(&listed[2]), "the second of them");
    o.cx.simulate_keystrokes("escape escape");
    assert_eq!(page(&mut o), None);
}

#[gpui::test]
fn a_page_opened_by_itself_has_nowhere_to_go_back_to(cx: &mut TestAppContext) {
    let mut o = waiting(cx);
    // Not even once it was left on a page inside.
    open_on(&mut o, SendPage::Main);
    o.cx.simulate_keystrokes("down down right");
    open_on(&mut o, SendPage::Later);
    assert_eq!(page(&mut o), None, "pressed again, its button closes it");
    for by_itself in [SendPage::Later, SendPage::Scheduled] {
        open_on(&mut o, by_itself);
        let (rows, _) = rows(&mut o);
        assert!(
            !rows.is_empty() && !rows.contains(&"Back".into()),
            "{rows:?}"
        );
        o.cx.simulate_keystrokes("escape");
        assert_eq!(page(&mut o), None);
    }
}

#[gpui::test]
fn after_cancelling_one_the_keys_are_on_its_place_in_the_list(cx: &mut TestAppContext) {
    let mut o = waiting(cx);
    open_on(&mut o, SendPage::Scheduled);
    let (listed, _) = rows(&mut o);
    o.cx.simulate_keystrokes("down enter end enter");
    assert_eq!(page(&mut o), Some(SendPage::Scheduled));
    assert_eq!(rows(&mut o).1.as_ref(), Some(&listed[0]));
}
