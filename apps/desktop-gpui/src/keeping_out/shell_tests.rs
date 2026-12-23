//! Keeping people out inside the shell: who is offered it, the dialog's words and keys,
//! and what the person it happens to is told, wherever they were looking.

use gpui::TestAppContext;
use time::OffsetDateTime;
use yapp_domain::{ChannelId, ChannelKind, Level, Role, Switch, UserId};
use yapp_protocol::channel_bans::KeptOutDto;
use yapp_protocol::http::{ListWorkspacesResponse, UserDto};
use yapp_protocol::roles::StandingDto;

use super::*;
use crate::a11y_tree;
use crate::rooms::shell_tests::{Opened, channel, two_workspaces, without_the_last};

const TOLD: &str = "A moderator is keeping you out of #plans";

/// The last workspace's last channel, `plans`, is one you're kept out of now.
fn kept_out(
    list: &ListWorkspacesResponse,
    until: Option<OffsetDateTime>,
) -> ListWorkspacesResponse {
    let plans = list.workspaces[1].channels[1].id;
    let mut list = without_the_last(list.clone());
    list.workspaces[1].kept_out = vec![KeptOutDto {
        channel_id: plans,
        until,
    }];
    list
}

fn in_plans(cx: &mut TestAppContext) -> (Opened<'_>, ListWorkspacesResponse) {
    Opened::at(cx, |_| {
        two_workspaces(|ws| channel(ws, "plans", ChannelKind::Public))
    })
}

#[gpui::test]
fn the_channel_youre_in_says_so_and_later_that_its_back(cx: &mut TestAppContext) {
    let (mut o, list) = in_plans(cx);
    o.cx.simulate_input("not yet sent");
    o.listed(&kept_out(&list, None));
    assert_eq!(o.channel(), None);
    assert!(o.says(TOLD) && o.says("until a moderator lets you back in"));
    assert!(o.says("not yet sent"), "to copy");
    assert!(!o.writing());

    o.listed(&list);
    assert!(!o.says(TOLD) && o.says("You can read #plans again"));
    assert_eq!(o.channel(), None, "opened when you choose it");
}

#[gpui::test]
fn one_you_werent_looking_at_gets_a_notice(cx: &mut TestAppContext) {
    let (mut o, list) = in_plans(cx);
    let lobby = list.workspaces[1].channels[0].id;
    let shell = o.shell.clone();
    (o.cx).update(|_, cx| shell.update(cx, |s, cx| s.select_channel(lobby, cx)));
    let soon = OffsetDateTime::now_utc() + time::Duration::days(1);
    o.listed(&kept_out(&list, Some(soon)));
    let said = o.toast();
    assert!(
        said.starts_with(TOLD) && said.contains(" until tomorrow "),
        "{said}"
    );
    assert_eq!(o.channel(), Some(lobby), "you stay where you are");
}

fn bob() -> UserDto {
    UserDto {
        id: UserId::new(),
        username: "bob".into(),
        display_name: "Bob".into(),
        avatar: None,
        bot: false,
    }
}

/// You're a `mine` in `plans`, where Bob is a member; the server has channel bans or not.
fn above_bob(
    o: &mut Opened<'_>,
    list: &ListWorkspacesResponse,
    mine: Role,
    server: bool,
) -> UserDto {
    let bob = bob();
    let mut list = list.clone();
    list.workspaces[1].role = mine;
    o.listed(&list);
    let (ws, shell) = (list.workspaces[1].id, o.shell.clone());
    let id = bob.id;
    (o.cx).update(|_, cx| {
        shell.update(cx, |s, _| {
            s.client.channel_bans_for_tests(server);
            s.member_roles.arrived_for_tests(ws, &[(id, Level::Member)]);
        })
    });
    bob
}

