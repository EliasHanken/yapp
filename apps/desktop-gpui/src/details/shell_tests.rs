//! The panel in the window: what it says of the open channel, and that it keeps still.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{AppContext as _, Modifiers, TestAppContext, VisualTestContext};
use yapp_client_core::cache::DirectView;
use yapp_client_core::files_and_links::{Brought, Find, links};
use yapp_client_core::{ClientEvent, ClientHandle};
use yapp_domain::{ChannelId, ChannelMedium, Role as WorkspaceRole, Seq, Status, UserId};
use yapp_protocol::http::{
    DirectDto, ListChannelMembersResponse, ListWorkspacesResponse, MessageDto, OpenDirectResponse,
    UserDto, VoiceStateDto,
};

use super::ChannelMembers;
use crate::a11y_tree;
use crate::form::testing::{Asked, run_jobs_until, serve};
use crate::room_row::tests::asked;
use crate::shell_fixture::{Opened, message, open, person, workspace};
use crate::ui::cut::testing::fits;
use crate::watch_and_talk::tests::press;

/// The buttons in the panel, as they're read out.
fn buttons(o: &mut Opened<'_>) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let buttons = tree.with_role("Button").into_iter();
    buttons.filter_map(|n| n.label.clone()).collect()
}

fn shows(o: &mut Opened<'_>, start: &str) -> bool {
    buttons(o).iter().any(|b| b.starts_with(start))
}

fn find(m: &MessageDto, what: Brought) -> Find {
    Find {
        message: m.id,
        seq: m.seq.expect("sent"),
        author: m.author.clone(),
        at: m.created_at,
        what,
    }
}

/// #general with three messages, the first pinned, the second with a file, and a lounge.
/// The server answered with those.
fn general(cx: &mut TestAppContext) -> (Opened<'_>, Vec<MessageDto>) {
    let mut home = workspace("Home", WorkspaceRole::Member, &["general", "lounge"]);
    home.channels[1].medium = ChannelMedium::Voice;
    let channel = home.channels[0].id;
    let mira = person("Mira");
    let said: Vec<_> = (1..)
        .zip(["Be kind", "The cover", "Nice"])
        .map(|(n, text)| message(channel, n, &mira, text))
        .collect();
    let mut o = open(cx, vec![home], said.clone());
    o.shell(|s, _, cx| {
        s.left_at.details_open = true;
        s.window_active = true;
        s.client.pretend_files_and_links(true);
        cx.notify();
    });
    o.shell(|s, _, cx| {
        let file = find(&said[1], Brought::File("cover.png".into()));
        s.going_on.pretend(vec![said[0].clone()], vec![file]);
        cx.notify();
    });
    (o, said)
}

/// `message` arrives in the open channel.
fn arrives(o: &mut Opened<'_>, message: MessageDto) {
    let cache = o.cache.clone();
    let channel_id = message.channel_id;
    o.rt.block_on(async { cache.apply_messages(vec![message]).await })
        .expect("kept");
    o.shell(|s, _, cx| s.on_event(Some(ClientEvent::MessagesChanged { channel_id }), cx));
}

#[gpui::test]
fn it_says_whats_pinned_and_what_came_and_leads_there(cx: &mut TestAppContext) {
    let (mut o, _) = general(cx);
    let tree = a11y_tree::tree(o.cx);
    for list in ["Pinned", "Files and links"] {
        assert!(tree.has("List", list), "{list}");
    }
    assert!(shows(&mut o, "Be kind, from Mira"));
    let to_file = buttons(&mut o)
        .into_iter()
        .find(|b| b.starts_with("cover.png, from Mira"))
        .expect("listed");
    o.tab_to(&to_file);
}

#[gpui::test]
fn a_new_link_waits_until_you_ask(cx: &mut TestAppContext) {
    let (mut o, said) = general(cx);
    let mira = said[0].author.clone();
    arrives(&mut o, message(said[0].channel_id, 4, &mira, "just talk"));
    assert!(!shows(&mut o, "Show new"));
    let link = message(said[0].channel_id, 5, &mira, "see https://print.example");
    assert_eq!(links(&link.body).len(), 1);
    arrives(&mut o, link);
    assert!(shows(&mut o, "Show new files and links"));
    assert!(!shows(&mut o, "print.example"), "nothing moved");
    o.tab_to("Show new files and links");
    o.press("enter");
    assert!(!shows(&mut o, "Show new"));
    assert!(shows(&mut o, "cover.png"), "still there while it's asked");
}

