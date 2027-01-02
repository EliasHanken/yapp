//! Your place in the window: the way to it and out of it, what's in its sidebar, and what the
//! keys and a screen reader find there.

mod apart;
mod numbers;
mod went;

use gpui::{Bounds, Focusable as _, Modifiers, MouseButton, Pixels, TestAppContext, px, size};
use time::{Duration, OffsetDateTime};
use yapp_client_core::ClientEvent;
use yapp_client_core::call::YourCamera;
use yapp_domain::{ChannelId, Role, Status};
use yapp_protocol::http::{DirectDto, MessageDto, UserDto};
use yapp_protocol::inbox::InboxKind;

use super::few::LISTED;
use crate::a11y_tree;
use crate::activity::tests::item;
use crate::shell::{ModalKind, Shell};
use crate::shell_fixture::{Opened, message, open, person, workspace};
use crate::sidebar::Sits;
use crate::ui::shortcut;

const THERE: &str = "cmd-0";

/// You're in Home's #general, beside Work. Each of `people` has a conversation with you, begun
/// in this order; the last of them talked first, an hour before the next.
fn home<'a>(cx: &'a mut TestAppContext, people: &[UserDto]) -> (Opened<'a>, Vec<ChannelId>) {
    let each: Vec<&[UserDto]> = people.chunks(1).collect();
    home_with(cx, &each)
}

/// The same with conversations of more people: the first of each wrote.
fn home_with<'a>(
    cx: &'a mut TestAppContext,
    conversations: &[&[UserDto]],
) -> (Opened<'a>, Vec<ChannelId>) {
    let both = [
        workspace("Home", Role::Owner, &["general", "plans"]),
        workspace("Work", Role::Member, &["desk"]),
    ];
    let mut o = open(cx, both.to_vec(), Vec::new());
    o.cx.simulate_resize(size(px(1200.0), px(900.0)));
    let me = o.shell(|s, _, _| s.client.user());
    let channels: Vec<ChannelId> = conversations.iter().map(|_| ChannelId::new()).collect();
    let directs: Vec<DirectDto> = (conversations.iter().zip(&channels))
        .map(|(others, id)| {
            let members: Vec<&UserDto> = std::iter::once(&me).chain(*others).collect();
            serde_json::from_value(serde_json::json!({
                "id": id, "members": members, "latest_seq": 1, "last_read_seq": 1,
            }))
            .expect("a conversation")
        })
        .collect();
    let now = OffsetDateTime::now_utc();
    let said: Vec<MessageDto> = (conversations.iter().zip(&channels).zip(1..))
        .map(|((others, id), hours)| MessageDto {
            created_at: now - Duration::hours(hours),
            ..message(*id, 1, &others[0], "hello")
        })
        .collect();
    let cache = o.cache.clone();
    o.rt.block_on(async {
        cache.upsert_directory(both.to_vec(), directs).await?;
        cache.apply_messages(said).await
    })
    .expect("kept");
    let client = o.shell(|s, _, _| s.client.clone());
    o.rt.block_on(client.pretend_inbox(Some(Vec::new())))
        .expect("an empty list kept");
    client.pretend_server_has(true, true);
    o.shell(|s, window, cx| {
        s.on_event(Some(ClientEvent::InboxChanged), cx);
        s.show_friends(true, crate::friends::no_lists(), cx);
        s.reload_workspaces();
        s.focus_composer(window, cx);
        cx.notify();
    });
    (o, channels)
}

fn names<const N: usize>(names: [&str; N]) -> Vec<UserDto> {
    names.map(person).into()
}

/// `from` writes to you in `there`, `ago` ago.
fn writes(o: &mut Opened<'_>, there: ChannelId, from: &UserDto, ago: Duration) {
    let said = MessageDto {
        created_at: OffsetDateTime::now_utc() - ago,
        ..message(there, 2, from, "are you there?")
    };
    o.rt.block_on(o.cache.apply_messages(vec![said]))
        .expect("kept");
    o.shell(|s, _, cx| {
        let news = ClientEvent::MessagesChanged { channel_id: there };
        s.on_event(Some(news), cx);
        cx.notify();
    });
}

fn at(o: &mut Opened<'_>, what: &'static str) -> Bounds<Pixels> {
    o.cx.debug_bounds(what)
        .unwrap_or_else(|| panic!("{what} isn't drawn"))
}