#[gpui::test]
fn its_offered_to_those_who_may_on_a_server_that_has_it(cx: &mut TestAppContext) {
    let (mut o, list) = in_plans(cx);
    let plans = list.workspaces[1].channels[1].id;
    let offered = |o: &mut Opened<'_>, mine, server| -> (Option<(ChannelId, String)>, bool) {
        let bob = above_bob(o, &list, mine, server);
        let shell = o.shell.clone();
        (o.cx).update(|_, cx| {
            let s = shell.read(cx);
            let keeps = s.keeps_out_of(bob.id, MenuPlace::Window);
            (keeps, s.sees_kept_out(plans))
        })
    };
    let there = Some((plans, "#plans".to_owned()));
    for role in [Role::Moderator, Role::Admin, Role::Owner] {
        assert_eq!(offered(&mut o, role, true), (there.clone(), true));
    }
    assert_eq!(offered(&mut o, Role::Member, true), (None, false));
    assert_eq!(offered(&mut o, Role::Owner, false), (None, false));
    let bob = above_bob(&mut o, &list, Role::Moderator, true);
    let shell = o.shell.clone();
    (o.cx).update(|_, cx| {
        let s = shell.read(cx);
        let me = s.client.user_id();
        assert_eq!(s.keeps_out_of(me, MenuPlace::Window), None);
        let stranger = UserId::new();
        assert_eq!(s.keeps_out_of(stranger, MenuPlace::Window), None);
        let from_a_conversation = MenuPlace::Conversation(plans);
        assert_eq!(s.keeps_out_of(bob.id, from_a_conversation), None);
    });
}

/// A role with only that switch: it's offered on those below you, whose level is asked for
/// as their menu opens, as it isn't for deleting messages here.
#[gpui::test]
fn a_role_that_keeps_people_out_offers_it_on_those_below(cx: &mut TestAppContext) {
    let (mut o, mut list) = in_plans(cx);
    let ws = list.workspaces[1].id;
    let plans = list.workspaces[1].channels[1].id;
    list.workspaces[1].standing = Some(StandingDto {
        level: Level::Staff,
        switches: vec![Switch::KeepOut],
        roles: Vec::new(),
    });
    let bob = above_bob(&mut o, &list, Role::Member, true).id;
    let shell = o.shell.clone();
    (o.cx).update(|_, cx| {
        shell.update(cx, |s, _| {
            let offered = |s: &Shell| s.keeps_out_of(bob, MenuPlace::Window).map(|(c, _)| c);
            assert_eq!(offered(s), Some(plans));
            assert_eq!(s.where_level_counts(bob), Some(ws));
            s.member_roles.arrived_for_tests(ws, &[(bob, Level::Staff)]);
            assert_eq!(offered(s), None, "level with you");
        })
    });
    list.workspaces[1].standing = Some(StandingDto {
        level: Level::Staff,
        switches: vec![Switch::TimeOut],
        roles: Vec::new(),
    });
    let bob = above_bob(&mut o, &list, Role::Member, true).id;
    let shell = o.shell.clone();
    (o.cx).update(|_, cx| {
        let s = shell.read(cx);
        assert_eq!(s.keeps_out_of(bob, MenuPlace::Window), None);
        assert!(!s.sees_kept_out(plans));
        assert_eq!(s.where_level_counts(bob), None, "nothing to ask for");
    });
}

#[gpui::test]
fn the_dialog_says_what_it_does_and_works_by_keyboard(cx: &mut TestAppContext) {
    let (mut o, list) = in_plans(cx);
    let plans = list.workspaces[1].channels[1].id;
    let bob = above_bob(&mut o, &list, Role::Moderator, true);
    let shell = o.shell.clone();
    (o.cx).update(|window, cx| {
        shell.update(cx, |s, cx| {
            s.ask_to_keep_out(bob, plans, "#plans".into(), window, cx)
        })
    });
    o.cx.run_until_parked();
    let tree = a11y_tree::tree(o.cx);
    let dialog = tree.one("Dialog").label.clone();
    assert_eq!(dialog.as_deref(), Some("Keep Bob out of #plans"));
    for (_, label) in FOR {
        tree.labelled(label);
    }
    for label in ["Cancel", "Keep them out", "Close (Esc)"] {
        assert_eq!(tree.labelled(label).role, "Button");
    }
    // The reason has the keyboard, and Escape there closes it.
    o.cx.simulate_input("spam");
    o.cx.simulate_keystrokes("escape");
    let open = (o.cx).update(|_, cx| shell.read(cx).has_modal());
    assert!(!open);
}