#[gpui::test]
fn looking_away_lets_whats_new_in(cx: &mut TestAppContext) {
    let (mut o, said) = general(cx);
    let link = message(said[0].channel_id, 4, &said[0].author, "https://a.example");
    arrives(&mut o, link);
    assert!(o.shell(|s, _, _| s.going_on.newer));
    o.cx.executor().advance_clock(Duration::from_secs(30));
    o.shell(|s, _, cx| {
        s.window_active = false;
        s.look_when_away(cx);
    });
    assert!(!o.shell(|s, _, _| s.going_on.newer), "asked for");
}

/// Each ask reads a good part of the channel on the server.
#[gpui::test]
fn links_coming_while_youre_away_are_asked_for_now_and_then(cx: &mut TestAppContext) {
    let (mut o, said) = general(cx);
    let (channel, mira) = (said[0].channel_id, said[0].author.clone());
    let asks = |o: &mut Opened<'_>| o.shell(|s, _, _| s.going_on.asks());
    let passes = |o: &mut Opened<'_>, seconds| {
        o.cx.executor().advance_clock(Duration::from_secs(seconds));
        o.cx.run_until_parked();
    };
    o.shell(|s, _, _| s.window_active = false);
    let before = asks(&mut o);
    for n in 4..9 {
        arrives(&mut o, message(channel, n, &mira, "https://a.example"));
    }
    passes(&mut o, 29);
    assert_eq!(asks(&mut o), before, "it was asked when the panel opened");
    passes(&mut o, 1);
    assert_eq!(asks(&mut o), before + 1, "once for them all");
    passes(&mut o, 60);
    assert_eq!(asks(&mut o), before + 1, "nothing new");
    arrives(&mut o, message(channel, 9, &mira, "https://b.example"));
    assert_eq!(asks(&mut o), before + 2, "it had rested");
    // Back in front of it, it keeps still.
    arrives(&mut o, message(channel, 10, &mira, "https://c.example"));
    o.shell(|s, _, _| s.window_active = true);
    passes(&mut o, 60);
    assert_eq!(asks(&mut o), before + 2);
    assert!(shows(&mut o, "Show new files and links"));
}

#[gpui::test]
fn whats_deleted_goes_at_once(cx: &mut TestAppContext) {
    let (mut o, said) = general(cx);
    let gone = MessageDto {
        deleted: true,
        body: String::new(),
        rev: 1,
        ..said[1].clone()
    };
    arrives(&mut o, gone);
    assert!(!shows(&mut o, "cover.png"));
    assert!(shows(&mut o, "Be kind"));
}