fn drawn(o: &mut Opened<'_>, what: &'static str) -> bool {
    o.cx.debug_bounds(what).is_some()
}

fn click(o: &mut Opened<'_>, what: &'static str) {
    let there = at(o, what).center();
    o.cx.simulate_click(there, Modifiers::none());
    o.cx.run_until_parked();
}

/// Which sidebar is drawn: whether it's your place's.
fn in_your_place(o: &mut Opened<'_>) -> bool {
    let yours = o.shell(|s, _, _| s.in_your_place());
    let sits = o.shell(|s, _, _| s.sidebar_is());
    if sits != Sits::Away {
        assert_eq!(drawn(o, "your-place"), yours);
        assert_eq!(drawn(o, "channels"), !yours);
    }
    yours
}

/// The conversations listed, as a screen reader hears them.
fn listed(o: &mut Opened<'_>) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let rows = tree.with_role("ListItem").into_iter();
    let rows = rows.filter_map(|n| n.label.as_deref()?.strip_prefix("Conversation with "));
    rows.map(|row| row.replace(", Offline", "")).collect()
}

fn keys_on(o: &mut Opened<'_>) -> Option<String> {
    let tree = a11y_tree::tree(o.cx);
    let mut nodes = tree.nodes.iter();
    let on = nodes.find(|n| Some(&n.key) == tree.focus.as_ref());
    on.and_then(|n| n.label.clone())
}

#[gpui::test]
fn home_opens_what_waits_for_you_and_a_community_is_as_you_left_it(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx, &names(["Mira"]));
    assert!(!in_your_place(&mut o));
    let first = at(&mut o, "ws-0").top();
    assert!(at(&mut o, "home").bottom() < first, "over them");
    click(&mut o, "home");
    assert!(in_your_place(&mut o));
    assert!(o.shell(|s, _, _| s.activity_open()));
    a11y_tree::tree(o.cx).labelled("For you, open");

    // The community you were in, though it's the same one still.
    click(&mut o, "ws-0");
    assert!(!in_your_place(&mut o));
    let general = o.shell(|s, _, _| s.workspaces[0].channels[0].id);
    assert_eq!(o.shell(|s, _, _| s.channel), Some(general));
    assert!(!o.shell(|s, _, _| s.page_open()));
}

#[gpui::test]
fn the_keys_go_there_and_to_a_community_and_never_from_under_a_dialog(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx, &names(["Mira"]));
    o.press(THERE);
    assert!(in_your_place(&mut o));
    o.press("cmd-2");
    assert!(!in_your_place(&mut o));
    assert_eq!(o.shell(|s, _, _| s.ws_ix), 1);
    o.shell(|s, window, cx| s.open_saved(window, cx));
    o.press(THERE);
    assert!(!o.shell(|s, _, _| s.in_your_place()));
}

#[gpui::test]
fn the_conversations_there_follow_tab(cx: &mut TestAppContext) {
    let all = (0..12).map(|i| format!("P{i:02}")).collect::<Vec<_>>();
    let all: Vec<_> = all.iter().map(|name| person(name)).collect();
    let (mut o, _) = home(cx, &all);
    o.press(THERE);
    o.cx.simulate_resize(gpui::size(gpui::px(1000.0), gpui::px(320.0)));
    o.cx.run_until_parked();
    let drawn = a11y_tree::tree(o.cx);
    let rows: Vec<_> = o.shell(|s, _, _| {
        let few = s.yours.few.listed.clone();
        let direct = |id| s.directs.iter().find(|d| d.id == id).unwrap().id;
        few.into_iter().map(direct).collect()
    });
    let list = drawn.labelled("Your conversations");
    let names = drawn
        .children_of(list)
        .into_iter()
        .map(|n| n.label.clone().unwrap());
    let rows: Vec<_> = names
        .zip(rows.iter().map(|id| format!("conversation-{id}")))
        .collect();
    crate::reach_tests::tab_shows_each(&mut o, "your-rows", &rows);
}

