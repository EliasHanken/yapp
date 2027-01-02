//! The same for the pages, which aren't dialogs: Tab goes round the whole window, and what
//! can be pressed anywhere in it is reached.

use gpui::{TestAppContext, VisualTestContext, px, size};
use time::{Duration, OffsetDateTime};
use yapp_client_core::call::YourCamera;
use yapp_domain::{ChannelId, ChannelMedium, ReactionEmoji, Role};
use yapp_protocol::http::ReactionDto;
use yapp_protocol::interactions::{ButtonDto, ButtonStyle, ComponentDto};

use super::{is_list, pressable, round_of};
use crate::a11y_tree::{self, A11yNode, A11yTree};
use crate::call_controls::shell_tests::in_call;
use crate::channel_events::testing::an_event;
use crate::friends::tests::{incoming, lists, outgoing};
use crate::gallery::testing::image;
use crate::message_row::file_tests::notes;
use crate::shell_fixture::{Opened, message, open, person, workspace};

/// What a key of its own does on a row the arrows are on, so Tab needn't pass it on every
/// row: the keys are said as the list takes the keys.
const BY_ITS_OWN_KEY: [&str; 6] = [
    // E, in For you (`activity/page.rs`).
    "Done: ",
    // A, on a message (`message_row/keyboard.rs`).
    "'s profile",
    // M, on a message, has it in its menu.
    "Copy code",
    // ⇧F10, or the Menu key, on a page in Docs and on a person.
    "Menu for ",
    "Actions for ",
    "More for ",
];

/// What in `node` can be pressed, but not what's inside of that.
fn rows_of<'a>(tree: &'a A11yTree, node: &'a A11yNode) -> Vec<&'a A11yNode> {
    let rows = tree.children_of(node).into_iter();
    rows.flat_map(|row| match row.accepts("Click") {
        true => vec![row],
        false => rows_of(tree, row),
    })
    .collect()
}

/// What tells `node` from the others. A tab is the same on each of its pages, which are drawn
/// apart.
fn which(node: &A11yNode) -> String {
    match (node.role.as_str(), &node.label) {
        ("Tab", Some(name)) => format!("the tab {name}"),
        _ => node.id.clone(),
    }
}

/// What `keys` light, one after another, from where the keys are.
fn lit_by(keys: &[&str], cx: &mut VisualTestContext) -> Vec<String> {
    let light = |key: &&str| {
        cx.simulate_keystrokes(key);
        let tree = a11y_tree::tree(cx);
        let on = [tree.active.as_ref(), tree.focus.as_ref()];
        let lit = (tree.nodes.iter()).filter(|n| on.contains(&Some(&n.key)));
        lit.map(which).collect::<Vec<_>>()
    };
    keys.iter().flat_map(light).collect()
}

/// What's wrong for the keys on the page that's open: Tab doesn't come round, or something
/// can't be reached or has no name.
pub(crate) fn wrongs(cx: &mut VisualTestContext) -> Vec<String> {
    let (stops, mut wrong) = round_of(cx);
    let tree = a11y_tree::tree(cx);
    let mut reached: Vec<String> = stops.iter().map(which).collect();
    // Round again, from the first, where they are now.
    for stop in &stops {
        let on = cx
            .update(|window, cx| window.focused(cx))
            .expect("the keys");
        match stop.role.as_str() {
            "TabList" | "RadioGroup" => {
                // Each goes to its page at once: back to the one it was on.
                let chosen = |cx: &mut _| a11y_tree::tree(cx).active;
                let was = chosen(cx);
                reached.extend(lit_by(&["right"], cx));
                match chosen(cx) == was {
                    true => reached.extend(lit_by(&["left", "right"], cx)),
                    false => reached.extend(lit_by(&["left"], cx)),
                }
            }
            role if is_list(role) => {
                reached.extend(lit_by(&["down", "down", "up"], cx));
                cx.update(|window, cx| window.focus(&on, cx));
                // Those beside each other, and then the buttons of the last.
                reached.extend(lit_by(&["right", "right"], cx));
            }
            // ⇧Tab goes to the messages over it.
            "MultilineTextInput" => reached.extend(lit_by(&["shift-tab", "up", "down"], cx)),
            _ => {
                // A bar of buttons is one stop.
                let bars = tree.with_role("Toolbar").into_iter();
                let mut bars = bars.map(|bar| pressable(&tree, bar));
                let bar = bars.find(|bar| bar.iter().any(|b| b.id == stop.id));
                for _ in bar.into_iter().flatten() {
                    reached.extend(lit_by(&["right"], cx));
                }
            }
        }
        cx.update(|window, cx| window.focus(&on, cx));
        cx.simulate_keystrokes("tab");
    }
    // A list they go to two of, or to its only one.
    for list in tree.nodes.iter().filter(|n| is_list(&n.role)) {
        let rows = rows_of(&tree, list);
        let went = (rows.iter()).filter(|row| reached.contains(&which(row)));
        if went.count() >= rows.len().min(2) {
            reached.extend(rows.iter().map(|row| which(row)));
        }
    }
    for n in tree.nodes.iter().filter(|n| n.accepts("Click")) {
        match &n.label {
            None => wrong.push(format!("a {} without a name", n.role)),
            Some(name)
                if reached.contains(&which(n))
                    || BY_ITS_OWN_KEY.iter().any(|by| name.contains(by)) => {}
            Some(name) => wrong.push(format!("{} “{name}” ({})", n.role, n.id)),
        }
    }
    wrong.sort();
    wrong.dedup();
    wrong
}

