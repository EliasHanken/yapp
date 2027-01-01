//! What the app explains on the screen is there for a screen reader too, once: a line of
//! text alone isn't. The pages of Settings and of Run have theirs in their own tests.

use gpui::TestAppContext;
use time::macros::datetime;
use yapp_domain::{ChannelId, ChannelMedium, Role};
use yapp_protocol::http::{CallRecordDto, DirectDto, MessageDto};

use crate::a11y_tree;
use crate::shell_fixture::{Opened, message, open, person, workspace};

/// #general of Home, which is yours, open.
fn general(cx: &mut TestAppContext) -> Opened<'_> {
    let home = workspace("Home", Role::Owner, &["general"]);
    open(cx, vec![home], Vec::new())
}

#[gpui::test]
fn a_call_that_was_is_one_of_the_messages(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Owner, &["general"]);
    let started_at = datetime!(2026-12-15 10:00:00 UTC);
    let was = MessageDto {
        call: Some(CallRecordDto {
            started_at,
            ended_at: started_at + time::Duration::minutes(12),
            missed: false,
        }),
        ..message(home.channels[0].id, 1, &person("Mira"), "")
    };
    let o = open(cx, vec![home], vec![was]);
    let tree = a11y_tree::tree(o.cx);
    let rows = tree.children_of(tree.labelled("Messages"));
    let said = |n: &&a11y_tree::A11yNode| {
        let label = n.label.as_deref();
        n.role == "ListItem" && label.is_some_and(|l| l.starts_with("Call, 12 min, "))
    };
    assert_eq!(
        rows.into_iter().filter(said).count(),
        1,
        "{:#?}",
        tree.nodes
    );
    assert_eq!(tree.times_said("Call, 12 min"), 1);
}

#[gpui::test]
fn why_you_cant_write_to_someone_you_blocked(cx: &mut TestAppContext) {
    let mut o = general(cx);
    let (me, bob) = o.shell(|s, _, _| (s.client.user(), person("Bob")));
    let direct: DirectDto = serde_json::from_value(serde_json::json!({
        "id": ChannelId::new(), "members": [me, bob.clone()], "latest_seq": 0,
    }))
    .expect("a conversation");
    let (home, id) = (workspace("Home", Role::Owner, &["general"]), direct.id);
    let kept = o.cache.upsert_directory(vec![home], vec![direct]);
    o.rt.block_on(kept).expect("kept");
    o.shell(|s, _, cx| {
        s.client.pretend_blocked(bob.id);
        s.reload_workspaces();
        s.select_channel(id, cx);
        cx.notify();
    });
    a11y_tree::tree(o.cx).explains(&["You blocked Bob. Unblock them to send messages here."]);
    o.shell(|s, _, cx| {
        s.left_at.details_open = true;
        cx.notify();
    });
    a11y_tree::tree(o.cx).explains(&["Only you and Bob can read it"]);
}

#[gpui::test]
fn what_a_channel_is_for_and_where_a_reply_goes(cx: &mut TestAppContext) {
    let mut home = workspace("Home", Role::Member, &["general"]);
    home.channels[0].topic = "Anything goes".into();
    let hello = message(home.channels[0].id, 1, &person("Mira"), "hello");
    let mut o = open(cx, vec![home], vec![hello]);
    o.shell(|s, _, cx| {
        s.left_at.details_open = true;
        cx.notify();
    });
    a11y_tree::tree(o.cx).explains(&["Anything goes"]);
    o.shell(|s, window, cx| {
        let list = s.list.as_ref().expect("messages");
        let root = list.loaded_rows().next().cloned().expect("a message");
        s.open_thread(&root, window, cx);
    });
    a11y_tree::tree(o.cx).explains(&["Replies stay in the thread"]);
}

#[gpui::test]
fn that_you_wrote_to_nobody_yet(cx: &mut TestAppContext) {
    let mut o = general(cx);
    o.shell(|s, window, cx| s.open_your_place(window, cx));
    a11y_tree::tree(o.cx).explains(&["Nobody yet. Write to someone with +."]);
}