#[gpui::test]
fn a_page_or_channel_of_a_community_leaves_it(cx: &mut TestAppContext) {
    let (mut o, directs) = home(cx, &names(["Mira"]));
    let client = o.shell(|s, _, _| s.client.clone());
    client.pretend_events(Some(Vec::new()), &[]);
    client.pretend_docs(true);
    o.press(THERE);
    o.shell(|s, window, cx| s.open_events(window, cx));
    assert!(!in_your_place(&mut o), "Events");
    o.press(THERE);
    o.shell(|s, window, cx| s.open_docs(window, cx));
    assert!(!in_your_place(&mut o), "Docs");
    o.press(THERE);
    let plans = o.shell(|s, _, _| s.workspaces[0].channels[1].id);
    o.shell(|s, _, cx| s.select_channel(plans, cx));
    assert!(!in_your_place(&mut o), "a channel");

    // What's yours doesn't, and in a community its sidebar stays, which has them too for now.
    o.press(THERE);
    o.shell(|s, _, cx| s.go_and_read(directs[0], cx));
    assert!(in_your_place(&mut o), "a conversation");
    o.shell(|s, window, cx| s.open_friends(window, cx));
    assert!(in_your_place(&mut o), "Friends");
    o.press("cmd-1");
    o.shell(|s, window, cx| s.open_friends(window, cx));
    assert!(!in_your_place(&mut o), "Friends, from a community");
    o.shell(|s, _, cx| s.go_and_read(directs[0], cx));
    assert!(in_your_place(&mut o), "a conversation, from a community");
}

#[gpui::test]
fn back_from_what_you_opened_there_is_back_there(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let (mut o, _) = home(cx, std::slice::from_ref(&mira));
    let there = o.shell(|s, _, _| s.workspaces[1].channels[0].id);
    let client = o.shell(|s, _, _| s.client.clone());
    let named = message(there, 1, &mira, "@offline look");
    let listed = vec![item(named, InboxKind::Mention)];
    o.rt.block_on(client.pretend_inbox(Some(listed)))
        .expect("kept");
    for yours in [true, false] {
        o.shell(|s, window, cx| {
            s.on_event(Some(ClientEvent::InboxChanged), cx);
            match yours {
                true => s.open_your_place(window, cx),
                false => s.open_activity(window, cx),
            }
            s.keeping_activity(cx, |s, cx| s.select_channel(there, cx));
        });
        assert!(!in_your_place(&mut o));
        let tree = a11y_tree::tree(o.cx);
        assert!(tree.has("Button", "Back to For you"));
        o.shell(|s, window, cx| s.leave_page(window, cx));
        assert!(o.shell(|s, _, _| s.activity_open()));
        assert!(in_your_place(&mut o), "wherever it was opened from");
        o.press("cmd-1");
    }
}

#[gpui::test]
fn home_says_how_much_waits_and_so_does_its_community(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let (mut o, _) = home(cx, std::slice::from_ref(&mira));
    let general = o.shell(|s, _, _| s.workspaces[0].channels[0].id);
    let says = |o: &mut Opened<'_>, what: &str| {
        let tree = a11y_tree::tree(o.cx);
        let buttons = tree.with_role("Button").into_iter();
        let mut buttons = buttons.filter_map(|b| b.label.clone());
        buttons.find(|l| l == what || l.starts_with(&format!("{what}, ")))
    };
    assert_eq!(says(&mut o, "Home").as_deref(), Some("Home"));
    assert!(!drawn(&mut o, "home-number"));

    let client = o.shell(|s, _, _| s.client.clone());
    let kinds = [InboxKind::Mention, InboxKind::Reply];
    let two: Vec<_> = (1..)
        .zip(kinds)
        .map(|(n, kind)| item(message(general, n, &mira, "you there?"), kind))
        .collect();
    o.rt.block_on(client.pretend_inbox(Some(two)))
        .expect("kept");
    o.shell(|s, _, cx| s.on_event(Some(ClientEvent::InboxChanged), cx));
    assert_eq!(
        says(&mut o, "Home").as_deref(),
        Some("Home, 2 waiting for you")
    );
    // A reply too, and also once the channels are read again.
    for _ in 0..2 {
        assert_eq!(
            says(&mut o, "Workspace Home, open").as_deref(),
            Some("Workspace Home, open, 2 for you")
        );
        assert!(drawn(&mut o, "number-on-ws-0") && !drawn(&mut o, "number-on-ws-1"));
        o.shell(|s, _, cx| {
            s.reload_workspaces();
            cx.notify();
        });
    }
    // Also a long one is over the corner, not over the icon, on both.
    for many in [2, 26, 120] {
        o.shell(|s, _, cx| {
            s.activity.pretend_number(many);
            s.workspaces[0].channels[0].mentions = many;
            cx.notify();
        });
        for (number, icon) in [("home-number", "home"), ("number-on-ws-0", "ws-0")] {
            let (number, icon) = (at(&mut o, number), at(&mut o, icon));
            assert!(number.bottom() < icon.center().y, "{many}");
            assert!(number.top() < icon.top(), "{many}");
            assert!(
                number.right() <= px(crate::theme::LAYOUT.rail_width + 2.0),
                "{many}: its edge may go, not its red"
            );
        }
    }
    o.shell(|s, _, _| s.activity.pretend_number(2));
    o.press(THERE);
    assert_eq!(
        says(&mut o, "Home").as_deref(),
        Some("Home, open, 2 waiting for you")
    );
    let tree = a11y_tree::tree(o.cx);
    tree.labelled("For you, open, 2 new");
    let communities = tree.buttons_in("Workspaces");
    assert!(
        !communities.iter().any(|name| name.contains(", open")),
        "{communities:?}"
    );
}

