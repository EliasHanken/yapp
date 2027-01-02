//! What each empty place in the shell says and offers, by who you are there.

use gpui::{Modifiers, TestAppContext, px, size};
use yapp_client_core::{ClientEvent, ConnectionState};
use yapp_domain::{ChannelKind, ChannelMedium, Role};
use yapp_protocol::http::{ThreadDto, WorkspaceDto};
use yapp_protocol::look::LookDto;

use crate::a11y_tree;
use crate::connection::SHORT_DROP;
use crate::message_panel::{MENTIONS, PanelKind, SAVED};
use crate::shell::{ModalKind, Shell};
use crate::shell_fixture::{Opened, message, open, person, seq, workspace};
use crate::ui::shortcut::testing::with_both_names;
use crate::ui::waiting::SLOW;

/// The buttons of the empty place whose title is `title`, in order.
fn offered(o: &mut Opened<'_>, title: &str) -> Vec<String> {
    a11y_tree::tree(o.cx).buttons_in(title)
}

/// Tab to the button called `label`, and press it.
fn choose(o: &mut Opened<'_>, label: &str) {
    o.tab_to(label);
    o.press("enter");
}

/// Your workspace Home with one empty channel, general, changed by `change`.
fn home(role: Role, change: impl FnOnce(&mut WorkspaceDto)) -> WorkspaceDto {
    let mut home = workspace("Home", role, &["general"]);
    change(&mut home);
    home
}

#[gpui::test]
fn an_owner_of_an_empty_channel_can_invite_people_or_say_hello(cx: &mut TestAppContext) {
    let mut o = open(cx, vec![home(Role::Owner, |_| {})], Vec::new());
    let place = "This is #general";
    assert_eq!(offered(&mut o, place), ["Invite people", "Say hello"]);
    choose(&mut o, "Invite people");
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Run)));
}

#[gpui::test]
fn a_new_workspaces_first_channel_offers_a_picture_for_its_icon(cx: &mut TestAppContext) {
    let new = workspace("Home", Role::Owner, &["general", "plans"]);
    let id = new.id;
    let mut o = open(cx, vec![new], Vec::new());
    o.shell(|s, _, cx| {
        s.client.pretend_look(id, LookDto::default());
        cx.notify();
    });
    let place = "This is #general";
    assert_eq!(offered(&mut o, place), ["Invite people", "Add a picture"]);
    let plans = o.shell(|s, _, _| s.workspaces[0].channels[1].id);
    o.shell(|s, _, cx| s.select_channel(plans, cx));
    let place = "This is #plans";
    assert_eq!(offered(&mut o, place), ["Invite people", "Say hello"]);
    let general = o.shell(|s, _, _| s.workspaces[0].channels[0].id);
    o.shell(|s, _, cx| s.select_channel(general, cx));
    choose(&mut o, "Add a picture");
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Run)));
}

#[gpui::test]
fn a_member_isnt_offered_what_they_may_not_do(cx: &mut TestAppContext) {
    let mut o = open(cx, vec![home(Role::Member, |_| {})], Vec::new());
    let place = "This is #general";
    assert_eq!(offered(&mut o, place), ["Say hello", "Add your picture"]);
    choose(&mut o, "Add your picture");
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Settings)));
}

#[gpui::test]
fn saying_hello_sends_a_wave_and_leaves_your_draft_alone(cx: &mut TestAppContext) {
    let mut o = open(cx, vec![home(Role::Member, |_| {})], Vec::new());
    o.shell(|s, _, cx| {
        let input = s.composer.input.clone();
        input.update(cx, |i, cx| i.set_text("half a thought", cx));
    });
    choose(&mut o, "Say hello");
    assert!(
        o.until(|s| s.list.as_ref().is_some_and(|l| l.len() == 1)),
        "the wave is in the channel"
    );
    o.cx.run_until_parked();
    let tree = a11y_tree::tree(o.cx);
    assert!(
        tree.nodes.iter().any(|n| {
            let label = n.label.as_deref().unwrap_or_default();
            n.role == "ListItem" && label.contains('👋')
        }),
        "as an ordinary message"
    );
    let writing = tree
        .nodes
        .iter()
        .find(|n| Some(&n.key) == tree.focus.as_ref());
    assert_eq!(
        writing.expect("the keys stay somewhere").role,
        "MultilineTextInput"
    );
    let draft = o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
    assert_eq!(draft, "half a thought");
}

