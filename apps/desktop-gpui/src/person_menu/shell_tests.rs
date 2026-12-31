//! The person menu inside the shell: opened by keyboard from a message's author and from
//! the faces in a call, and what an author's menu lets a moderator do.

use gpui::TestAppContext;
use yapp_domain::{
    ChannelId, ChannelMedium, Level, Role, RoleId, Standing, Switch, Switches, UserId,
};
use yapp_protocol::http::{MemberDto, ThreadDto, UserDto, VoiceStateDto, WorkspaceDto};

use super::MenuPlace;
use crate::a11y_tree;
use crate::composer::ComposeTarget;
use crate::role_look::tests::a_member;
use crate::shell::{ModalKind, Shell};
use crate::shell_fixture::{Opened, message, open, person, seq, workspace};

const MODERATION: [&str; 3] = ["Time out…", "Remove from the workspace", "Ban"];

/// General in a workspace where you're `me`, with two messages Mira wrote together.
fn with_mira(cx: &mut TestAppContext, me: Role) -> (Opened<'_>, WorkspaceDto, UserDto) {
    let home = workspace("Home", me, &["general"]);
    let general = home.channels[0].id;
    let mira = person("Mira");
    let messages = vec![
        message(general, 1, &mira, "hello"),
        message(general, 2, &mira, "again"),
    ];
    let mut o = open(cx, vec![home.clone()], messages);
    o.shell(|s, _, cx| {
        s.left_at.details_open = false;
        cx.notify();
    });
    (o, home, mira)
}

/// Mira's role arrives.
fn mira_is(o: &mut Opened<'_>, home: &WorkspaceDto, mira: &UserDto, role: Role) {
    let member = MemberDto {
        user: mira.clone(),
        ..a_member("Mira", role, &[])
    };
    mira_stands(o, home, member);
}

/// How Mira stands arrives.
fn mira_stands(o: &mut Opened<'_>, home: &WorkspaceDto, mira: MemberDto) {
    o.shell(|s, _, cx| {
        (s.member_roles).one_arrived_for_tests(home.id, mira, Vec::new());
        cx.notify();
    });
}

/// Whose menu is open, by its name, and its items.
pub(crate) fn menu(o: &mut Opened<'_>) -> Option<(String, Vec<String>)> {
    let tree = a11y_tree::tree(o.cx);
    let name = tree.with_role("Menu").first()?.label.clone()?;
    let items = tree.with_role("MenuItem");
    Some((name, items.iter().filter_map(|i| i.label.clone()).collect()))
}

fn focused(o: &mut Opened<'_>) -> Option<String> {
    let tree = a11y_tree::tree(o.cx);
    let key = tree.focus.clone()?;
    (tree.nodes.iter().find(|n| n.key == key)).and_then(|n| n.label.clone())
}

/// Open the menu of the author of the newest message with the keyboard on it.
fn open_author_menu(o: &mut Opened<'_>) -> Vec<String> {
    o.shell(|s, window, cx| s.go_to_rows(ComposeTarget::Channel, window, cx));
    o.cx.simulate_keystrokes("a");
    menu(o).expect("the author's menu").1
}

pub(crate) fn choose(o: &mut Opened<'_>, label: &str) {
    let items = menu(o).expect("a menu").1;
    let ix = (items.iter().position(|i| i == label))
        .unwrap_or_else(|| panic!("{label} isn't in {items:?}"));
    o.cx.simulate_keystrokes("home");
    for _ in 0..ix {
        o.cx.simulate_keystrokes("down");
    }
    o.cx.simulate_keystrokes("enter");
    o.cx.run_until_parked();
}

/// Wait for a toast that starts with `start`.
fn says(o: &mut Opened<'_>, start: &str) -> bool {
    o.until(|s| (s.toasts.showing()).is_some_and(|(said, _)| said.starts_with(start)))
}

