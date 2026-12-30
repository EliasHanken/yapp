//! The sidebar says which entry is the open one, in the same words as the rail does for a
//! workspace: colour alone says it only to whoever sees it.

use gpui::{Context, TestAppContext, Window};
use yapp_domain::{ChannelId, ChannelMedium, Role};
use yapp_protocol::http::DirectDto;

use crate::a11y_tree;
use crate::shell::Shell;
use crate::shell_fixture::{Opened, message, open, person, workspace};

/// Everything in the sidebar that says it is open; the rail has its own.
fn said_open(o: &mut Opened<'_>) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let labels = tree.nodes.into_iter().filter_map(|n| n.label);
    let mut open: Vec<_> = labels
        .filter(|l| l.split(", ").any(|part| part == "open"))
        .filter(|l| !l.starts_with("Workspace ") && !l.starts_with("Your place, "))
        .collect();
    open.sort();
    open
}

fn go(o: &mut Opened<'_>, to: ChannelId) {
    o.shell(|s, _, cx| {
        s.select_channel(to, cx);
        cx.notify();
    });
}

#[gpui::test]
fn a_screen_reader_hears_which_channel_is_open(cx: &mut TestAppContext) {
    let mut home = workspace("Home", Role::Member, &["general", "plans", "lounge"]);
    home.channels[2].medium = ChannelMedium::Voice;
    let [general, plans, lounge] = [0, 1, 2].map(|i| home.channels[i].id);
    let hello = message(plans, 1, &person("Mira"), "hello");
    let mut o = open(cx, vec![home], vec![hello]);
    assert_eq!(said_open(&mut o), ["Channel general, open"]);
    assert!(a11y_tree::tree(o.cx).has("ListItem", "Channel plans, 1 unread"));
    go(&mut o, plans);
    let now = said_open(&mut o);
    assert!(
        now.len() == 1 && now[0].starts_with("Channel plans, open"),
        "{now:?}"
    );
    go(&mut o, lounge);
    assert_eq!(said_open(&mut o), ["Voice channel lounge, open"]);
    go(&mut o, general);
    assert_eq!(said_open(&mut o), ["Channel general, open"]);
}

#[gpui::test]
fn and_which_conversation(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Member, &["general"]);
    let mut o = open(cx, vec![home.clone()], Vec::new());
    let me = o.shell(|s, _, _| s.client.user());
    let group = ChannelId::new();
    let direct: DirectDto = serde_json::from_value(serde_json::json!({
        "id": group, "members": [me, person("Mira"), person("Tom")], "latest_seq": 0,
    }))
    .expect("a conversation");
    let kept = o.cache.upsert_directory(vec![home], vec![direct]);
    o.rt.block_on(kept).expect("kept");
    o.shell(|s, _, cx| {
        s.reload_workspaces();
        cx.notify();
    });
    assert_eq!(said_open(&mut o), ["Channel general, open"]);
    go(&mut o, group);
    assert_eq!(
        said_open(&mut o),
        ["Conversation with Mira, Tom, open"],
        "and the channel isn't any more"
    );
}

/// A page lies over the channel, so that isn't the one on screen.
#[gpui::test]
fn and_which_page(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Member, &["general"]);
    let mut o = open(cx, vec![home], Vec::new());
    let client = o.shell(|s, _, _| s.client.clone());
    client.pretend_server_has(true, true);
    client.pretend_events(Some(Vec::new()), &[]);
    client.pretend_docs(true);
    o.rt.block_on(client.pretend_inbox(Some(Vec::new())))
        .expect("an empty list kept");
    // Without friends the requests have a row of their own.
    o.shell(|s, _, _| s.requests_waiting = 2);
    type Page = fn(&mut Shell, &mut Window, &mut Context<Shell>);
    let pages: [(&str, Page); 5] = [
        ("For you, open", |s, window, cx| {
            s.open_your_place(window, cx)
        }),
        ("Message requests, 2 waiting, open", |s, window, cx| {
            s.open_requests(window, cx)
        }),
        ("Friends, open", |s, window, cx| {
            s.show_friends(true, crate::friends::no_lists(), cx);
            s.open_friends(window, cx)
        }),
        ("Events, open", |s, window, cx| s.open_events(window, cx)),
        ("Docs, open", |s, window, cx| s.open_docs(window, cx)),
    ];
    for (says, open) in pages {
        o.shell(open);
        let now = said_open(&mut o);
        assert!(now.len() == 1 && now[0].starts_with(says), "{now:?}");
        let twice = a11y_tree::tree(o.cx);
        assert_eq!(twice.notes_said_twice(), Vec::<&str>::new(), "{says}");
    }
}