/// Only by what the Friends page knows already.
#[gpui::test]
fn a_community_has_a_speaker_while_a_friend_is_in_a_room_there(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx, &[]);
    let (tom, ada) = (person("Tom"), person("Ada"));
    let lounge = o.shell(|s, _, _| {
        let room = &mut s.workspaces[1].channels[0];
        room.medium = yapp_domain::ChannelMedium::Voice;
        room.id
    });
    let friends = serde_json::json!({
        "friends": [{"user": tom, "since": "2026-01-01T00:00:00Z", "status": "online"}],
        "incoming": [], "outgoing": [], "blocked": [],
    });
    let friends = serde_json::from_value(friends).expect("friends");
    o.shell(|s, _, cx| s.show_friends(true, friends, cx));
    for (who, there) in [(ada, false), (tom, true)] {
        let seat = serde_json::json!({ "user_id": who.id, "channel_id": lounge });
        let seat = serde_json::from_value(seat).expect("a seat");
        o.shell(|s, _, cx| {
            // Who is where is only shown while it's fresh.
            s.client.pretend_online();
            s.client.pretend_voice(vec![seat]);
            cx.notify();
        });
        assert_eq!(drawn(&mut o, "speaker-on-ws-1"), there);
        assert!(!drawn(&mut o, "speaker-on-ws-0"));
        let tree = a11y_tree::tree(o.cx);
        let said = tree.buttons_in("Workspaces")[1].contains("a friend is in a voice room");
        assert_eq!(said, there);
    }
}

#[gpui::test]
fn its_sidebar_has_whats_yours_and_settings_at_the_bottom(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx, &names(["Mira"]));
    let client = o.shell(|s, _, _| s.client.clone());
    client.pretend_thread_follows();
    client.pretend_reminders(Vec::new());
    o.press(THERE);
    let rows = a11y_tree::tree(o.cx).buttons_in("Home");
    let name = o.shell(|s, _, _| s.client.user().display_name);
    assert_eq!(
        rows,
        [
            "Sidebar, shown",
            &format!("Search ({})", shortcut::spoken("mod-k")),
            "For you, open",
            "Friends",
            "Threads",
            "Saved messages",
            "Reminders",
            "New message",
            &format!("{name}, Connecting…. Your profile"),
            "Your status: Offline",
            "Settings",
        ]
    );
    assert_eq!(listed(&mut o), ["Mira"]);
    let settings = at(&mut o, "open-settings");
    assert!(settings.bottom() > px(880.0), "{settings:?}");

    for (row, kind) in [
        ("your-search", ModalKind::Search),
        ("your-threads", ModalKind::Threads),
        ("your-saved", ModalKind::Saved),
        ("your-reminders", ModalKind::Reminders),
        ("new-direct", ModalKind::NewDirect),
        ("open-settings", ModalKind::Settings),
    ] {
        click(&mut o, row);
        assert!(o.shell(|s, _, _| s.modal_is(kind)), "{row}");
        o.shell(|s, window, cx| s.close_modal(window, cx));
        assert!(in_your_place(&mut o), "{row}");
    }
    click(&mut o, "your-friends");
    assert!(o.shell(|s, _, _| s.friends_open()));
    a11y_tree::tree(o.cx).labelled("Friends, open");
}

