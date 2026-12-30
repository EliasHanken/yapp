//! A group conversation's menu inside the shell: how it opens, and what it does.

use gpui::{Modifiers, MouseButton, TestAppContext};
use yapp_domain::{ChannelId, Role};
use yapp_protocol::http::{DirectDto, UserDto};

use crate::a11y_tree::tree;
use crate::shell_fixture::{Opened, message, open, person, workspace};

const GROUP: &str = "Mira, Tom";

/// Connected, with a group of Mira and Tom that has `unread` messages, and a conversation
/// with Mira alone.
fn with_a_group(cx: &mut TestAppContext, unread: i64) -> (Opened<'_>, ChannelId) {
    let dto = workspace("Home", Role::Member, &["general"]);
    let mut o = open(cx, vec![dto.clone()], Vec::new());
    let me = o.shell(|s, _, _| s.client.user());
    let (mira, tom) = (person("Mira"), person("Tom"));
    let conversation = |id: ChannelId, members: &[&UserDto], latest: i64| -> DirectDto {
        serde_json::from_value(serde_json::json!({
            "id": id, "members": members, "latest_seq": latest,
        }))
        .expect("a conversation")
    };
    let group = ChannelId::new();
    let directs = vec![
        conversation(group, &[&me, &mira, &tom], unread),
        conversation(ChannelId::new(), &[&me, &mira], 0),
    ];
    let said = (1..=unread).map(|n| message(group, n, &mira, "hello"));
    let said = said.collect();
    let kept = async {
        o.cache.upsert_directory(vec![dto], directs).await?;
        o.cache.apply_messages(said).await
    };
    o.rt.block_on(kept).expect("kept");
    o.shell(|s, _, cx| {
        s.client.pretend_online();
        s.reload_workspaces();
        cx.notify();
    });
    // Where your conversations are.
    o.shell(|s, window, cx| s.open_your_place(window, cx));
    (o, group)
}

fn right_click(o: &mut Opened<'_>, row: &'static str) {
    let row = o.cx.debug_bounds(row).expect("the row was drawn");
    (o.cx).simulate_mouse_down(row.center(), MouseButton::Right, Modifiers::none());
    (o.cx).simulate_mouse_up(row.center(), MouseButton::Right, Modifiers::none());
    o.cx.run_until_parked();
}

/// The rows of the menu called `name`, if it's open.
fn rows(o: &mut Opened<'_>, name: &str) -> Option<Vec<String>> {
    let tree = tree(o.cx);
    if !tree.has("Menu", name) {
        return None;
    }
    let menu = (tree.with_role("Menu").into_iter()).find(|n| n.label.as_deref() == Some(name))?;
    let items = tree.children_of(menu).into_iter();
    Some(items.filter_map(|n| n.label.clone()).collect())
}

fn toast(o: &mut Opened<'_>) -> Option<String> {
    o.shell(|s, _, _| s.toasts.showing().map(|(text, _)| text.to_string()))
}

#[gpui::test]
fn a_right_click_on_a_group_opens_its_menu(cx: &mut TestAppContext) {
    let (mut o, _) = with_a_group(cx, 2);
    right_click(&mut o, "row-Mira, Tom");
    assert_eq!(
        rows(&mut o, GROUP).expect("a menu"),
        ["Pin conversation", "Mark as read", "Mute"]
    );
}

#[gpui::test]
fn the_keyboard_opens_a_groups_menu_and_escape_gives_the_keys_back(cx: &mut TestAppContext) {
    let (mut o, _) = with_a_group(cx, 0);
    let row = "Conversation with Mira, Tom, open";
    o.tab_to(row);
    o.cx.simulate_keystrokes("shift-f10");
    assert_eq!(
        rows(&mut o, GROUP).expect("a menu"),
        ["Pin conversation", "Mute"]
    );
    o.cx.simulate_keystrokes("escape");
    assert_eq!(rows(&mut o, GROUP), None);
    let tree = tree(o.cx);
    let focused = tree
        .nodes
        .iter()
        .find(|n| Some(&n.key) == tree.focus.as_ref());
    assert_eq!(focused.and_then(|n| n.label.as_deref()), Some(row));
}

#[gpui::test]
fn mark_as_read_clears_what_is_unread_without_opening_the_group(cx: &mut TestAppContext) {
    let (mut o, group) = with_a_group(cx, 2);
    assert_eq!(o.shell(|s, _, _| s.client.unread(group).unwrap()), 2);
    // Without friends or For you your place opens one of them: this time Mira's.
    o.shell(|s, _, cx| {
        let other = s.directs.iter().find(|d| d.id != group).expect("Mira").id;
        s.select_channel(other, cx);
    });
    right_click(&mut o, "row-Mira, Tom");
    o.cx.simulate_keystrokes("home down enter");
    assert!(o.until(|s| s.directs.iter().any(|d| d.id == group && d.unread == 0)));
    assert_ne!(o.shell(|s, _, _| s.channel), Some(group));
    assert_eq!(rows(&mut o, GROUP), None, "the menu closed");
}

#[gpui::test]
fn mute_mutes_the_group_and_says_so(cx: &mut TestAppContext) {
    let (mut o, _) = with_a_group(cx, 0);
    right_click(&mut o, "row-Mira, Tom");
    o.cx.simulate_keystrokes("home down enter");
    assert_eq!(toast(&mut o).as_deref(), Some("Muted Mira, Tom"));
}

#[gpui::test]
fn a_conversation_of_two_keeps_the_other_persons_menu(cx: &mut TestAppContext) {
    let (mut o, _) = with_a_group(cx, 0);
    right_click(&mut o, "row-Mira");
    let rows = rows(&mut o, "Mira").expect("Mira's menu");
    assert_eq!(rows[..2], ["Pin conversation", "Message"]);
}

#[gpui::test]
fn the_menu_closes_when_its_group_goes(cx: &mut TestAppContext) {
    let (mut o, group) = with_a_group(cx, 0);
    right_click(&mut o, "row-Mira, Tom");
    assert!(rows(&mut o, GROUP).is_some());
    o.shell(|s, _, cx| {
        s.directs.retain(|d| d.id != group);
        cx.notify();
    });
    assert!(o.shell(|s, _, _| s.channel_menu.target().is_none()));
}