#[gpui::test]
fn someone_who_must_agree_to_the_rules_first_isnt_asked_to_say_hello(cx: &mut TestAppContext) {
    let home = home(Role::Member, |_| {});
    let id = home.id;
    let mut o = open(cx, vec![home], Vec::new());
    o.shell(|s, _, cx| {
        s.client.pretend_rules_pending(id);
        cx.notify();
    });
    assert_eq!(offered(&mut o, "This is #general"), ["Add your picture"]);
}

/// It's on the screen for everyone else.
#[gpui::test]
fn a_screen_reader_finds_who_can_read_an_empty_channel_once(cx: &mut TestAppContext) {
    let o = open(cx, vec![home(Role::Member, |_| {})], Vec::new());
    let tree = a11y_tree::tree(o.cx);
    let who = "Everyone in Home can read and write here.";
    let inside = tree.children_of(tree.labelled("This is #general"));
    assert_eq!(inside[0].label.as_deref(), Some(who), "before the buttons");
    assert_eq!(tree.times_said(who), 1);
}

#[gpui::test]
fn a_private_channel_offers_to_add_people(cx: &mut TestAppContext) {
    let private = home(Role::Admin, |w| w.channels[0].kind = ChannelKind::Private);
    let mut o = open(cx, vec![private], Vec::new());
    let place = "This is #general";
    assert_eq!(offered(&mut o, place), ["Add people", "Say hello"]);
}

#[gpui::test]
fn pressed_twice_hello_is_said_once(cx: &mut TestAppContext) {
    let mut o = open(cx, vec![home(Role::Member, |_| {})], Vec::new());
    let hello = o.cx.debug_bounds("move-Say hello").expect("the button");
    // Both before the first is in the channel.
    o.cx.simulate_click(hello.center(), Modifiers::none());
    o.cx.simulate_click(hello.center(), Modifiers::none());
    let said = |s: &Shell| s.list.as_ref().map_or(0, |l| l.len());
    assert!(o.until(|s| said(s) > 0));
    // A second would be here soon after.
    o.run_jobs();
    assert_eq!(o.shell(|s, _, _| said(s)), 1, "one wave");
}

#[gpui::test]
fn a_move_that_goes_while_it_has_the_keys_leaves_them_in_the_window(cx: &mut TestAppContext) {
    let mut o = open(cx, vec![home(Role::Owner, |_| {})], Vec::new());
    o.tab_to("Invite people");
    // Someone writes, and the offers go.
    let channel = o.shell(|s, _, _| s.channel.expect("open"));
    let first = message(channel, 1, &person("Mira"), "hello");
    let cache = o.cache.clone();
    o.rt.block_on(async move { cache.apply_messages(vec![first]).await })
        .expect("kept");
    let news = ClientEvent::MessagesChanged {
        channel_id: channel,
    };
    o.shell(|s, _, cx| s.on_event(Some(news), cx));
    assert!(o.until(|s| s.list.as_ref().is_some_and(|l| l.len() == 1)));
    o.cx.run_until_parked();
    o.cx.simulate_keystrokes("cmd-k");
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Search)));
}

#[gpui::test]
fn a_voice_rooms_chat_offers_a_hello(cx: &mut TestAppContext) {
    let voice = home(Role::Admin, |w| w.channels[0].medium = ChannelMedium::Voice);
    let mut o = open(cx, vec![voice], Vec::new());
    assert_eq!(
        offered(&mut o, "Nothing written in general yet"),
        ["Say hello"]
    );
}