/// Home with people, requests, docs and events, ready for any page.
fn at_home(cx: &mut TestAppContext) -> Opened<'_> {
    let mut home = workspace(
        "Home",
        Role::Owner,
        &["general", "plans", "lounge", "posts"],
    );
    home.channels[2].medium = ChannelMedium::Voice;
    home.channels[3].medium = ChannelMedium::Forum;
    let (ws, general, posts) = (home.id, home.channels[0].id, home.channels[3].id);
    let [mira, tom, ida, kim] = ["Mira", "Tom", "Ida", "Kim"].map(person);
    let said = vec![
        message(general, 1, &mira, "hello"),
        message(general, 2, &tom, "hi"),
        message(posts, 1, &mira, "A boat"),
        message(posts, 2, &tom, "A car"),
    ];
    let mut o = open(cx, vec![home], said);
    o.cx.simulate_resize(size(px(1400.0), px(1000.0)));
    let client = o.shell(|s, _, _| s.client.clone());
    o.rt.block_on(client.pretend_inbox(Some(Vec::new())))
        .expect("kept");
    let mut friends = lists(&[&mira, &tom]);
    friends.incoming.push(incoming(&ida));
    friends.outgoing.push(outgoing("kim", Some(&kim)));
    let mut event = an_event("Games", OffsetDateTime::now_utc() + Duration::hours(3));
    event.channel_id = general;
    o.shell(|s, window, cx| {
        client.pretend_online();
        s.connection = yapp_client_core::ConnectionState::Online;
        client.pretend_server_has(true, true);
        client.pretend_friends(friends.clone());
        client.pretend_events(Some(vec![event]), &[ws]);
        client.pretend_docs(true);
        s.show_friends(true, friends, cx);
        s.events_changed(cx);
        s.focus_composer(window, cx);
    });
    o.bring_to_front();
    o.run_jobs();
    o
}