/// `user` in the call in `lounge`.
fn in_room(lounge: ChannelId, user: UserId) -> VoiceStateDto {
    VoiceStateDto {
        user_id: user,
        channel_id: lounge,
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

/// A room fills up while the pointer happens to be where its Join turns up.
#[gpui::test]
fn a_room_that_comes_alive_isnt_joined_by_accident(cx: &mut TestAppContext) {
    let (mut o, _) = general(cx);
    let lounge = o.shell(|s, _, _| s.workspaces[0].channels[1].id);
    o.shell(|s, _, cx| {
        s.client.pretend_voice(vec![in_room(lounge, UserId::new())]);
        s.on_event(Some(ClientEvent::VoiceChanged), cx);
    });
    let join = o.cx.debug_bounds("details-join").expect("drawn").center();
    o.cx.simulate_click(join, Modifiers::none());
    assert_eq!(asked(&mut o), [], "just turned up");
    o.cx.executor().advance_clock(Duration::from_secs(1));
    o.cx.run_until_parked();
    o.cx.simulate_click(join, Modifiers::none());
    assert_eq!(asked(&mut o), [(lounge, false)]);
}

/// The panel's list of people, on its own.
struct List(ChannelMembers);

/// Who may read a channel changed: those from before show until the new list is here.
#[gpui::test]
fn people_are_asked_for_again_with_the_old_ones_shown(cx: &mut TestAppContext) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let there = Arc::new(Mutex::new(vec![person("Alice"), person("Bob")]));
    let at = there.clone();
    let answer = move |_: Asked| {
        let members = at.lock().unwrap().clone();
        let said = serde_json::to_string(&ListChannelMembersResponse { members }).unwrap();
        async move { (200, said) }
    };
    let within = rt.enter();
    let listener = tokio::net::TcpListener::from_std(listener).unwrap();
    drop(within);
    rt.spawn(serve(listener, answer));
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("c.sqlite3");
    let client = ClientHandle::open_offline_at(&cache, UserId::new(), origin.parse().unwrap());
    let (client, handle, channel) = (
        client.unwrap(),
        crate::job::Jobs::on(rt.handle()),
        ChannelId::new(),
    );
    let cx = cx.add_empty_window();
    let list = cx.new(|_| List(ChannelMembers::default()));
    let names = |cx: &mut VisualTestContext| -> Vec<String> {
        list.update(cx, |list, cx| {
            let people = list.0.get(
                channel,
                &client,
                &handle,
                cx,
                |l| &mut l.0,
                (crate::ahead::Ready::No, None),
            );
            let people = people.value().into_iter().flatten();
            people.map(|p| p.display_name.clone()).collect()
        })
    };
    assert!(names(cx).is_empty());
    assert!(run_jobs_until(&rt, cx, |cx| names(cx) == ["Alice", "Bob"]));
    there.lock().unwrap().pop();
    list.update(cx, |list, _| list.0.may_be_old());
    assert_eq!(names(cx), ["Alice", "Bob"], "until the answer is here");
    assert!(run_jobs_until(&rt, cx, |cx| names(cx) == ["Alice"]));
}

/// Everything the window says, in one line.
fn said(o: &mut Opened<'_>) -> String {
    let tree = a11y_tree::tree(o.cx);
    let labels = tree.nodes.iter().filter_map(|n| n.label.clone());
    labels.collect::<Vec<_>>().join(" | ")
}

fn comes_to_say(o: &mut Opened<'_>, what: &str) {
    let came = run_jobs_until(&o.rt, o.cx, |cx| {
        let tree = a11y_tree::tree(cx);
        let mut labels = tree.nodes.iter().filter_map(|n| n.label.as_deref());
        labels.any(|l| l.contains(what))
    });
    assert!(came, "never said {what}: {}", said(o));
}

/// Who reads a private channel now is only what the server just said: those from before are
/// said to be from before, after a start, after a change and when the server doesn't answer.
#[gpui::test]
fn a_private_channels_old_readers_are_never_said_to_be_todays(cx: &mut TestAppContext) {
    const TODAY: &str = "only the people here can read it";
    const BEFORE: &str = "who could read it when last seen";
    let mut home = workspace("Home", WorkspaceRole::Member, &["plans"]);
    home.channels[0].kind = yapp_domain::ChannelKind::Private;
    let down = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let at = down.clone();
    let members = vec![person("Alice")];
    let list = serde_json::to_vec(&ListChannelMembersResponse { members }).unwrap();
    let mut o = crate::shell_fixture::open_served(cx, vec![home], move |asked: Asked| {
        let works = asked.path.starts_with("/v1/channels/")
            && asked.path.ends_with("/members")
            && !at.load(std::sync::atomic::Ordering::Relaxed);
        let answer = match works {
            true => (200, list.clone()),
            false => (500, b"{}".to_vec()),
        };
        async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            answer
        }
    });
    let is_down = |is| down.store(is, std::sync::atomic::Ordering::Relaxed);
    let look = |o: &mut Opened<'_>| {
        o.shell(|s, _, cx| {
            s.connection_is(yapp_client_core::ConnectionState::Online, cx);
            s.left_at.details_open = true;
            cx.notify();
        })
    };
    look(&mut o);
    assert!(!said(&mut o).contains(TODAY), "nobody is known yet");
    comes_to_say(&mut o, TODAY);

    // A change in who reads it may have come: nobody is today's until the server says so.
    o.shell(|s, _, cx| s.on_event(Some(ClientEvent::ChannelsChanged), cx));
    assert!(!said(&mut o).contains(TODAY), "{}", said(&mut o));
    assert!(said(&mut o).contains(BEFORE), "{}", said(&mut o));
    comes_to_say(&mut o, TODAY);

    is_down(true);
    o.restart();
    look(&mut o);
    assert!(said(&mut o).contains("Alice"), "at once");
    assert!(said(&mut o).contains(BEFORE), "{}", said(&mut o));
    assert!(!said(&mut o).contains(TODAY), "{}", said(&mut o));
    comes_to_say(&mut o, "Couldn't check who can read it now");
    assert!(said(&mut o).contains("Alice") && !said(&mut o).contains(TODAY));

    is_down(false);
    o.shell(|s, _, cx| s.on_event(Some(ClientEvent::ChannelsChanged), cx));
    comes_to_say(&mut o, TODAY);
    assert!(!said(&mut o).contains("Couldn't check"));

    // Without a connection a change isn't heard of.
    let gone = yapp_client_core::ConnectionState::Offline { retry_in_ms: 0 };
    o.shell(|s, _, cx| s.connection_is(gone, cx));
    assert!(said(&mut o).contains(BEFORE), "{}", said(&mut o));
}