#[gpui::test]
fn the_menu_key_on_an_author_s_name_opens_their_menu(cx: &mut TestAppContext) {
    let (mut o, ..) = with_mira(cx, Role::Member);
    o.tab_to("Mira's profile");
    o.cx.simulate_keystrokes("shift-f10");
    let (name, items) = menu(&mut o).expect("a menu");
    assert_eq!(name, "Mira");
    assert!(items.iter().any(|i| i == "Mention"), "{items:?}");
    o.cx.simulate_keystrokes("escape");
    assert_eq!(menu(&mut o), None);
    assert_eq!(focused(&mut o).as_deref(), Some("Mira's profile"));
}

#[gpui::test]
fn a_on_a_message_opens_its_author_s_menu_where_no_name_is_drawn_too(cx: &mut TestAppContext) {
    let (mut o, ..) = with_mira(cx, Role::Member);
    o.shell(|s, window, cx| s.go_to_rows(ComposeTarget::Channel, window, cx));
    for row in ["the newest, under the first one's name", "the first"] {
        o.cx.simulate_keystrokes("a");
        let (name, _) = menu(&mut o).unwrap_or_else(|| panic!("a menu on {row}"));
        assert_eq!(name, "Mira", "{row}");
        o.cx.simulate_keystrokes("escape");
        assert_eq!(menu(&mut o), None);
        assert_eq!(focused(&mut o).as_deref(), Some("Messages"), "{row}");
        o.cx.simulate_keystrokes("up");
    }
}

#[gpui::test]
fn the_menu_key_on_a_message_opens_more_as_a_right_click_does(cx: &mut TestAppContext) {
    let (mut o, ..) = with_mira(cx, Role::Member);
    o.shell(|s, window, cx| s.go_to_rows(ComposeTarget::Channel, window, cx));
    o.cx.simulate_keystrokes("shift-f10");
    assert!(o.shell(|s, _, _| s.row_menu.target().is_some()));
}

#[gpui::test]
fn the_author_at_the_top_of_a_thread_has_the_menu_by_keyboard(cx: &mut TestAppContext) {
    let (mut o, ..) = with_mira(cx, Role::Member);
    o.shell(|s, window, cx| {
        let list = s.list.as_ref().expect("messages");
        let root = list.loaded_rows().next().cloned().expect("a message");
        s.open_thread(&root, window, cx);
        // Only the thread's own name for Mira is left to Tab to.
        s.list = None;
        cx.notify();
    });
    o.tab_to("Mira's profile");
    o.cx.simulate_keystrokes("shift-f10");
    assert_eq!(menu(&mut o).expect("a menu").0, "Mira");
}

pub(crate) fn seat(user_id: UserId, channel_id: ChannelId) -> VoiceStateDto {
    VoiceStateDto {
        user_id,
        channel_id,
        self_mute: false,
        self_deaf: false,
        sharing: None,
        camera: false,
        muted_by_staff: false,
        terminal: None,
        aside: None,
        second_share: None,
        asking: None,
    }
}

/// Looking at a voice room with Mira in it, where you're the owner.
fn beside_a_call(cx: &mut TestAppContext) -> Opened<'_> {
    let mut home = workspace("Home", Role::Owner, &["lounge"]);
    home.channels[0].medium = ChannelMedium::Voice;
    let lounge = home.channels[0].id;
    let mira = person("Mira");
    let said = message(lounge, 1, &mira, "hello");
    let mut o = open(cx, vec![home.clone()], vec![said]);
    mira_is(&mut o, &home, &mira, Role::Member);
    o.shell(|s, _, cx| {
        s.client
            .pretend_in_voice(lounge, vec![seat(mira.id, lounge)]);
        s.left_at.details_open = false;
        cx.notify();
    });
    o
}

/// Tab to Mira on the stage (the sidebar's row for her in the room comes before it).
fn tab_to_the_stage(o: &mut Opened<'_>) {
    o.tab_to("Mira");
    o.tab_to("Mira");
}

/// Whether the open menu hangs from a face on the stage.
fn on_the_stage(o: &mut Opened<'_>) -> bool {
    let place = o.shell(|s, _, _| s.person_menu.target().map(|t| t.place));
    matches!(place, Some(MenuPlace::Stage(_) | MenuPlace::SmallFace(_)))
}

