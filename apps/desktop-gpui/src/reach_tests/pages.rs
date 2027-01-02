//! The same for the pages, which aren't dialogs: Tab goes round the whole window, and what
//! can be pressed anywhere in it is reached.

use gpui::prelude::*;
use gpui::{Context, Role as Kind, TestAppContext, VisualTestContext, Window, div, px, size};
use time::{Duration, OffsetDateTime};
use yapp_client_core::call::YourCamera;
use yapp_domain::{ChannelId, ChannelMedium, ReactionEmoji, Role};
use yapp_protocol::http::ReactionDto;
use yapp_protocol::interactions::{ButtonDto, ButtonStyle, ComponentDto};

use super::{is_list, pressable, round_of};
use crate::a11y_tree::{self, A11yNode, A11yTree};
use crate::call_controls::shell_tests::in_call;
use crate::channel_events::testing::an_event;
use crate::form::trap_focus;
use crate::friends::tests::{incoming, lists, outgoing};
use crate::gallery::testing::image;
use crate::message_row::file_tests::notes;
use crate::shell_fixture::{Opened, message, open, person, workspace};
use crate::ui::focus::reachable;

/// What a key of its own does on a row the arrows are on, so Tab needn't pass it on every
/// row: the keys are said as the list takes the keys.
const BY_ITS_OWN_KEY: [&str; 4] = [
    // E, in For you (`activity/page.rs`).
    "Done: ",
    // A, on a message (`message_row/keyboard.rs`).
    "'s profile",
    // M, on a message, has it in its menu.
    "Copy code",
    // ⇧F10, or the Menu key, on a page in Docs.
    "Menu for ",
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

/// What was lit on the way, and all that could be pressed meanwhile: a row may have its
/// buttons only while the keys are on it.
#[derive(Default)]
struct Walk {
    reached: Vec<String>,
    seen: std::collections::BTreeMap<String, A11yNode>,
}

impl Walk {
    fn looks(&mut self, cx: &mut VisualTestContext) {
        let tree = a11y_tree::tree(cx);
        let on = [tree.active.as_ref(), tree.focus.as_ref()];
        let lit = (tree.nodes.iter()).filter(|n| on.contains(&Some(&n.key)));
        self.reached.extend(lit.map(which));
        // Each of them has a key on the message (`message_row::model::Tool::key`, and M for More).
        let bars = tree.with_role("Toolbar").into_iter();
        let bars = bars.filter(|bar| bar.label.as_deref() == Some("Message actions"));
        let tools = bars.flat_map(|bar| pressable(&tree, bar));
        self.reached.extend(tools.map(which));
        // Elsewhere on the page it's about the row they're on, and another round of Tab.
        let lists = tree.nodes.iter().filter(|n| is_list(&n.role));
        for n in lists.flat_map(|list| pressable(&tree, list)) {
            self.seen.entry(which(n)).or_insert_with(|| n.clone());
        }
    }

    /// Press `key` so many times, and look where that leads each time.
    fn by(&mut self, key: &str, times: usize, cx: &mut VisualTestContext) {
        self.looks(cx);
        for _ in 0..times {
            cx.simulate_keystrokes(key);
            self.looks(cx);
        }
    }
}

/// The most buttons a row has, and a row beside it.
const BESIDE: usize = 4;

/// What's wrong for the keys on the page that's open: Tab doesn't come round, or something
/// can't be reached or has no name.
pub(crate) fn wrongs(cx: &mut VisualTestContext) -> Vec<String> {
    let (stops, mut wrong) = round_of(cx);
    let tree = a11y_tree::tree(cx);
    let mut walk = Walk::default();
    walk.reached.extend(stops.iter().map(which));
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
                let mut there = Walk::default();
                there.by("right", 1, cx);
                if chosen(cx) == was {
                    there.by("left", 1, cx);
                    there.by("right", 1, cx);
                } else {
                    there.by("left", 1, cx);
                }
                // What's on the other page isn't on this one.
                walk.reached.extend(there.reached);
            }
            role if is_list(role) => {
                // To its one end and its other, so that a row they pass over comes out. From
                // each row to its buttons.
                let list = tree.nodes.iter().find(|n| n.id == stop.id);
                let rows = list.map_or(0, |list| rows_of(&tree, list).len());
                walk.by("up", rows, cx);
                for row in 0..rows {
                    // Up from the first may leave it.
                    cx.update(|window, cx| window.focus(&on, cx));
                    walk.by("up", rows, cx);
                    cx.update(|window, cx| window.focus(&on, cx));
                    walk.by("down", row, cx);
                    walk.by("right", BESIDE, cx);
                }
            }
            // ⇧Tab goes to the messages over it.
            "MultilineTextInput" => {
                let rows = tree.with_role("ListItem").len();
                walk.by("shift-tab", 1, cx);
                walk.by("up", rows, cx);
                walk.by("down", rows, cx);
            }
            _ => {
                // A bar of buttons is one stop.
                let bars = tree.with_role("Toolbar").into_iter();
                let mut bars = bars.map(|bar| pressable(&tree, bar));
                let bar = bars.find(|bar| bar.iter().any(|b| b.id == stop.id));
                walk.by("right", bar.map_or(0, |bar| bar.len()), cx);
            }
        }
        cx.update(|window, cx| window.focus(&on, cx));
        cx.simulate_keystrokes("tab");
    }
    let Walk {
        mut reached,
        mut seen,
    } = walk;
    for n in tree.nodes.iter().filter(|n| n.accepts("Click")) {
        seen.insert(which(n), n.clone());
    }
    // Tabs and choices they go to two of, or to the only one: each has a page of its own.
    let choices = |n: &&A11yNode| ["TabList", "RadioGroup"].contains(&n.role.as_str());
    for list in tree.nodes.iter().filter(choices) {
        let rows = rows_of(&tree, list);
        let went = (rows.iter()).filter(|row| reached.contains(&which(row)));
        if went.count() >= rows.len().min(2) {
            reached.extend(rows.iter().map(|row| which(row)));
        }
    }
    for n in seen.values() {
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

/// A page with what's wrong: a button that Tab passes by, one without a name, and a list with a
/// row that the arrows pass over.
struct Faulty {
    page: gpui::FocusHandle,
    list: gpui::FocusHandle,
    at: usize,
}

impl gpui::Render for Faulty {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |id: &'static str| div().id(id).role(Kind::Button).on_click(|_, _, _| {});
        let row = |at: usize, name: &'static str| {
            let row = div().id(name).role(Kind::ListItem).aria_label(name);
            row.on_click(|_, _, _| {})
                .when(self.at == at, |row| row.aria_active_descendant())
        };
        let list = div()
            .id("list")
            .role(Kind::List)
            .track_focus(&self.list)
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                match e.keystroke.key.as_str() {
                    "down" => this.at = 1,
                    "up" => this.at = 0,
                    _ => return,
                }
                cx.notify();
            }))
            .children([row(0, "Mira"), row(1, "Tom"), row(2, "Ask Ida")]);
        trap_focus(div().id("page"), &self.page)
            .child(button("good").aria_label("Good").map(reachable))
            .child(button("passed").aria_label("Passed by"))
            .child(button("nameless").map(reachable))
            .child(list)
    }
}

/// What the other tests here would say, if there were something to say.
#[gpui::test]
fn what_the_keys_cant_reach_and_what_has_no_name_comes_out(cx: &mut TestAppContext) {
    cx.update(crate::keys::bind_keys);
    let (page, cx) = cx.add_window_view(|_, cx| Faulty {
        page: cx.focus_handle(),
        list: cx.focus_handle().tab_index(0).tab_stop(true),
        at: 0,
    });
    cx.update(|window, cx| window.focus(&page.read(cx).page.clone(), cx));
    let wrong = wrongs(cx);
    // Without the ids.
    let wrong: Vec<_> = (wrong.iter()).map(|what| what.split(" (").next()).collect();
    let all = [
        "Button “Passed by”",
        "ListItem “Ask Ida”",
        "a Button without a name",
    ];
    assert_eq!(wrong, all.map(Some));
}