#[gpui::test]
fn whats_only_not_heard_of_isnt_called_empty(cx: &mut TestAppContext) {
    use yapp_client_core::ConnectionState;

    let forum = home(Role::Member, |w| {
        w.channels[0].medium = ChannelMedium::Forum
    });
    let mut o = open(cx, vec![forum], Vec::new());
    let goes = |o: &mut Opened<'_>, state| {
        o.shell(|s, _, cx| {
            s.client.pretend_connection(state);
            s.follow_connection(cx);
        });
    };
    goes(&mut o, ConnectionState::Offline { retry_in_ms: 0 });
    let says = |o: &mut Opened<'_>, title| a11y_tree::tree(o.cx).has("Status", title);
    assert!(says(&mut o, "Not connected"));
    assert!(!says(&mut o, "No posts yet"));
    goes(&mut o, ConnectionState::Online);
    assert!(says(&mut o, "No posts yet"));

    type Opens = fn(&mut Shell, &mut gpui::Window, &mut gpui::Context<Shell>);
    let lists: [(Opens, &str); 2] = [
        (Shell::open_reminders, "No reminders"),
        (Shell::open_threads, "You follow no threads yet"),
    ];
    for (opens, empty) in lists {
        goes(&mut o, ConnectionState::Online);
        o.shell(opens);
        o.run_jobs();
        assert!(says(&mut o, empty));
        goes(&mut o, ConnectionState::Offline { retry_in_ms: 0 });
        assert!(says(&mut o, "Not connected"), "{empty}");
        assert!(!says(&mut o, empty));
        o.shell(opens);
    }
}

#[gpui::test]
fn an_empty_forum_leads_to_its_title_field(cx: &mut TestAppContext) {
    let forum = home(Role::Member, |w| {
        w.channels[0].medium = ChannelMedium::Forum
    });
    let mut o = open(cx, vec![forum], Vec::new());
    o.shell(|s, _, cx| {
        s.client.pretend_online();
        s.follow_connection(cx);
    });
    assert_eq!(offered(&mut o, "No posts yet"), ["Write the first post"]);
    choose(&mut o, "Write the first post");
    o.cx.simulate_input("Rules of the house");
    let title = o.shell(|s, _, cx| {
        let forum = s.forum.as_ref().expect("a forum");
        forum.title.read(cx).text().to_owned()
    });
    assert_eq!(title, "Rules of the house");
}

#[gpui::test]
fn a_workspace_without_channels_offers_one_only_to_who_may_make_it(cx: &mut TestAppContext) {
    let bare = |role| home(role, |w| w.channels.clear());
    let mut o = open(cx, vec![bare(Role::Owner)], Vec::new());
    assert_eq!(offered(&mut o, "No channels yet"), ["New channel"]);
}

#[gpui::test]
fn a_member_of_a_workspace_without_channels_is_told_who_can_make_one(cx: &mut TestAppContext) {
    let bare = home(Role::Member, |w| w.channels.clear());
    let mut o = open(cx, vec![bare], Vec::new());
    assert!(offered(&mut o, "No channels yet").is_empty());
    let tree = a11y_tree::tree(o.cx);
    let inside = tree.children_of(tree.labelled("No channels yet"));
    let said: Vec<_> = inside.iter().filter_map(|n| n.label.as_deref()).collect();
    assert_eq!(said, ["An owner or admin of Home can make one."]);
}

const COMING: &str = "Loading messages…";

/// Home, whose channel has `many` messages that aren't on this device, as `connection` is.
fn still_to_come(cx: &mut TestAppContext, many: i64, connection: ConnectionState) -> Opened<'_> {
    let busy = home(Role::Owner, |w| w.channels[0].latest_seq = seq(many));
    let mut o = open(cx, vec![busy], Vec::new());
    o.shell(|s, _, cx| {
        s.connection_is(connection, cx);
        cx.notify();
    });
    o
}