#[gpui::test]
fn friends_are_one_row_however_many(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx, &names(["Mira"]));
    let friends: Vec<UserDto> = (0..60).map(|n| person(&format!("Friend{n}"))).collect();
    let lists = friends.iter().map(|user| {
        serde_json::json!({"user": user, "since": "2026-01-01T00:00:00Z", "status": "online"})
    });
    let lists = serde_json::json!({
        "friends": lists.collect::<Vec<_>>(), "incoming": [], "outgoing": [], "blocked": [],
    });
    let lists = serde_json::from_value(lists).expect("friends");
    o.press(THERE);
    let before = at(&mut o, "open-settings");
    let rows = a11y_tree::tree(o.cx).buttons_in("Home").len();
    o.shell(|s, _, cx| {
        for (n, friend) in friends.iter().enumerate() {
            let status = match n {
                0..10 => Status::Online,
                10..14 => Status::Idle,
                _ => Status::Offline,
            };
            s.client.pretend_shown(friend.id, status, None);
        }
        s.show_friends(true, lists, cx);
        cx.notify();
    });
    let tree = a11y_tree::tree(o.cx);
    tree.labelled("Friends, 14 online");
    assert_eq!(tree.buttons_in("Home").len(), rows);
    assert_eq!(at(&mut o, "open-settings"), before);
    o.shell(|s, _, cx| {
        s.client.pretend_wave(friends[3].id);
        cx.notify();
    });
    a11y_tree::tree(o.cx).labelled("Friends, 14 online, Friend3 waves");
}

#[gpui::test]
fn who_talked_last_is_listed_and_all_of_them_a_press_away(cx: &mut TestAppContext) {
    let people: Vec<UserDto> = (0..120).map(|n| person(&format!("P{n}"))).collect();
    let (mut o, directs) = home(cx, &people);
    o.press(THERE);
    assert_eq!(listed(&mut o), ["P0", "P1", "P2", "P3", "P4", "P5", "P6"]);

    // Someone else writes: first, and back among the others once you've gone on from there.
    writes(&mut o, directs[30], &people[30], Duration::hours(3));
    assert_eq!(listed(&mut o)[..2], ["P30, 1 unread", "P0"]);
    o.shell(|s, _, cx| s.go_and_read(directs[30], cx));
    o.shell(|s, _, _| {
        let read = s.directs.iter_mut().find(|d| d.id == directs[30]);
        let read = read.expect("there");
        (read.unread, read.waiting) = (0, 0);
    });
    o.shell(|_, _, cx| cx.notify());
    assert_eq!(
        listed(&mut o)[..2],
        ["P30, open", "P0"],
        "it stays under you"
    );
    o.shell(|s, _, cx| s.go_and_read(directs[0], cx));
    let now = listed(&mut o);
    assert_eq!(now[0], "P0, open");
    assert_eq!(now.len(), LISTED);

    let tree = a11y_tree::tree(o.cx);
    tree.labelled("All messages, 120");
    click(&mut o, "all-messages");
    assert_eq!(listed(&mut o).len(), LISTED + 50);
    a11y_tree::tree(o.cx).labelled("Show 50 more");
    o.shell(|s, _, cx| s.show_more_messages(cx));
    assert_eq!(listed(&mut o).len(), LISTED + 100);
    click(&mut o, "all-messages");
    assert_eq!(listed(&mut o).len(), LISTED);
}

#[gpui::test]
fn one_you_pin_stays_near_the_top_also_after_a_restart(cx: &mut TestAppContext) {
    let people: Vec<UserDto> = (0..12).map(|n| person(&format!("P{n}"))).collect();
    let (mut o, _) = home(cx, &people);
    let pin = |o: &mut Opened<'_>| {
        let row = o.cx.debug_bounds("row-P5").expect("listed").center();
        o.cx.simulate_mouse_down(row, MouseButton::Right, Modifiers::none());
        o.cx.run_until_parked();
        let tree = a11y_tree::tree(o.cx);
        let rows = tree.with_role("MenuItem").into_iter();
        rows.filter_map(|n| n.label.clone())
            .collect::<Vec<String>>()
    };
    o.press(THERE);
    let rows = pin(&mut o);
    assert_eq!(rows[0], "Pin conversation");
    o.cx.simulate_keystrokes("home enter");
    o.cx.run_until_parked();
    assert_eq!(listed(&mut o)[..3], ["P5, pinned", "P0", "P1"]);

    // It's written meanwhile, and by the time the app is closed.
    o.restart();
    o.cx.simulate_resize(size(px(1200.0), px(900.0)));
    assert!(
        !in_your_place(&mut o),
        "it starts where others may look with you"
    );
    o.press(THERE);
    assert_eq!(listed(&mut o)[0], "P5, open, pinned");
    assert_eq!(pin(&mut o)[0], "Unpin conversation");
    o.cx.simulate_keystrokes("home enter");
    o.cx.run_until_parked();
    assert_eq!(listed(&mut o)[0], "P0");
}

