//! A community's sidebar has only what's the community's: where the rest went, that you're
//! told so once, and what Home says of it.

use gpui::point;
use yapp_client_core::IncomingCall;
use yapp_domain::UserId;

use super::super::hint::{Hint, Told};
use super::went::{listed as in_the_list, tell};
use super::*;
use crate::composer::ComposeTarget;
use crate::updates;

fn buttons(o: &mut Opened<'_>) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let buttons = tree.with_role("Button").into_iter();
    buttons.filter_map(|b| b.label.clone()).collect()
}

/// The hint is as in the app that starts with its data in `dir`, where tests have it over.
fn as_in_the_app(o: &mut Opened<'_>, dir: &tempfile::TempDir) {
    let told = Told::in_dir(dir.path());
    o.shell(|s, _, cx| {
        s.window_active = true;
        s.yours.hint = Hint::of(&told);
        s.yours.told = told;
        cx.notify();
    });
    o.cx.run_until_parked();
}

#[gpui::test]
fn a_communitys_sidebar_has_nothing_of_yours(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx, &names(["Mira", "Ola"]));
    let client = o.shell(|s, _, _| s.client.clone());
    client.pretend_thread_follows();
    client.pretend_reminders(Vec::new());
    let here = buttons(&mut o);
    assert!(here.iter().any(|b| b.starts_with("Search (")), "{here:#?}");
    for gone in [
        "For you",
        "Friends",
        "Threads",
        "Saved messages",
        "Reminders",
        "New message",
        "Conversation with Mira",
    ] {
        assert!(!here.iter().any(|b| b.starts_with(gone)), "{gone}");
    }
    // All of them are one press away.
    click(&mut o, "home");
    let there = a11y_tree::tree(o.cx).buttons_in("Home");
    for row in [
        "For you",
        "Friends",
        "Threads",
        "Saved messages",
        "Reminders",
        "New message",
    ] {
        assert!(
            there.iter().any(|b| b.starts_with(row)),
            "{row}: {there:#?}"
        );
    }
    assert_eq!(listed(&mut o), ["Mira", "Ola"]);
}

/// From ⌘K, a card or a notification too.
#[gpui::test]
fn a_conversation_is_in_your_place_wherever_you_open_it_from(cx: &mut TestAppContext) {
    let (mut o, there) = home(cx, &names(["Mira"]));
    assert!(!in_your_place(&mut o));
    o.shell(|s, _, cx| s.select_channel(there[0], cx));
    assert!(in_your_place(&mut o));
    o.press("cmd-1");
    assert!(!in_your_place(&mut o));
}

/// You're in "New" too, which has no channel: Home has another #general than before.
fn beside_a_new_one(o: &mut Opened<'_>, mira: ChannelId) {
    let me = o.shell(|s, _, _| s.client.user());
    let both = vec![
        workspace("Home", Role::Owner, &["general"]),
        workspace("New", Role::Owner, &[]),
    ];
    let with = serde_json::from_value(serde_json::json!({
        "id": mira, "members": [me, person("Mira")], "latest_seq": 1, "last_read_seq": 1,
    }));
    let directs = vec![with.expect("a conversation")];
    o.rt.block_on(o.cache.upsert_directory(both, directs))
        .expect("kept");
    tell(o, ClientEvent::ChannelsChanged);
}

/// Its owner has to get in to make the first channel.
#[gpui::test]
fn a_community_without_a_channel_opens_from_a_conversation(cx: &mut TestAppContext) {
    let (mut o, there) = home(cx, &names(["Mira"]));
    beside_a_new_one(&mut o, there[0]);
    o.shell(|s, _, cx| s.select_channel(there[0], cx));
    assert!(in_your_place(&mut o));
    o.press("cmd-2");
    assert!(!in_your_place(&mut o));
    assert!(drawn(&mut o, "new-channel") && drawn(&mut o, "workspace-name"));
    assert_eq!(o.shell(|s, _, _| s.channel), None);
    // News of any community leaves you there, and its first channel opens.
    tell(&mut o, ClientEvent::ChannelsChanged);
    assert_eq!(o.shell(|s, _, _| (s.channel, s.ws_ix)), (None, 1));
    let mut all = o.shell(|s, _, _| s.workspaces.clone());
    let first = all[0].channels.pop().expect("Home's channel");
    let first = yapp_client_core::cache::ChannelSummary {
        id: ChannelId::new(),
        ..first
    };
    all[1].channels.push(first.clone());
    let opens = o.shell(move |s, _, _| {
        s.workspaces = all;
        s.channel_by_itself()
    });
    assert_eq!(opens, Some((1, first.id)));
    // And the conversation again.
    o.shell(|s, _, cx| s.select_channel(there[0], cx));
    assert!(in_your_place(&mut o));
}