#[gpui::test]
fn a_channel_whose_messages_are_coming_shows_their_shape(cx: &mut TestAppContext) {
    let mut o = still_to_come(cx, 40, ConnectionState::Online);
    let tree = a11y_tree::tree(o.cx);
    assert_eq!(
        tree.times_said(COMING),
        0,
        "what comes soon comes without a word"
    );
    assert_eq!(tree.times_said("No messages to show yet"), 0);
    assert!(o.cx.debug_bounds("coming-0").is_none());

    o.cx.executor().advance_clock(SLOW);
    o.cx.run_until_parked();
    let tree = a11y_tree::tree(o.cx);
    assert_eq!(
        tree.times_said(COMING),
        1,
        "once, and nothing of the shapes"
    );
    assert_eq!(tree.times_said("No messages to show yet"), 0);
    let shape = o.cx.debug_bounds("coming-0").expect("the last one's words");
    let send = o.cx.debug_bounds("send").expect("drawn");

    // They take its place: the field stays where it is, and the words are where the bars were.
    let channel = o.shell(|s, _, _| s.channel.expect("open"));
    let people = [person("Mira"), person("Noor")];
    let said = (1..=40).map(|n| message(channel, n, &people[n as usize % 2], "hello"));
    o.rt.block_on(o.cache.apply_messages(said.collect()))
        .expect("kept");
    o.shell(|s, _, cx| {
        let channel_id = channel;
        s.on_event(Some(ClientEvent::MessagesChanged { channel_id }), cx);
    });
    assert_eq!(a11y_tree::tree(o.cx).times_said(COMING), 0);
    assert!(o.cx.debug_bounds("coming-0").is_none());
    assert_eq!(o.cx.debug_bounds("send").expect("drawn"), send);
    let words = o.cx.debug_bounds("text-39").expect("the last one");
    assert_eq!(words.left(), shape.left());
    assert!(
        (words.center().y - shape.center().y).abs() < px(1.5),
        "{words:?} {shape:?}"
    );
}

#[gpui::test]
fn a_channel_with_two_messages_shows_the_shape_of_two(cx: &mut TestAppContext) {
    let o = still_to_come(cx, 2, ConnectionState::Online);
    o.cx.executor().advance_clock(SLOW);
    o.cx.run_until_parked();
    assert!(o.cx.debug_bounds("coming-1").is_some());
    assert!(o.cx.debug_bounds("coming-2").is_none());
}

/// Nothing is coming then, and a shape would say that it is.
#[gpui::test]
fn offline_a_channel_says_when_its_messages_come(cx: &mut TestAppContext) {
    let gone = ConnectionState::Offline { retry_in_ms: 1000 };
    let mut o = still_to_come(cx, 40, gone.clone());
    o.cx.executor().advance_clock(SHORT_DROP);
    // Trying again is no answer yet.
    for state in [gone, ConnectionState::Connecting] {
        o.shell(|s, _, cx| {
            s.connection_is(state, cx);
            cx.notify();
        });
        o.cx.executor().advance_clock(SLOW);
        o.cx.run_until_parked();
        assert!(offered(&mut o, "No messages to show yet").is_empty());
        let tree = a11y_tree::tree(o.cx);
        assert_eq!(tree.times_said("No messages to show yet"), 1);
        assert_eq!(tree.times_said(COMING), 0);
    }
}

#[gpui::test]
fn a_thread_whose_replies_are_coming_isnt_called_empty(cx: &mut TestAppContext) {
    let (home, mira) = (home(Role::Member, |_| {}), person("Mira"));
    let mut root = message(home.channels[0].id, 1, &mira, "Lunch at one?");
    root.thread = Some(ThreadDto {
        root_id: root.id,
        channel_id: root.channel_id,
        last_seq: seq(3),
        reply_count: 3,
        last_reply_at: root.created_at,
        repliers: vec![mira.clone()],
        rev: 1,
    });
    let mut o = open(cx, vec![home], vec![root]);
    o.shell(|s, window, cx| {
        s.connection = ConnectionState::Online;
        let root = s.list.as_mut().and_then(|list| list.row(0)).expect("there");
        s.open_thread(&root, window, cx);
    });
    o.cx.executor().advance_clock(SLOW);
    o.cx.run_until_parked();
    let tree = a11y_tree::tree(o.cx);
    assert_eq!(tree.times_said("Loading replies…"), 1);
}

/// An empty panel of `kind`, over a channel with `messages` messages.
fn empty_panel<'a>(cx: &'a mut TestAppContext, kind: PanelKind, messages: i64) -> Opened<'a> {
    let home = home(Role::Member, |_| {});
    let mira = person("Mira");
    let messages = (1..=messages)
        .map(|n| message(home.channels[0].id, n, &mira, "hello"))
        .collect();
    let mut o = open(cx, vec![home], messages);
    o.shell(|s, window, cx| {
        let nothing = async { Ok(Vec::new()) };
        s.open_message_panel(ModalKind::Saved, kind, nothing, |_, _, _, _| {}, window, cx)
    });
    o
}