/// A conversation of `others` and you, open with its details beside it.
fn conversation(o: &mut Opened<'_>, others: Vec<UserDto>) -> ChannelId {
    let id = ChannelId::new();
    o.shell(|s, _, cx| {
        s.directs = vec![DirectView {
            id,
            others,
            latest_seq: Seq::ZERO,
            unread: 0,
            waiting: 0,
            muted: false,
            muted_until: None,
        }];
        s.select_channel(id, cx);
    });
    id
}

/// Whose card is open.
fn card_of(o: &mut Opened<'_>) -> Option<UserId> {
    o.shell(|s, _, _| s.profile_card.whose())
}

/// A person's first click opens their card beside the panel, so the second finds them too.
#[gpui::test]
fn a_double_click_on_someone_opens_your_messages_with_them(cx: &mut TestAppContext) {
    let (mut o, _) = general(cx);
    let (ann, bob) = (person("Ann"), person("Bob"));
    let group = conversation(&mut o, vec![ann.clone(), bob.clone()]);
    let direct = DirectDto {
        id: ChannelId::new(),
        members: vec![ann.clone()],
        latest_seq: Seq::ZERO,
        last_read_seq: Seq::ZERO,
        muted: false,
        muted_until: None,
    };
    let with_ann = direct.id;
    let made: Arc<Mutex<usize>> = Arc::default();
    let count = made.clone();
    let answer = move |asked: Asked| {
        let direct = direct.clone();
        let said = match asked.method == "POST" {
            true => {
                *count.lock().unwrap() += 1;
                serde_json::to_string(&OpenDirectResponse { direct })
            }
            false => serde_json::to_string(&ListWorkspacesResponse {
                workspaces: Vec::new(),
                direct: vec![direct],
            }),
        };
        async move { (200, said.unwrap()) }
    };
    let listener = o.rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0"));
    let listener = listener.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    o.rt.spawn(serve(listener, answer));
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("c.sqlite3");
    let served = ClientHandle::open_offline_at(&cache, UserId::new(), origin.parse().unwrap());
    let served = served.unwrap();
    let on = |o: &mut Opened<'_>, who: &'static str| o.cx.debug_bounds(who).expect(who).center();
    let to_ann = on(&mut o, "details-person-ann");
    let to_bob = on(&mut o, "details-person-bob");

    // Two people: each click is a first one.
    press(&mut o, to_bob, 1);
    assert_eq!(card_of(&mut o), Some(bob.id));
    press(&mut o, to_ann, 2);
    assert_eq!(card_of(&mut o), Some(ann.id));
    o.cx.simulate_keystrokes("escape");

    press(&mut o, to_ann, 1);
    assert_eq!(card_of(&mut o), Some(ann.id), "at once");
    assert_eq!(on(&mut o, "details-person-ann"), to_ann);
    assert_eq!(o.shell(|s, _, _| s.channel), Some(group));
    o.shell(|s, _, _| s.client = served.clone());
    press(&mut o, to_ann, 2);
    assert_eq!(card_of(&mut o), None);
    press(&mut o, to_ann, 1);
    assert_eq!(card_of(&mut o), Some(ann.id), "a new click is one");
    assert!(o.until(|s| s.channel == Some(with_ann)));
    assert_eq!(*made.lock().unwrap(), 1, "asked once");
}

/// There's no writing to yourself: your own card opens and closes, as before.
#[gpui::test]
fn a_double_click_on_yourself_is_your_card(cx: &mut TestAppContext) {
    let (mut o, _) = general(cx);
    let group = conversation(&mut o, vec![person("Ann"), person("Bob")]);
    let you = o.shell(|s, _, _| s.client.user());
    let at = format!("details-person-{}", you.username);
    let at = o.cx.debug_bounds(at.leak()).expect("listed").center();
    press(&mut o, at, 1);
    assert_eq!(card_of(&mut o), Some(you.id));
    press(&mut o, at, 2);
    assert_eq!(card_of(&mut o), None);
    o.run_jobs();
    assert!(
        o.shell(|s, _, _| s.composer_notice.is_none()),
        "nothing was asked"
    );
    assert_eq!(o.shell(|s, _, _| s.channel), Some(group));
}

/// The keys of the panel's people: `(what has them, the person they're on)`.
fn keys_on(o: &mut Opened<'_>) -> (Option<String>, Option<String>) {
    o.cx.run_until_parked();
    let tree = crate::a11y_tree::tree(o.cx);
    let label = |key: &Option<String>| {
        let on = tree.nodes.iter().find(|n| Some(&n.key) == key.as_ref());
        on.and_then(|n| n.label.clone())
    };
    (label(&tree.focus), label(&tree.active))
}