/// Each page in turn, in a window this `wide`.
fn walk_every_page(cx: &mut TestAppContext, wide: f32) {
    let pages: [(&str, super::Opens); 9] = [
        ("a channel", |_, _, _| {}),
        ("For you", |s, window, cx| s.open_activity(window, cx)),
        ("Requests", |s, window, cx| s.open_requests(window, cx)),
        ("Friends", |s, window, cx| s.open_friends(window, cx)),
        ("Events", |s, window, cx| s.open_events(window, cx)),
        ("Docs", |s, window, cx| s.open_docs(window, cx)),
        ("a forum", |s, _, cx| {
            s.select_channel(s.workspaces[0].channels[3].id, cx)
        }),
        ("a thread", |s, window, cx| {
            s.client.pretend_server_has_threads(true);
            let row = s.list.as_mut().unwrap().row(0).unwrap().clone();
            s.open_thread(&row, window, cx);
        }),
        ("details", |s, _, cx| s.toggle_details(cx)),
    ];
    let mut wrong = Vec::new();
    for (name, opens) in pages {
        let mut o = at_home(cx);
        o.cx.simulate_resize(size(px(wide), px(1000.0)));
        o.shell(opens);
        o.run_jobs();
        wrong.extend(
            wrongs(o.cx)
                .into_iter()
                .map(|what| format!("{name}: {what}")),
        );
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[gpui::test]
fn every_page_can_be_walked(cx: &mut TestAppContext) {
    walk_every_page(cx, 1400.0);
}

/// With the sidebar away, and buttons that made room.
#[gpui::test]
fn every_page_can_be_walked_in_the_narrowest_window(cx: &mut TestAppContext) {
    walk_every_page(cx, crate::NARROWEST_WINDOW);
}

/// A channel with a poll, an event, a game to join, a message that waits to be sent and the
/// Details open.
#[gpui::test]
fn a_full_channel_can_be_walked(cx: &mut TestAppContext) {
    let (mut o, _) = crate::menu_button_tests::places::general(cx);
    o.bring_to_front();
    let wrong = wrongs(o.cx);
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[gpui::test]
fn a_call_can_be_walked(cx: &mut TestAppContext) {
    for (camera, how) in [(YourCamera::Off, "off"), (YourCamera::On, "on")] {
        let mut o = in_call(cx, camera);
        o.bring_to_front();
        let wrong = wrongs(o.cx);
        assert!(wrong.is_empty(), "with the camera {how}: {wrong:#?}");
    }
}

/// A conversation of three, and no community at all.
#[gpui::test]
fn a_conversation_and_the_first_page_can_be_walked(cx: &mut TestAppContext) {
    let mut o = open(cx, Vec::new(), Vec::new());
    o.bring_to_front();
    let wrong = wrongs(o.cx);
    assert!(wrong.is_empty(), "the first page: {wrong:#?}");
    let me = o.shell(|s, _, _| s.client.user());
    let (id, mira) = (ChannelId::new(), person("Mira"));
    let direct = serde_json::json!({
        "id": id, "members": [me, mira, person("Tom")], "latest_seq": 1,
    });
    let direct = serde_json::from_value(direct).expect("a conversation");
    let kept = o.cache.upsert_directory(Vec::new(), vec![direct]);
    o.rt.block_on(kept).expect("kept");
    let kept = (o.cache).apply_messages(vec![message(id, 1, &mira, "hello")]);
    o.rt.block_on(kept).expect("kept");
    o.shell(|s, window, cx| {
        s.client.pretend_online();
        s.reload_workspaces();
        s.select_channel(id, cx);
        s.focus_composer(window, cx);
    });
    o.run_jobs();
    let wrong = wrongs(o.cx);
    assert!(wrong.is_empty(), "the conversation: {wrong:#?}");
}

/// What a message can have in it: a file, a picture, a reaction, a bot's buttons, a link and
/// code, and one you're changing.
#[gpui::test]
fn whats_in_messages_can_be_walked(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Owner, &["general"]);
    let (general, mira) = (home.channels[0].id, person("Mira"));
    let mut bot = message(general, 1, &person("Dicey"), "Roll?");
    bot.author.bot = true;
    bot.components = vec![ComponentDto::Button(ButtonDto {
        custom_id: "roll".into(),
        label: "Roll".into(),
        style: ButtonStyle::Primary,
    })];
    let mut files = message(
        general,
        2,
        &mira,
        "see https://a.example and https://b.example",
    );
    files.attachments = vec![image("cat.png"), notes()];
    files.reactions = Some(vec![ReactionDto {
        emoji: ReactionEmoji::parse("👍").expect("an emoji"),
        count: 2,
        me: true,
    }]);
    let code = message(general, 3, &mira, "```\nlet a = 1;\n```");
    let mut o = open(cx, vec![home], vec![bot, files, code]);
    let me = o.shell(|s, _, _| s.client.user());
    let yours = o
        .cache
        .apply_messages(vec![message(general, 4, &me, "helo")]);
    o.rt.block_on(yours).expect("kept");
    o.cx.simulate_resize(size(px(1400.0), px(1400.0)));
    o.bring_to_front();
    o.shell(|s, window, cx| {
        s.client.pretend_online();
        s.refresh_list();
        s.focus_composer(window, cx);
    });
    o.run_jobs();
    let wrong = wrongs(o.cx);
    assert!(wrong.is_empty(), "{wrong:#?}");
    o.shell(|s, window, cx| {
        let row = s.list.as_mut().unwrap().row(3).unwrap().clone();
        s.start_edit(crate::composer::ComposeTarget::Channel, &row, window, cx);
    });
    let wrong = wrongs(o.cx);
    assert!(wrong.is_empty(), "while you change one: {wrong:#?}");
}