#[gpui::test]
fn an_empty_list_of_saved_messages_leads_to_the_messages(cx: &mut TestAppContext) {
    let mut o = empty_panel(cx, SAVED, 3);
    assert_eq!(offered(&mut o, "Nothing saved yet"), ["Pick a message"]);
    choose(&mut o, "Pick a message");
    assert!(o.shell(|s, window, _| !s.has_modal() && s.list_focus.is_focused(window)));
}

#[gpui::test]
fn with_no_message_to_pick_an_empty_list_only_says_whats_kept_there(cx: &mut TestAppContext) {
    let mut o = empty_panel(cx, SAVED, 0);
    assert!(offered(&mut o, "Nothing saved yet").is_empty());
}

#[gpui::test]
fn nobody_can_be_mentioned_from_the_list_of_mentions(cx: &mut TestAppContext) {
    let mut o = empty_panel(cx, MENTIONS, 3);
    assert!(offered(&mut o, "No mentions yet").is_empty());
}

/// What a screen reader finds under the offers of an empty channel, or none of it.
fn helps(o: &mut Opened<'_>) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    if !tree.has("List", "New to YAPP?") {
        return Vec::new();
    }
    let lines = tree.children_of(tree.labelled("New to YAPP?"));
    lines.iter().filter_map(|line| line.label.clone()).collect()
}

#[gpui::test]
fn your_own_new_community_says_how_to_talk_and_find_your_way(cx: &mut TestAppContext) {
    with_both_names(cx, |cx| {
        let mut own = workspace("Home", Role::Owner, &["general", "plans", "hangout"]);
        own.channels[2].medium = ChannelMedium::Voice;
        let ids: Vec<_> = own.channels.iter().map(|c| c.id).collect();
        let mut o = open(cx, vec![own], Vec::new());
        let key = crate::ui::shortcut::spoken("mod-k");
        let find = format!(
            "Find your way. Press {key} and type a person, a channel or what you want to do."
        );
        let talk = "Talk. Voice rooms are in the list, like hangout.";
        assert_eq!(helps(&mut o), [talk, &find]);
        o.shell(|s, _, cx| s.select_channel(ids[1], cx));
        assert!(helps(&mut o).is_empty(), "only in the first channel");
        o.shell(|s, _, cx| s.select_channel(ids[0], cx));
        choose(&mut o, "Search");
        assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Search)));
        o.press("escape");
        choose(&mut o, "Go to hangout");
        assert!(o.shell(|s, _, _| s.channel == Some(ids[2])));
    });
}

#[gpui::test]
fn the_help_goes_with_the_first_message_and_isnt_for_members(cx: &mut TestAppContext) {
    let mut o = open(cx, vec![home(Role::Member, |_| {})], Vec::new());
    assert!(helps(&mut o).is_empty(), "somebody else's community");
    let own = home(Role::Owner, |_| {});
    let said = message(own.channels[0].id, 1, &person("Mira"), "hello");
    let mut o = open(cx, vec![own], vec![said]);
    assert!(helps(&mut o).is_empty(), "something is written");
}

/// In the smallest window all of it can be reached, and nothing is cut at the side.
#[gpui::test]
fn the_help_fits_the_smallest_window(cx: &mut TestAppContext) {
    with_both_names(cx, |cx| {
        let own = home(Role::Owner, |_| {});
        let id = own.id;
        let mut o = open(cx, vec![own], Vec::new());
        o.shell(|s, _, cx| {
            s.client.pretend_may_start_rooms(id);
            cx.notify();
        });
        let wide = px(crate::NARROWEST_WINDOW);
        o.cx.simulate_resize(size(wide, px(400.0)));
        for (button, drawn) in [
            ("Start a voice room", "first-day-talk"),
            ("Search", "first-day-search"),
        ] {
            o.tab_to(button);
            o.cx.run_until_parked();
            let at = o.cx.debug_bounds(drawn).expect("drawn");
            let seen = at.top() >= px(0.0) && at.bottom() <= px(400.0) && at.right() <= wide;
            assert!(seen, "{button}: {at:?}");
        }
    });
}