/// Half a message in the open channel: words, a file, and which message it answers.
fn write_half(o: &mut Opened<'_>, file: &std::path::Path) {
    std::fs::write(file, "tea").expect("written");
    o.shell(|s, window, cx| {
        s.focus_composer(window, cx);
        let row = s.list.as_mut().and_then(|list| list.row(0));
        s.start_reply(ComposeTarget::Channel, &row.expect("a message"), window, cx);
        s.add_files(ComposeTarget::Channel, [file.to_owned()], cx);
    });
    assert!(o.until(|s| s.composer.model().attachments().len() == 1));
    o.cx.simulate_input("half a thought");
    assert_eq!(half(o), ("half a thought".to_owned(), true, 1));
}

/// What's in the message box: its words, whether it answers something, and its files.
fn half(o: &mut Opened<'_>) -> (String, bool, usize) {
    o.shell(|s, _, cx| {
        let composer = &s.composer;
        (
            composer.input.read(cx).text().to_owned(),
            composer.replying_to().is_some(),
            composer.model().attachments().len(),
        )
    })
}

/// Without For you, friends and requests.
fn an_older_server(o: &mut Opened<'_>) {
    let client = o.shell(|s, _, _| s.client.clone());
    o.rt.block_on(client.pretend_inbox(None)).expect("none");
    client.pretend_server_has(false, false);
    o.shell(|s, _, cx| {
        s.show_friends(false, crate::friends::no_lists(), cx);
        s.on_event(Some(ClientEvent::InboxChanged), cx);
    });
}

/// Long enough for what you typed to be saved.
fn a_while(o: &mut Opened<'_>) {
    o.cx.executor()
        .advance_clock(std::time::Duration::from_secs(3));
    o.run_jobs();
}

#[gpui::test]
fn half_a_message_waits_while_no_channel_is_on_screen(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a folder");
    let nothing = (String::new(), false, 0);
    for (saved, through_home) in [(false, false), (true, false), (false, true), (true, true)] {
        let (mut o, there) = home(cx, &names(["Mira"]));
        beside_a_new_one(&mut o, there[0]);
        o.shell(|s, _, cx| s.select_channel(there[0], cx));
        write_half(&mut o, &folder.path().join("list.txt"));
        if saved {
            a_while(&mut o);
        }
        o.press("cmd-2");
        assert_eq!(o.shell(|s, _, _| s.channel), None);
        assert_eq!(half(&mut o), nothing);
        if through_home {
            o.press("cmd-1");
            assert!(o.shell(|s, _, _| s.channel).is_some_and(|c| c != there[0]));
            assert_eq!(half(&mut o), nothing);
        }
        if saved {
            a_while(&mut o);
        }
        o.shell(|s, _, cx| s.select_channel(there[0], cx));
        let back = ("half a thought".to_owned(), true, 1);
        assert_eq!(half(&mut o), back, "saved: {saved}, Home: {through_home}");
    }
}

/// An older server, where your place has nothing to open: the channel goes off the screen.
#[gpui::test]
fn half_a_message_waits_while_your_place_is_empty(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a folder");
    for saved in [false, true] {
        let (mut o, _) = home(cx, &[]);
        let general = o.shell(|s, _, _| s.channel).expect("#general");
        writes(&mut o, general, &person("Kai"), Duration::minutes(1));
        an_older_server(&mut o);
        write_half(&mut o, &folder.path().join("list.txt"));
        if saved {
            a_while(&mut o);
        }
        o.press(THERE);
        assert_eq!(o.shell(|s, _, _| s.channel), None);
        o.press("cmd-1");
        assert_eq!(o.shell(|s, _, _| s.channel), Some(general));
        let back = ("half a thought".to_owned(), true, 1);
        assert_eq!(half(&mut o), back, "saved: {saved}");
    }
}

#[gpui::test]
fn youre_told_once_where_they_went(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("a folder");
    let (mut o, _) = home(cx, &names(["Mira"]));
    o.shell(|s, window, cx| s.focus_composer(window, cx));
    as_in_the_app(&mut o, &dir);
    assert!(drawn(&mut o, "your-place-hint"));
    let says = "Your friends and messages are in Home. ";
    let tree = a11y_tree::tree(o.cx);
    let said = tree.with_role("Status").into_iter();
    let mut said = said.filter_map(|n| n.label.clone());
    assert!(said.any(|s| s.starts_with(says)));
    // It takes no keys.
    o.cx.simulate_input("hi");
    assert_eq!(
        o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned()),
        "hi"
    );
    // A dialog has it away, and gives it back.
    o.shell(|s, window, cx| s.toggle_search(window, cx));
    assert!(!drawn(&mut o, "your-place-hint"));
    o.shell(|s, window, cx| s.toggle_search(window, cx));
    assert!(drawn(&mut o, "your-place-hint"));

    click(&mut o, "hint-close");
    assert!(!drawn(&mut o, "your-place-hint"));
    // Nor in the next start, whoever is signed in: it's the device that knows.
    as_in_the_app(&mut o, &dir);
    assert!(!drawn(&mut o, "your-place-hint"));
}