/// Pin is there for whoever has no right button, on the conversation you're in.
#[gpui::test]
fn the_conversation_youre_in_has_its_menu_on_a_button(cx: &mut TestAppContext) {
    let (mut o, channels) = home(cx, &names(["Ada", "Bo"]));
    o.press(THERE);
    assert!(!drawn(&mut o, "conversation-more"));
    click(&mut o, "row-Bo");
    click(&mut o, "conversation-more");
    let tree = a11y_tree::tree(o.cx);
    tree.labelled("Pin conversation");
    assert_eq!(o.shell(|s, _, _| s.channel), Some(channels[1]));
    // Again closes it.
    click(&mut o, "conversation-more");
    assert!(!a11y_tree::tree(o.cx).has("MenuItem", "Pin conversation"));
}

#[gpui::test]
fn the_next_conversation_is_the_next_one_listed(cx: &mut TestAppContext) {
    let people = names(["Ada", "Ben", "Cleo"]);
    let (mut o, directs) = home(cx, &people);
    o.press(THERE);
    let is_open = |o: &mut Opened<'_>, n: usize| {
        assert_eq!(o.shell(|s, _, _| s.channel), Some(directs[n]));
        assert!(!o.shell(|s, _, _| s.page_open()));
        assert!(in_your_place(o));
    };
    o.press("alt-down");
    is_open(&mut o, 0);
    o.press("alt-down");
    is_open(&mut o, 1);
    o.press("alt-up");
    o.press("alt-up");
    is_open(&mut o, 2);
    o.press(THERE);
    o.press("alt-up");
    is_open(&mut o, 2);

    writes(&mut o, directs[1], &people[1], Duration::minutes(1));
    o.press("alt-shift-down");
    is_open(&mut o, 1);
}

#[gpui::test]
fn in_a_small_window_its_sidebar_lies_over_the_page(cx: &mut TestAppContext) {
    let (mut o, directs) = home(cx, &names(["Mira"]));
    o.cx.simulate_resize(size(px(640.0), px(600.0)));
    o.cx.run_until_parked();
    click(&mut o, "home");
    assert_eq!(o.shell(|s, _, _| s.sidebar_is()), Sits::Away);
    assert!(o.shell(|s, _, _| s.activity_open() && s.in_your_place()));

    // Over the page it stays there as you go between a community and your place.
    o.press("cmd-1");
    click(&mut o, "sidebar-button");
    for icon in ["home", "ws-0", "home"] {
        click(&mut o, icon);
        assert_eq!(o.shell(|s, _, _| s.sidebar_is()), Sits::Over, "{icon}");
        assert_eq!(in_your_place(&mut o), icon == "home");
    }
    assert!(
        keys_on(&mut o).is_some_and(|on| on.starts_with("Home")),
        "not on the page under it"
    );
    click(&mut o, "row-Mira");
    assert_eq!(o.shell(|s, _, _| s.sidebar_is()), Sits::Away);
    assert_eq!(o.shell(|s, _, _| s.channel), Some(directs[0]));
    assert!(o.shell(|s, window, cx| s.composer.input.focus_handle(cx).is_focused(window)));
}

#[gpui::test]
fn home_stays_while_the_communities_scroll(cx: &mut TestAppContext) {
    let many: Vec<_> = (1..=14)
        .map(|n| workspace(&format!("Place {n}"), Role::Member, &["general"]))
        .collect();
    let mut o = open(cx, many, vec![]);
    o.cx.simulate_resize(size(px(700.0), px(400.0)));
    o.cx.run_until_parked();
    let before = at(&mut o, "home");
    o.shell(|s, _, cx| {
        s.switch_workspace(13, cx);
        cx.notify();
    });
    assert_eq!(at(&mut o, "home"), before);
    assert!(at(&mut o, "rail").top() >= before.bottom());
    o.tab_to("Workspace Place 1");
    o.press("shift-tab");
    assert!(keys_on(&mut o).is_some_and(|on| on.starts_with("Home")));
}

