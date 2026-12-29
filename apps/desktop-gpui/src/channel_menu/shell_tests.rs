//! A channel's menu inside the shell: who finds Edit channel there, and what it opens.

use gpui::TestAppContext;
use yapp_domain::{ChannelId, ChannelKind, Role, Standing};

use crate::a11y_tree;
use crate::rooms::shell_tests::{Opened, channel, two_workspaces};

/// The app with a public text channel, #plans, open, where you are `role`; `moderation`
/// says whether its server has any.
fn in_plans(cx: &mut TestAppContext, role: Role, moderation: bool) -> (Opened<'_>, ChannelId) {
    let (o, list) = Opened::at(cx, |_| {
        two_workspaces(|ws| channel(ws, "plans", ChannelKind::Public))
    });
    let shell = o.shell.clone();
    (o.cx).update(|_, cx| {
        shell.update(cx, |s, cx| {
            s.client.pretend_server_has_moderation(moderation);
            s.workspaces[1].standing = Standing::before_roles(role);
            cx.notify();
        })
    });
    (o, list.workspaces[1].channels[1].id)
}

/// The rows of `channel`'s menu, opened with the Menu key.
fn rows(o: &mut Opened<'_>, channel: ChannelId) -> Vec<String> {
    let shell = o.shell.clone();
    (o.cx).update(|window, cx| {
        shell.update(cx, |s, cx| {
            s.channel_keyed(
                channel,
                crate::channel_menu::opening::Place::Sidebar,
                window,
                cx,
            )
        })
    });
    o.cx.run_until_parked();
    let tree = a11y_tree::tree(o.cx);
    let items = tree.nodes.iter().filter(|n| n.role == "MenuItem");
    items.filter_map(|n| n.label.clone()).collect()
}

#[gpui::test]
fn a_moderator_opens_the_slow_mode_from_the_menu(cx: &mut TestAppContext) {
    let (mut o, plans) = in_plans(cx, Role::Moderator, true);
    let rows = rows(&mut o, plans);
    assert_eq!(rows.last().map(String::as_str), Some("Edit channel"));
    o.cx.simulate_keystrokes("end enter");
    o.cx.run_until_parked();
    let tree = a11y_tree::tree(o.cx);
    assert_eq!(tree.one("Dialog").label.as_deref(), Some("Edit #plans"));
    assert!(o.says("Slow mode"));
    assert!(
        !o.says("What this channel is for"),
        "the name and the topic aren't theirs to change"
    );
}

#[gpui::test]
fn the_menu_has_no_edit_channel_where_it_would_open_nothing(cx: &mut TestAppContext) {
    for (role, moderation) in [(Role::Member, true), (Role::Moderator, false)] {
        let (mut o, plans) = in_plans(cx, role, moderation);
        let rows = rows(&mut o, plans);
        assert!(rows.iter().any(|r| r == "Notify about…"), "{rows:?}");
        assert!(
            !rows.iter().any(|r| r == "Edit channel"),
            "{role:?}: {rows:?}"
        );
    }
}