/// In a small window the card of a call lies where the hint does.
#[gpui::test]
fn the_hint_waits_while_somebody_calls(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("a folder");
    let (mut o, there) = home(cx, &names(["Mira"]));
    let ring = |o: &mut Opened<'_>, calls: Vec<IncomingCall>| {
        o.shell(|s, _, cx| {
            s.client.pretend_rings(calls);
            cx.notify();
        });
        o.cx.run_until_parked();
    };
    let call = IncomingCall {
        channel: there[0],
        from: UserId::new(),
        since: OffsetDateTime::UNIX_EPOCH,
    };
    ring(&mut o, vec![call]);
    as_in_the_app(&mut o, &dir);
    assert!(!drawn(&mut o, "your-place-hint"));
    ring(&mut o, Vec::new());
    assert!(drawn(&mut o, "your-place-hint"));
    ring(&mut o, vec![call]);
    assert!(!drawn(&mut o, "your-place-hint"));
    ring(&mut o, Vec::new());
    assert!(drawn(&mut o, "your-place-hint"));
}

#[gpui::test]
fn the_hint_leads_there_and_isnt_needed_by_who_went_alone(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("a folder");
    let (mut o, _) = home(cx, &names(["Mira"]));
    as_in_the_app(&mut o, &dir);
    click(&mut o, "hint-show");
    assert!(in_your_place(&mut o) && !drawn(&mut o, "your-place-hint"));
    o.press("cmd-1");
    assert!(!drawn(&mut o, "your-place-hint"));
}

#[gpui::test]
fn who_went_there_first_isnt_told(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("a folder");
    let (mut o, _) = home(cx, &names(["Mira"]));
    o.press(THERE);
    as_in_the_app(&mut o, &dir);
    o.press("cmd-1");
    assert!(!in_your_place(&mut o) && !drawn(&mut o, "your-place-hint"));
}

/// The number is what For you has. What else waits there is a dot, or nobody would know.
#[gpui::test]
fn home_has_a_dot_for_what_has_no_number(cx: &mut TestAppContext) {
    let people = names(["Mira"]);
    let (mut o, _) = home(cx, &people);
    let new = |o: &mut Opened<'_>| {
        let named = buttons(o).into_iter().find(|b| b.starts_with("Home"));
        let dot = drawn(o, "home-dot");
        assert_eq!(dot, named.expect("Home").contains("something new"));
        dot
    };
    assert!(!new(&mut o));
    let friend = serde_json::json!({
        "friends": [{"user": people[0], "since": "2026-01-01T00:00:00Z", "status": "online"}],
        "incoming": [], "outgoing": [],
    });
    let lists = serde_json::from_value(friend).expect("lists");
    o.shell(|s, _, cx| {
        s.show_friends(true, lists, cx);
        s.client.pretend_wave(people[0].id);
        cx.notify();
    });
    assert!(new(&mut o), "Mira waves");
}

/// For you lists the two conversations and not the group, which is red in Home all the same.
#[gpui::test]
fn a_group_counts_on_home_with_the_conversations(cx: &mut TestAppContext) {
    let people = names(["Mira", "Ola"]);
    let (mut o, there) = home(cx, &people);
    writes(&mut o, there[0], &people[0], Duration::minutes(1));
    writes(&mut o, there[1], &people[1], Duration::minutes(2));
    in_the_list(&mut o, 2);
    let on_home = |o: &mut Opened<'_>| {
        let named = buttons(o).into_iter().find(|b| b.starts_with("Home"));
        named.expect("Home")
    };
    let says = on_home(&mut o);
    assert!(says.ends_with("2 waiting for you"), "{says}");
    assert!(drawn(&mut o, "home-number") && !drawn(&mut o, "home-dot"));
    let group = |unread, muted| {
        move |s: &mut Shell, _: &mut gpui::Window, cx: &mut gpui::Context<Shell>| {
            let mut group = s.directs[0].clone();
            group.id = ChannelId::new();
            group.others.push(person("Kai"));
            (group.unread, group.muted) = (unread, muted);
            s.directs.truncate(2);
            s.directs.push(group);
            cx.notify();
        }
    };
    o.shell(group(3, true));
    let says = on_home(&mut o);
    assert!(says.ends_with("2 waiting for you"), "muted: {says}");
    o.shell(group(3, false));
    let says = on_home(&mut o);
    assert!(says.ends_with("3 waiting for you"), "{says}");
}