/// One Tab stop however many they are: the arrows go through them, Tab on to the ⋯ of the one
/// they're on, and the keys stay with that person as others come before them.
#[gpui::test]
fn the_people_are_one_tab_stop(cx: &mut TestAppContext) {
    let (mut o, _) = general(cx);
    let (ann, bob, cat) = (person("Ann"), person("Bob"), person("Cat"));
    let group = conversation(&mut o, vec![bob.clone(), cat.clone()]);
    o.tab_to("People");
    o.cx.simulate_keystrokes("home down");
    let (list, on) = keys_on(&mut o);
    assert_eq!(list.as_deref(), Some("People"));
    let on = on.expect("someone");
    assert!(on.starts_with("Cat (@cat), "), "{on}");
    o.cx.simulate_keystrokes("tab");
    assert_eq!(keys_on(&mut o).0.as_deref(), Some("Actions for Cat"));

    // Somebody who comes before them joins.
    o.shell(|s, _, cx| {
        s.directs[0].others = vec![ann.clone(), bob.clone(), cat.clone()];
        cx.notify();
    });
    assert_eq!(keys_on(&mut o).0.as_deref(), Some("Actions for Cat"));
    o.cx.simulate_keystrokes("up");
    let (list, on) = keys_on(&mut o);
    assert_eq!(list.as_deref(), Some("People"));
    assert!(
        on.is_some_and(|on| on.starts_with("Bob ")),
        "from ⋯ to the row over it"
    );

    // Enter opens their card, and the Menu key their menu.
    o.cx.simulate_keystrokes("enter");
    assert_eq!(card_of(&mut o), Some(bob.id));
    o.cx.simulate_keystrokes("escape shift-f10");
    o.cx.run_until_parked();
    let menu = o.shell(|s, _, _| s.person_menu.target().map(|m| m.user.id));
    assert_eq!(menu, Some(bob.id));
    assert_eq!(o.shell(|s, _, _| s.channel), Some(group));
}

/// Whoever had the keys on their ⋯ left: they aren't on the next one's, to press by mistake.
#[gpui::test]
fn the_next_person_doesnt_get_the_button_of_the_one_who_left(cx: &mut TestAppContext) {
    let (mut o, _) = general(cx);
    let (bob, cat) = (person("Bob"), person("Cat"));
    conversation(&mut o, vec![bob.clone(), cat.clone()]);
    o.tab_to("People");
    o.cx.simulate_keystrokes("home tab");
    assert_eq!(keys_on(&mut o).0.as_deref(), Some("Actions for Bob"));
    o.shell(|s, _, cx| {
        s.directs[0].others = vec![cat.clone()];
        cx.notify();
    });
    let (has, on) = keys_on(&mut o);
    assert_eq!(has.as_deref(), Some("People"));
    assert!(on.is_some_and(|on| on.starts_with("Cat ")));
}

#[gpui::test]
fn the_marks_and_faces_are_cut_out_of_the_panel(cx: &mut TestAppContext) {
    let (mut o, _) = general(cx);
    o.cx.simulate_resize(gpui::size(gpui::px(1400.0), gpui::px(900.0)));
    let (ann, bob) = (person("Ann"), person("Bob"));
    o.shell(|s, _, _| {
        let shown = [(ann.id, Status::Idle), (bob.id, Status::Offline)];
        s.client.pretend_online();
        s.connection = yapp_client_core::ConnectionState::Online;
        s.client.pretend_statuses(&shown);
    });
    conversation(&mut o, vec![ann, bob]);
    o.cx.run_until_parked();
    fits(&mut o, "details-person-ann", 2);
    fits(&mut o, "details-person-bob", 2);
}

#[gpui::test]
fn the_faces_in_a_room_are_cut_out_of_the_panel(cx: &mut TestAppContext) {
    let (mut o, _) = general(cx);
    o.cx.simulate_resize(gpui::size(gpui::px(1400.0), gpui::px(900.0)));
    let people = [person("Ann"), person("Bob")];
    let client = o.shell(|s, _, _| s.client.clone());
    o.rt.block_on(client.pretend_people(people.to_vec()))
        .expect("kept");
    o.shell(|s, _, cx| {
        let lounge = s.workspaces[0].channels[1].id;
        let seats = people.map(|person| in_room(lounge, person.id));
        s.client.pretend_online();
        s.connection = yapp_client_core::ConnectionState::Online;
        s.client.pretend_voice(seats.into());
        s.on_event(Some(ClientEvent::VoiceChanged), cx);
    });
    o.cx.run_until_parked();
    fits(&mut o, "details-room", 2);
}