#[gpui::test]
fn your_call_is_at_the_bottom_there_too(cx: &mut TestAppContext) {
    let mut o = crate::call_controls::shell_tests::in_call(cx, YourCamera::Off);
    o.cx.simulate_resize(size(px(1200.0), px(900.0)));
    let client = o.shell(|s, _, _| s.client.clone());
    o.rt.block_on(client.pretend_inbox(Some(Vec::new())))
        .expect("kept");
    o.shell(|s, _, cx| s.on_event(Some(ClientEvent::InboxChanged), cx));
    o.press(THERE);
    assert!(in_your_place(&mut o));
    let (call, settings) = (at(&mut o, "your-call"), at(&mut o, "open-settings"));
    assert!(call.bottom() <= settings.top());
    let tree = a11y_tree::tree(o.cx);
    assert!(
        tree.nodes
            .iter()
            .any(|n| n.label.as_deref() == Some("Leave voice"))
    );
}

#[gpui::test]
fn settings_go_over_it_and_lead_back_to_it(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx, &names(["Mira"]));
    o.press(THERE);
    click(&mut o, "open-settings");
    assert!(drawn(&mut o, "settings") && drawn(&mut o, "your-place"));
    o.press("escape");
    assert!(in_your_place(&mut o) && o.shell(|s, _, _| s.activity_open()));
}

#[gpui::test]
fn its_key_leads_out_of_the_settings_and_asks_first_if_something_is_lost(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx, &[]);
    o.press("cmd-1");
    o.press("cmd-,");
    o.press(THERE);
    assert!(!drawn(&mut o, "settings"));
    assert!(in_your_place(&mut o) && o.shell(|s, _, _| s.activity_open()));

    o.press("cmd-1");
    o.press("cmd-,");
    o.shell(|s, _, cx| {
        let settings = s.settings_popup().expect("open");
        settings.update(cx, crate::settings::show_a_secret);
    });
    o.press(THERE);
    a11y_tree::tree(o.cx).one("AlertDialog");
    assert!(drawn(&mut o, "settings"), "not yet");
    assert!(!o.shell(|s, _, _| s.in_your_place()), "not yet");
    o.shell(|s, window, cx| s.answered(crate::confirm::Answer::Yes, window, cx));
    assert!(!drawn(&mut o, "settings"), "left");
    assert!(in_your_place(&mut o), "left");
}

#[gpui::test]
fn a_waiting_update_shows_there(cx: &mut TestAppContext) {
    use crate::updates::testing::{ready, say, start};
    cx.update(start);
    let (mut o, _) = home(cx, &[]);
    o.press(THERE);
    a11y_tree::tree(o.cx).labelled("Settings");
    o.cx.update(|_, cx| say(ready("1.4.0"), cx));
    o.cx.run_until_parked();
    a11y_tree::tree(o.cx).labelled("Settings, an update is waiting");
    assert!(drawn(&mut o, "update-notice"));
}

/// Nothing from before stays over a community without a channel to show.
#[gpui::test]
fn a_community_without_channels_still_takes_the_window(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx, &[]);
    o.shell(|s, _, _| s.workspaces[1].channels.clear());
    for open_page in [Shell::open_activity, Shell::open_requests] {
        o.press(THERE);
        o.shell(open_page);
        assert!(o.shell(|s, _, _| s.page_open() && s.in_your_place()));
        o.shell(|s, _, cx| s.switch_workspace(1, cx));
        assert!(o.shell(|s, _, _| !s.page_open() && !s.in_your_place()));
    }
}

#[gpui::test]
fn search_is_said_with_this_systems_key(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx, &[]);
    o.press(THERE);
    let mut said = Vec::new();
    let all = std::cell::RefCell::new(&mut said);
    shortcut::testing::with_both_names(&mut o, |o| {
        o.shell(|_, _, cx| cx.notify());
        let rows = a11y_tree::tree(o.cx).buttons_in("Home");
        let search = rows.into_iter().find(|row| row.starts_with("Search"));
        all.borrow_mut().extend(search);
    });
    assert_eq!(said, ["Search (Command K)", "Search (Control K)"]);
}