#[gpui::test]
fn why_nothing_can_be_shown_at_all(cx: &mut TestAppContext) {
    const WHY: &str = "Could not open what's kept here: the disk is full";
    let mut o = general(cx);
    o.shell(|s, _, cx| {
        s.load_error = Some(WHY.into());
        cx.notify();
    });
    let tree = a11y_tree::tree(o.cx);
    assert!(
        tree.said().contains(&("Assertive", WHY)),
        "{:?}",
        tree.said()
    );
    assert_eq!(tree.times_said(WHY), 1);
}

#[gpui::test]
fn that_rules_wait_before_you_can_write(cx: &mut TestAppContext) {
    let mut o = general(cx);
    o.shell(|s, _, cx| {
        let home = s.workspaces[0].id;
        s.client.pretend_welcome_waits(home);
        s.client.pretend_rules_pending(home);
        cx.notify();
    });
    a11y_tree::tree(o.cx).explains(&[&crate::welcome_page::rules_line("Home", "post")]);
}

#[gpui::test]
fn what_to_do_without_a_workspace(cx: &mut TestAppContext) {
    let o = open(cx, Vec::new(), Vec::new());
    a11y_tree::tree(o.cx).explains(&[
        "Start one for your team or friends, or join one with an invite link someone sent you.",
    ]);
}

#[gpui::test]
fn that_the_panels_of_a_channel_go_here(cx: &mut TestAppContext) {
    let mut o = general(cx);
    o.shell(|s, _, cx| {
        s.left_at.details_open = true;
        s.client.pretend_server_has_panels(true);
        cx.notify();
    });
    let words = "Pages that apps keep beside the chat.";
    let early = a11y_tree::tree(o.cx).times_said(words);
    assert_eq!(early, 0, "there may be some");
    o.shell(|s, _, cx| {
        let (channel, ask) = (s.channel.expect("open"), s.next_panels_ask());
        s.list_answered(channel, ask, Vec::new(), cx);
    });
    a11y_tree::tree(o.cx).explains(&[words]);
}

/// Games the server had when the dialog opened are gone.
#[gpui::test]
fn that_there_are_no_games_any_more(cx: &mut TestAppContext) {
    let mut o = crate::games::shell_tests::opened(cx);
    o.shell(|s, window, cx| {
        let game = crate::games::shell_tests::game("2048");
        s.client.pretend_games(vec![game]);
        s.run_command(crate::palette::Command::Games, window, cx);
        s.client.pretend_games(Vec::new());
        cx.notify();
    });
    a11y_tree::tree(o.cx).explains(&["There are no games here any more."]);
}

/// A channel or a forum that can't be shown says why at once, once.
#[gpui::test]
fn why_a_channel_or_a_forum_isnt_shown(cx: &mut TestAppContext) {
    const WHY: &str = "Could not open this: the disk is full";
    let mut home = workspace("Home", Role::Owner, &["general", "ideas"]);
    home.channels[1].medium = ChannelMedium::Forum;
    let ideas = home.channels[1].id;
    let mut o = open(cx, vec![home], Vec::new());
    let says_it = |o: &mut Opened<'_>| {
        let tree = a11y_tree::tree(o.cx);
        assert!(tree.has("Alert", WHY), "{:#?}", tree.nodes);
        assert_eq!(tree.said().iter().filter(|(_, w)| *w == WHY).count(), 1);
    };
    o.shell(|s, _, cx| {
        s.list_error = Some(WHY.into());
        cx.notify();
    });
    says_it(&mut o);
    o.shell(|s, _, cx| {
        s.list_error = None;
        s.select_channel(ideas, cx);
        s.forum.as_mut().expect("a forum").error = Some(WHY.into());
        cx.notify();
    });
    says_it(&mut o);
}