#[gpui::test]
fn a_tile_in_a_call_opens_the_menu_by_keyboard(cx: &mut TestAppContext) {
    let mut o = beside_a_call(cx);
    tab_to_the_stage(&mut o);
    o.cx.simulate_keystrokes("shift-f10");
    let (name, items) = menu(&mut o).expect("a menu");
    assert_eq!(name, "Mira");
    assert!(on_the_stage(&mut o));
    // What you may do with someone in a call is about the call.
    assert!(!items.iter().any(|i| i == "Ban"), "{items:?}");
    o.cx.simulate_keystrokes("escape");
    o.press("enter");
    assert!(menu(&mut o).is_some(), "Enter opens it too");
}

#[gpui::test]
fn a_face_on_the_folded_stage_opens_the_menu_by_keyboard(cx: &mut TestAppContext) {
    let mut o = beside_a_call(cx);
    o.shell(|s, _, cx| {
        s.stage_folded = s.channel;
        cx.notify();
    });
    tab_to_the_stage(&mut o);
    o.cx.simulate_keystrokes("shift-f10");
    assert_eq!(menu(&mut o).expect("a menu").0, "Mira");
    assert!(on_the_stage(&mut o));
}

/// What a menu hangs from can go while it's open: then the menu goes, for good.
#[gpui::test]
fn the_menu_of_someone_who_leaves_the_call_closes(cx: &mut TestAppContext) {
    let mut o = beside_a_call(cx);
    tab_to_the_stage(&mut o);
    o.cx.simulate_keystrokes("shift-f10");
    assert!(on_the_stage(&mut o));
    let seats = o.shell(|s, _, cx| {
        let there = s.client.voice_in(s.channel.expect("the lounge"));
        s.client.pretend_voice(Vec::new());
        cx.notify();
        there
    });
    assert_eq!(menu(&mut o), None);
    o.shell(|s, _, cx| {
        s.client.pretend_voice(seats);
        cx.notify();
    });
    assert_eq!(menu(&mut o), None, "it isn't back when they are");
}

/// Mira's newest message is deleted, `replies` in its thread keeping its row.
fn her_newest_is_deleted(o: &mut Opened<'_>, home: &WorkspaceDto, mira: &UserDto, replies: u32) {
    let general = home.channels[0].id;
    let newest = |s: &mut Shell| s.list.as_mut().and_then(|l| l.row(1));
    let id = o.shell(|s, _, _| newest(s).and_then(|row| row.id));
    let id = id.expect("the message");
    let mut gone = message(general, 2, mira, "");
    (gone.id, gone.deleted, gone.rev) = (id, true, 1);
    gone.thread = (replies > 0).then(|| ThreadDto {
        root_id: id,
        channel_id: general,
        last_seq: seq(replies.into()),
        reply_count: replies,
        last_reply_at: gone.created_at,
        repliers: Vec::new(),
        rev: 1,
    });
    let cache = o.cache.clone();
    (o.rt.block_on(cache.apply_messages(vec![gone]))).expect("deleted");
    o.shell(|s, _, cx| {
        s.refresh_list();
        cx.notify();
    });
}

#[gpui::test]
fn the_author_menu_of_a_message_that_is_deleted_closes(cx: &mut TestAppContext) {
    for replies in [0, 2] {
        let (mut o, home, mira) = with_mira(cx, Role::Member);
        open_author_menu(&mut o);
        her_newest_is_deleted(&mut o, &home, &mira, replies);
        assert_eq!(menu(&mut o), None, "{replies} replies");
        assert!(o.shell(|s, _, _| s.person_menu.target().is_none()));
        assert_eq!(focused(&mut o).as_deref(), Some("Messages"));
    }
}

/// Out of sight it would still take what you type.
#[gpui::test]
fn the_author_menu_of_a_message_scrolled_out_of_sight_closes(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Member, &["general"]);
    let general = home.channels[0].id;
    let mira = person("Mira");
    let messages = (1..=200).map(|n| message(general, n, &mira, "hello"));
    let mut o = open(cx, vec![home], messages.collect());
    open_author_menu(&mut o);
    o.shell(|s, _, cx| {
        let list = s.list.as_ref().expect("the channel's");
        list.state.scroll_to(gpui::ListOffset::default());
        cx.notify();
    });
    o.cx.run_until_parked();
    assert!(o.shell(|s, _, _| s.person_menu.target().is_none()));
    assert_eq!(focused(&mut o).as_deref(), Some("Messages"));
}