#[gpui::test]
fn home_has_a_dot_for_a_waiting_update(cx: &mut TestAppContext) {
    use updates::testing::{ready, say, start};
    cx.update(start);
    let (mut o, _) = home(cx, &[]);
    assert!(!drawn(&mut o, "home-dot"));
    o.cx.update(|_, cx| say(ready("1.4.0"), cx));
    o.cx.run_until_parked();
    assert!(drawn(&mut o, "home-dot"));
}

/// An older server and nobody yet: Settings and New message are only there.
#[gpui::test]
fn your_place_opens_with_nothing_in_it(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx, &[]);
    an_older_server(&mut o);
    o.press(THERE);
    assert_eq!(o.shell(|s, _, _| s.channel), None);
    tell(&mut o, ClientEvent::ChannelsChanged);
    assert_eq!(o.shell(|s, _, _| s.channel), None, "you're still there");
    assert!(in_your_place(&mut o));
    assert!(drawn(&mut o, "open-settings") && drawn(&mut o, "new-direct"));
    o.press("cmd-1");
    assert!(!in_your_place(&mut o));
}

/// Its menu is the one place for that, so the name says when something waits there.
#[gpui::test]
fn whoever_runs_a_community_has_that_first_in_the_menu_of_its_name(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx, &[]);
    let first = |o: &mut Opened<'_>| {
        click(o, "workspace-name");
        a11y_tree::tree(o.cx).with_role("MenuItem")[0].label.clone()
    };
    assert!(!buttons(&mut o).iter().any(|b| b.contains("Home settings")));
    assert!(!drawn(&mut o, "reports-waiting"));
    o.shell(|s, _, cx| {
        let home = s.workspaces[0].id;
        s.client.pretend_open_reports(home, 2);
        cx.notify();
    });
    assert!(drawn(&mut o, "reports-waiting"));
    a11y_tree::tree(o.cx).labelled("Home, workspace menu, 2 reports waiting");
    let run = first(&mut o).expect("a name");
    assert!(run.starts_with("Home settings…"), "{run}");
    o.press("home");
    o.press("enter");
    assert!(o.shell(|s, _, _| s.has_dialog()));
    let dialog = a11y_tree::tree(o.cx);
    let named = |n: &a11y_tree::A11yNode| {
        let label = n.label.as_deref();
        label.is_some_and(|l| l.starts_with("Home settings, "))
    };
    assert!(dialog.nodes.iter().any(named), "as the row says");
    o.press("escape");
    // In Work you're a member.
    o.press("cmd-2");
    assert_eq!(first(&mut o).as_deref(), Some("Members"));
    let rows = a11y_tree::tree(o.cx);
    let runs =
        |n: &&a11y_tree::A11yNode| n.label.as_deref().is_some_and(|l| l.contains("settings"));
    assert_eq!(
        rows.with_role("MenuItem").into_iter().filter(runs).count(),
        0
    );
}

/// It's to be read and pressed, so what pointing at a community opens beside the rail goes
/// under it.
#[gpui::test]
fn a_communitys_card_doesnt_lie_over_the_hint(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("a folder");
    let (mut o, _) = home(cx, &[]);
    o.cx.simulate_resize(size(px(crate::NARROWEST_WINDOW), px(600.0)));
    as_in_the_app(&mut o, &dir);
    let card = |o: &mut Opened<'_>| {
        o.cx.simulate_mouse_move(point(px(500.0), px(500.0)), None, Modifiers::none());
        let icon = o.cx.debug_bounds("ws-0").expect("Home's icon");
        (o.cx).simulate_mouse_move(icon.center(), None, Modifiers::none());
        let rested = std::time::Duration::from_millis(510);
        o.cx.executor().advance_clock(rested);
        o.cx.run_until_parked();
        (icon, o.cx.debug_bounds("pointed-card").expect("open"))
    };
    let (_, under) = card(&mut o);
    let hint = o.cx.debug_bounds("your-place-hint").expect("told");
    assert!(!under.intersects(&hint), "{under:?} over {hint:?}");
    click(&mut o, "hint-close");
    let (icon, beside) = card(&mut o);
    assert!((beside.top() - icon.top()).abs() < px(4.0), "level with it");
}