/// With what it had open beside it, which isn't there again with the next one.
#[gpui::test]
fn a_menu_open_beside_it_goes_with_it(cx: &mut TestAppContext) {
    let mut home = workspace("Home", Role::Owner, &["general", "lounge"]);
    home.channels[1].medium = ChannelMedium::Voice;
    let [general, lounge] = [home.channels[0].id, home.channels[1].id];
    let mira = person("Mira");
    let messages = (1..=200).map(|n| message(general, n, &mira, "hello"));
    let mut o = open(cx, vec![home.clone()], messages.collect());
    mira_is(&mut o, &home, &mira, Role::Member);
    o.shell(|s, _, cx| {
        let owner = Standing::before_roles(Role::Owner);
        s.client.pretend_hosting(home.id, owner, false);
        s.client
            .pretend_in_voice(lounge, vec![seat(mira.id, lounge)]);
        cx.notify();
    });
    let menus = |o: &mut Opened<'_>| a11y_tree::tree(o.cx).with_role("Menu").len();
    open_author_menu(&mut o);
    choose(&mut o, "Mute for everyone");
    assert_eq!(menus(&mut o), 2);
    o.shell(|s, _, cx| {
        let list = s.list.as_ref().expect("the channel's");
        list.state.scroll_to(gpui::ListOffset::default());
        cx.notify();
    });
    o.cx.run_until_parked();
    assert_eq!(menus(&mut o), 0);
    assert!(o.shell(|s, _, _| s.person_menu.target().is_none()));
    assert_eq!(focused(&mut o).as_deref(), Some("Messages"));
    open_author_menu(&mut o);
    assert_eq!(menus(&mut o), 1);
}

#[gpui::test]
fn the_author_menu_of_a_thread_that_closes_does_too(cx: &mut TestAppContext) {
    let (mut o, ..) = with_mira(cx, Role::Member);
    let open_it = |o: &mut Opened<'_>| {
        o.shell(|s, window, cx| {
            let first = s.list.as_mut().and_then(|l| l.row(0));
            s.open_thread(&first.expect("a message"), window, cx);
        })
    };
    open_it(&mut o);
    o.shell(|s, window, cx| {
        let root = s.thread.as_ref().and_then(|t| t.root_row.clone());
        let author = root.expect("the root").author;
        s.author_keyed(author, MenuPlace::ThreadAuthor, window, cx);
    });
    assert!(menu(&mut o).is_some());
    o.shell(|s, _, cx| s.leave_thread(cx));
    assert_eq!(menu(&mut o), None);
    open_it(&mut o);
    assert_eq!(menu(&mut o), None, "nor with the next one");
}

#[gpui::test]
fn a_moderator_gets_what_they_may_do_from_an_author(cx: &mut TestAppContext) {
    let (mut o, home, mira) = with_mira(cx, Role::Moderator);
    o.shell(|s, _, _| s.client.pretend_server_has_moderation(true));
    mira_is(&mut o, &home, &mira, Role::Member);
    let items = open_author_menu(&mut o);
    assert!(items.ends_with(&MODERATION.map(String::from)), "{items:?}");
}

#[gpui::test]
fn an_author_s_menu_offers_no_moderation_you_may_not_do(cx: &mut TestAppContext) {
    for (me, theirs) in [
        (Role::Member, Some(Role::Member)),
        (Role::Moderator, Some(Role::Moderator)),
        (Role::Moderator, Some(Role::Admin)),
        (Role::Admin, Some(Role::Owner)),
        // Not known yet.
        (Role::Owner, None),
    ] {
        let (mut o, home, mira) = with_mira(cx, me);
        o.shell(|s, _, _| s.client.pretend_server_has_moderation(true));
        if let Some(theirs) = theirs {
            mira_is(&mut o, &home, &mira, theirs);
        }
        let items = open_author_menu(&mut o);
        for row in MODERATION.iter().chain(&["Make admin", "Make moderator"]) {
            assert!(
                !items.iter().any(|i| i == row),
                "{me:?} on {theirs:?}: {row}"
            );
        }
    }
}

/// A role of the workspace's own may turn on one thing alone, and makes who has it staff.
#[gpui::test]
fn roles_of_your_own_decide_what_an_author_s_menu_has(cx: &mut TestAppContext) {
    let (mut o, home, mira) = with_mira(cx, Role::Member);
    o.shell(|s, _, cx| {
        s.client.pretend_server_has_moderation(true);
        let time_out = Switches::of(&[Switch::TimeOut]);
        s.workspaces[0].standing = Standing::said(Role::Member, Level::Staff, time_out);
        cx.notify();
    });
    let of_these = |items: Vec<String>| -> Vec<String> {
        let moderation = |i: &String| MODERATION.contains(&i.as_str());
        items.into_iter().filter(moderation).collect()
    };
    mira_is(&mut o, &home, &mira, Role::Member);
    assert_eq!(of_these(open_author_menu(&mut o)), ["Time out…"]);
    o.cx.simulate_keystrokes("escape");
    // Mira is staff as well now: level with you.
    let staff = MemberDto {
        user: mira,
        ..a_member("Mira", Role::Member, &[RoleId::new()])
    };
    mira_stands(&mut o, &home, staff);
    assert!(of_these(open_author_menu(&mut o)).is_empty());
}

#[gpui::test]
fn keeping_an_author_out_of_the_channel_is_offered_by_keyboard_too(cx: &mut TestAppContext) {
    let (mut o, home, mira) = with_mira(cx, Role::Moderator);
    o.shell(|s, _, _| {
        s.client.pretend_server_has_moderation(true);
        s.client.channel_bans_for_tests(true);
    });
    mira_is(&mut o, &home, &mira, Role::Member);
    let items = open_author_menu(&mut o);
    let last = [
        "Time out…",
        "Keep out of #general…",
        "Remove from the workspace",
        "Ban",
    ];
    assert!(items.ends_with(&last.map(String::from)), "{items:?}");
    choose(&mut o, "Keep out of #general…");
    assert!(o.shell(|s: &mut Shell, _, _| s.modal_is(ModalKind::KeepOut)));
}

#[gpui::test]
fn removing_and_banning_an_author_ask_first(cx: &mut TestAppContext) {
    for (row, question, failed) in [
        (
            "Remove from the workspace",
            "Remove Mira from Home?",
            "Mira wasn't removed",
        ),
        ("Ban", "Ban Mira from Home?", "Mira wasn't banned"),
    ] {
        let (mut o, home, mira) = with_mira(cx, Role::Admin);
        mira_is(&mut o, &home, &mira, Role::Member);
        open_author_menu(&mut o);
        choose(&mut o, row);
        a11y_tree::tree(o.cx).labelled(question);
        o.run_jobs();
        assert!(
            o.shell(|s, _, _| s.toasts.showing().is_none()),
            "only asked"
        );
        let yes = if row == "Ban" { "Ban" } else { "Remove" };
        o.tab_to(yes);
        o.press("enter");
        // Offline it can't be done, and says so.
        assert!(says(&mut o, failed), "{row}");
    }
}

#[gpui::test]
fn the_owner_gives_an_author_a_role(cx: &mut TestAppContext) {
    let (mut o, home, mira) = with_mira(cx, Role::Owner);
    mira_is(&mut o, &home, &mira, Role::Member);
    open_author_menu(&mut o);
    choose(&mut o, "Make admin");
    assert!(says(&mut o, "Mira's role wasn't changed"));
}

#[gpui::test]
fn timing_an_author_out_asks_how_long_on_the_people_page(cx: &mut TestAppContext) {
    let (mut o, home, mira) = with_mira(cx, Role::Moderator);
    o.shell(|s, _, _| s.client.pretend_server_has_moderation(true));
    mira_is(&mut o, &home, &mira, Role::Member);
    open_author_menu(&mut o);
    choose(&mut o, "Time out…");
    assert!(o.shell(|s: &mut Shell, _, _| s.modal_is(ModalKind::Run)));
    let tree = a11y_tree::tree(o.cx);
    tree.labelled("How long");
}
