use std::sync::{Arc, Mutex};

use gpui::{Bounds, Modifiers, MouseButton, MouseExitEvent, Pixels, TestAppContext, size};
use serde_json::json;
use yapp_client_core::ClientEvent;
use yapp_client_core::cache::Timeline;
use yapp_client_core::call::YourCamera;
use yapp_domain::{ChannelId, ChannelMedium, Presence, Role, Status, UserId};
use yapp_protocol::http::{MessageDto, VoiceStateDto, WorkspaceDto};

use super::*;
use crate::a11y_tree;
use crate::call_controls::shell_tests::in_call;
use crate::form::testing::{Asked, run_jobs_until};
use crate::room_row::tests::seat;
use crate::shell::ModalKind;
use crate::shell_fixture::{Opened, message, open_served, person, seq, workspace};

mod by_keys;

/// Who the server says is in each workspace; one it doesn't know fails.
#[derive(Clone, Default)]
struct Server(Arc<Mutex<Told>>);

#[derive(Default)]
struct Told {
    members: HashMap<String, Vec<UserDto>>,
    /// The workspaces asked about, in order.
    asked: Vec<String>,
    under_way: usize,
    most: usize,
    /// It doesn't answer.
    hangs: bool,
}

impl Server {
    fn hangs(&self, hangs: bool) {
        self.0.lock().unwrap().hangs = hangs;
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap().asked)
    }

    fn answer(&self, path: &str) -> (u16, Vec<u8>) {
        let place = path.split('/').nth(3).unwrap_or_default();
        let told = self.0.lock().unwrap();
        let Some(people) = told.members.get(place) else {
            return (500, b"{}".to_vec());
        };
        let members: Vec<_> = (people.iter())
            .map(|user| json!({ "user": user, "role": "member" }))
            .collect();
        (200, json!({ "members": members }).to_string().into_bytes())
    }
}

struct Here<'a> {
    o: Opened<'a>,
    server: Server,
    places: Vec<WorkspaceId>,
}

/// These workspaces, connected, with nobody online or in voice yet, and the pointer elsewhere.
fn here(cx: &mut TestAppContext, places: Vec<WorkspaceDto>) -> Here<'_> {
    let ids = places.iter().map(|w| w.id).collect();
    let server = Server::default();
    let at = server.clone();
    let mut o = open_served(cx, places, move |request: Asked| {
        let at = at.clone();
        async move {
            let members = request.path.ends_with("/members");
            if members && request.path.contains("/workspaces/") {
                let place = request.path.split('/').nth(3).unwrap_or_default();
                let mut told = at.0.lock().unwrap();
                told.asked.push(place.to_owned());
                told.under_way += 1;
                told.most = told.most.max(told.under_way);
            } else {
                return (500, b"{}".to_vec());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
            while at.0.lock().unwrap().hangs {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            at.0.lock().unwrap().under_way -= 1;
            at.answer(&request.path)
        }
    });
    o.bring_to_front();
    o.shell(|s, _, cx| {
        s.client.pretend_online();
        s.client.pretend_statuses(&[]);
        s.client.pretend_voice(vec![]);
        cx.notify();
    });
    Here {
        o,
        server,
        places: ids,
    }
}

/// Two workspaces, and those in the second.
fn two<'a>(cx: &'a mut TestAppContext, people: &[UserDto]) -> Here<'a> {
    let both = ["Home", "Work"].map(|name| workspace(name, Role::Member, &["general", "news"]));
    let h = here(cx, both.into());
    h.there(1, people);
    h
}

fn sit(user: UserId, room: ChannelId) -> VoiceStateDto {
    VoiceStateDto {
        user_id: user,
        ..seat(room, None)
    }
}

impl Here<'_> {
    /// The `n`th workspace has `people` in it.
    fn there(&self, n: usize, people: &[UserDto]) {
        let place = self.places[n].to_string();
        let mut told = self.server.0.lock().unwrap();
        told.members.insert(place, people.to_vec());
    }

    fn online(&mut self, people: &[UserDto]) {
        let shown: Vec<_> = people.iter().map(|u| (u.id, Status::Online)).collect();
        self.o.shell(|s, _, cx| {
            s.client.pretend_statuses(&shown);
            cx.notify();
        });
    }

    /// These messages came.
    fn arrived(&mut self, messages: Vec<MessageDto>) {
        let cache = self.o.cache.clone();
        (self.o.rt.block_on(cache.apply_messages(messages))).expect("kept");
        self.o.shell(|s, _, cx| {
            s.reload_workspaces();
            cx.notify();
        });
    }

    fn tell(&mut self, news: ClientEvent) {
        self.o.shell(|s, _, cx| {
            s.on_event(Some(news), cx);
            cx.notify();
        });
        self.o.cx.run_until_parked();
    }

    fn me(&mut self) -> UserDto {
        self.o.shell(|s, _, _| s.client.user())
    }

    fn move_to(&mut self, at: gpui::Point<Pixels>) {
        (self.o.cx).simulate_mouse_move(at, None, Modifiers::none());
        self.o.cx.run_until_parked();
    }

    /// The pointer, on the `n`th icon, goes out over the window's edge.
    fn leave_window(&mut self, n: usize) {
        let position = self.icon(n).center();
        self.o.cx.simulate_event(MouseExitEvent {
            position,
            pressed_button: None,
            modifiers: Modifiers::none(),
        });
        self.o.cx.run_until_parked();
    }

    fn bounds(&mut self, what: String) -> Option<Bounds<Pixels>> {
        self.o.cx.debug_bounds(what.leak())
    }

    fn icon(&mut self, n: usize) -> Bounds<Pixels> {
        self.bounds(format!("ws-{n}")).expect("its icon")
    }

    fn after(&mut self, ms: u64) {
        let executor = self.o.cx.executor();
        executor.advance_clock(Duration::from_millis(ms));
        self.o.cx.run_until_parked();
    }

    /// The pointer rests on the `n`th icon until the server has answered and the card is open.
    fn point_at(&mut self, n: usize) {
        let at = self.icon(n).center();
        self.move_to(at);
        self.after(130);
        self.answered();
        self.after(400);
        assert!(self.card().is_some(), "it's open");
    }

    /// Whatever was asked is answered.
    fn answered(&mut self) {
        let shell = self.o.shell.clone();
        assert!(run_jobs_until(&self.o.rt, self.o.cx, |cx| {
            shell.read_with(cx, |s, _| s.pointed.asking.is_none())
        }));
    }

    fn card(&mut self) -> Option<Bounds<Pixels>> {
        self.bounds("pointed-card".into())
    }

    fn says(&mut self, words: &str) -> bool {
        self.bounds(format!("pointed: {words}")).is_some()
    }

    /// The lines of the open card.
    fn lines(&mut self) -> Vec<String> {
        self.o.shell(|s, _, cx| {
            let keyed = s.pointed.keyed.as_ref().map(|keyed| keyed.card.clone());
            let card = keyed.or_else(|| s.pointed.card.as_ref()?.upgrade());
            let card = card.expect("a card").read(cx);
            let rooms = card.rooms.iter();
            (card.online.iter().map(Online::says))
                .chain(rooms.map(|r| format!("{} in {}", r.who(), r.name)))
                .chain(card.unread.says())
                .collect()
        })
    }
}

#[test]
fn a_count_never_stands_for_one_alone() {
    assert_eq!(few(0, 4), (0, 0));
    assert_eq!(few(4, 4), (4, 0));
    assert_eq!(few(5, 4), (3, 2));
    assert_eq!(few(7, 4), (3, 4), "three faces and +4");
}

#[test]
fn a_room_names_a_few_and_counts_the_rest() {
    let who = |people, named: &[&str]| {
        let named = named.iter().map(|n| (*n).to_owned()).collect();
        let name = "Helpdesk".to_owned();
        Room {
            name,
            people,
            named,
        }
        .who()
    };
    assert_eq!(who(1, &["Ida"]), "Ida");
    assert_eq!(who(2, &["Ida", "Lise"]), "Ida and Lise");
    assert_eq!(who(3, &["You", "Ida", "Lise"]), "You, Ida and Lise");
    assert_eq!(who(5, &["Ida", "Lise", "Ola"]), "Ida, Lise and 3 others");
    assert_eq!(who(2, &["Ida"]), "Ida and 1 other", "one we can't name");
    assert_eq!(who(1, &[]), "1 person");
    assert_eq!(who(9, &[]), "9 people");
}

#[test]
fn unread_is_said_as_the_sidebar_counts_it() {
    let says = |channels, for_you, more_for_you| {
        let unread = Unread {
            channels,
            for_you,
            more_for_you,
            ..Unread::default()
        };
        unread.says()
    };
    assert_eq!(says(0, 0, false), None);
    let said = |c, m, more| says(c, m, more).expect("said");
    assert_eq!(said(1, 0, false), "Unread in 1 channel");
    assert_eq!(said(2, 0, true), "Unread in 2 channels");
    assert_eq!(said(1, 1, false), "1 for you, unread in 1 channel");
    assert_eq!(said(2, 3, false), "3 for you, unread in 2 channels");
    assert_eq!(
        said(2, 3, true),
        "3+ for you, unread in 2 channels",
        "when this device hasn't all that's new"
    );
    assert_eq!(said(2, 1, true), "1+ for you, unread in 2 channels");
    assert_eq!(said(2, 400, true), "99+ for you, unread in 2 channels");
}

#[gpui::test]
fn pointing_at_a_workspace_says_what_goes_on_there(cx: &mut TestAppContext) {
    let people = ["Ida", "Lise", "Per", "Ola", "Mira", "Tom", "Jon"].map(person);
    let mut work = workspace("Work", Role::Member, &["general", "news", "Helpdesk"]);
    work.channels[2].medium = ChannelMedium::Voice;
    let helpdesk = work.channels[2].id;
    let said = [
        message(work.channels[0].id, 1, &people[0], "hello"),
        message(work.channels[1].id, 1, &people[0], "news"),
    ];
    for channel in &mut work.channels[..2] {
        channel.latest_seq = seq(1);
    }
    let mut h = here(
        cx,
        vec![workspace("Home", Role::Member, &["general"]), work],
    );
    h.there(1, &people);
    h.online(&people);
    let cache = h.o.cache.clone();
    (h.o.rt.block_on(cache.apply_messages(said.into()))).expect("kept");
    let client = h.o.shell(|s, _, _| s.client.clone());
    (h.o.rt.block_on(client.pretend_people(people.to_vec()))).expect("kept");
    let seats = vec![sit(people[0].id, helpdesk)];
    h.o.shell(|s, _, cx| {
        s.client.pretend_voice(seats);
        s.reload_workspaces();
        cx.notify();
    });

    h.point_at(1);
    assert_eq!(
        h.lines(),
        ["7 online", "Ida in Helpdesk", "Unread in 2 channels"]
    );
    for words in ["7 online", "Ida", "in Helpdesk", "Unread in 2 channels"] {
        assert!(h.says(words), "{words} is drawn");
    }
    let keys =
        h.o.shell(|_, _, _| shortcut::label(crate::keys::WORKSPACE.keys[1]));
    assert!(h.bounds(format!("keys: {keys}")).is_some(), "its shortcut");
    let (icon, card) = (h.icon(1), h.card().expect("open"));
    assert!(card.left() >= icon.right(), "beside the rail");
    assert!((card.top() - icon.top()).abs() < px(4.0), "level with it");
}

#[gpui::test]
fn it_opens_as_other_tooltips_do_goes_at_once_and_is_the_only_one(cx: &mut TestAppContext) {
    let mut h = two(cx, &[]);
    let (first, second) = (h.icon(0).center(), h.icon(1).center());
    h.move_to(first);
    h.after(440);
    assert!(h.card().is_none(), "too soon");
    h.after(20);
    let on_first = h.card().expect("open");
    h.move_to(second);
    let on_second = h.card().expect("the next at once");
    assert!(on_second.top() > on_first.top());
    h.move_to(point(px(400.0), px(300.0)));
    assert!(h.card().is_none(), "it went at once");
    h.after(1000);
    h.move_to(first);
    h.after(440);
    assert!(h.card().is_none(), "as the first");
}

/// The rail is at the window's edge, and GPUI closes no tooltip as the pointer goes out there.
#[gpui::test]
fn it_goes_as_the_pointer_leaves_the_window(cx: &mut TestAppContext) {
    let mut h = two(cx, &[]);
    h.point_at(1);
    h.leave_window(1);
    assert!(h.card().is_none());
    h.o.shell(|_, _, cx| cx.notify());
    assert!(h.card().is_none(), "nor does the next draw bring it back");
    let there = h.icon(1).center();
    h.move_to(there + point(px(1.0), px(0.0)));
    assert!(h.card().is_some(), "the pointer does");
}

/// GPUI keeps it, so it would read all there is again with each draw.
#[gpui::test]
fn a_hidden_card_reads_nothing(cx: &mut TestAppContext) {
    let ida = person("Ida");
    let mut h = two(cx, std::slice::from_ref(&ida));
    h.point_at(1);
    assert_eq!(h.lines(), ["Nobody else online"]);
    h.leave_window(1);
    h.online(std::slice::from_ref(&ida));
    assert_eq!(h.lines(), ["Nobody else online"], "as it was");
}

#[gpui::test]
fn it_goes_as_you_go_to_another_window(cx: &mut TestAppContext) {
    let mut h = two(cx, &[]);
    h.point_at(1);
    for in_front in [false, true] {
        h.o.shell(|s, _, cx| {
            s.window_active = in_front;
            cx.notify();
        });
        assert_eq!(h.card().is_some(), in_front, "the pointer is there still");
    }
    h.o.cx.deactivate_window();
    h.o.cx.run_until_parked();
    assert!(h.card().is_none());
}

#[gpui::test]
fn it_goes_as_the_settings_open(cx: &mut TestAppContext) {
    let mut h = two(cx, &[]);
    h.point_at(1);
    // As from the menu bar: a key would have closed it.
    h.o.shell(|s, window, cx| s.toggle_settings(window, cx));
    h.o.cx.run_until_parked();
    assert!(h.o.shell(|s, _, _| s.modal_is(ModalKind::Settings)));
    assert!(h.card().is_none(), "nothing lies over them");
}

#[gpui::test]
fn it_gives_way_to_the_calls_menu(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    o.bring_to_front();
    let button = o.cx.debug_bounds("voice-bar-0").expect("the microphone");
    let (at, none) = (button.center(), Modifiers::none());
    o.cx.simulate_mouse_down(at, MouseButton::Right, none);
    o.cx.simulate_mouse_up(at, MouseButton::Right, none);
    o.cx.run_until_parked();
    let icon = o.cx.debug_bounds("ws-0").expect("its icon").center();
    o.cx.simulate_mouse_move(icon, None, none);
    o.cx.executor().advance_clock(Duration::from_millis(510));
    o.cx.run_until_parked();
    let open = o.shell(|s, _, _| s.call_bar.menu.open_for());
    assert!(open.is_some(), "it's open still");
    assert!(o.cx.debug_bounds("pointed-card").is_none());
}

#[gpui::test]
fn it_never_takes_the_keys_and_gives_way_to_a_menu(cx: &mut TestAppContext) {
    let mut h = two(cx, &[]);
    let before = h.o.cx.update(|window, cx| window.focused(cx));
    h.point_at(1);
    assert_eq!(h.o.cx.update(|window, cx| window.focused(cx)), before);
    let at = h.icon(1).center();
    let none = Modifiers::none();
    h.o.cx.simulate_mouse_down(at, MouseButton::Right, none);
    h.o.cx.simulate_mouse_up(at, MouseButton::Right, none);
    h.o.cx.run_until_parked();
    h.move_to(at + point(px(1.0), px(0.0)));
    h.after(600);
    assert!(a11y_tree::tree(h.o.cx).has("Menu", "Work"), "it's open");
    assert!(h.card().is_none(), "nothing lies over the menu");
}

#[gpui::test]
fn who_is_there_is_asked_once_and_not_for_an_icon_passed(cx: &mut TestAppContext) {
    let ida = person("Ida");
    let mut h = two(cx, std::slice::from_ref(&ida));
    h.there(0, std::slice::from_ref(&ida));
    let (home, work) = (h.places[0].to_string(), h.places[1].to_string());
    let (first, second) = (h.icon(0).center(), h.icon(1).center());
    h.move_to(first);
    h.after(50);
    h.move_to(second);
    h.after(130);
    h.answered();
    assert_eq!(h.server.asked(), [work.as_str()], "only where it rested");
    for _ in 0..2 {
        h.move_to(point(px(400.0), px(300.0)));
        h.point_at(1);
    }
    assert_eq!(h.server.asked(), [""; 0], "remembered");
    h.after(31_000);
    h.move_to(point(px(400.0), px(300.0)));
    h.point_at(1);
    assert_eq!(h.server.asked(), [work.as_str()], "for a while");

    // On to another while the first is on its way: one after the other.
    h.after(31_000);
    h.move_to(first);
    h.after(130);
    h.move_to(second);
    h.after(130);
    h.answered();
    assert_eq!(h.server.asked(), [home, work]);
    assert_eq!(h.server.0.lock().unwrap().most, 1);
}

#[gpui::test]
fn it_keeps_its_size_as_the_answer_comes(cx: &mut TestAppContext) {
    let ida = person("Ida");
    let mut h = two(cx, std::slice::from_ref(&ida));
    h.online(std::slice::from_ref(&ida));
    let at = h.icon(1).center();
    h.move_to(at);
    h.after(130);
    h.after(400);
    let before = h.card().expect("open before the answer");
    assert!(h.bounds("pointed-coming".into()).is_some());
    assert_eq!(h.lines(), [""; 0], "no number that isn't known");
    h.answered();
    assert!(h.says("1 online"));
    assert_eq!(h.card().expect("open"), before);
}

#[gpui::test]
fn what_couldnt_be_had_is_left_out(cx: &mut TestAppContext) {
    let mut h = two(cx, &[]);
    h.server.0.lock().unwrap().members.clear();
    h.point_at(1);
    assert_eq!(h.lines(), [""; 0]);
    assert!(h.bounds("pointed-coming".into()).is_none(), "nor awaited");
}

/// Nothing asks again by itself while the pointer stays, so nothing says it's on its way.
#[gpui::test]
fn what_couldnt_be_had_isnt_awaited_later_either(cx: &mut TestAppContext) {
    let ida = person("Ida");
    let mut h = two(cx, std::slice::from_ref(&ida));
    h.online(std::slice::from_ref(&ida));
    let there = std::mem::take(&mut h.server.0.lock().unwrap().members);
    h.point_at(1);
    h.after(31_000);
    h.o.shell(|_, _, cx| cx.notify());
    assert!(h.card().is_some());
    assert!(h.bounds("pointed-coming".into()).is_none(), "nobody asked");
    // Something changes there, and it's asked for again.
    h.server.asked();
    h.server.0.lock().unwrap().members = there;
    h.tell(ClientEvent::PresenceChanged);
    h.answered();
    assert_eq!(h.server.asked().len(), 1);
    assert_eq!(h.lines(), ["1 online"]);
}

/// The pointer rests there while YAPP connects again.
#[gpui::test]
fn who_is_there_is_asked_once_its_connected_again(cx: &mut TestAppContext) {
    let ida = person("Ida");
    let mut h = two(cx, std::slice::from_ref(&ida));
    h.o.shell(|s, _, cx| {
        s.client.pretend_presence_unknown();
        cx.notify();
    });
    h.point_at(1);
    assert_eq!(h.server.asked(), [""; 0]);
    h.online(std::slice::from_ref(&ida));
    h.tell(ClientEvent::PresenceChanged);
    h.answered();
    assert_eq!(h.server.asked().len(), 1);
    assert_eq!(h.lines(), ["1 online"]);
    assert!(h.bounds("pointed-coming".into()).is_none());
}

#[gpui::test]
fn whoever_was_removed_goes_from_the_open_card_too(cx: &mut TestAppContext) {
    let people = ["Ida", "Lise"].map(person);
    let mut h = two(cx, &people);
    h.online(&people);
    h.point_at(1);
    assert_eq!(h.lines(), ["2 online"]);
    h.there(1, &people[..1]);
    h.tell(ClientEvent::ChannelsChanged);
    h.answered();
    assert_eq!(h.lines(), ["1 online"]);
    // And an answer from before that isn't kept.
    h.server.asked();
    h.tell(ClientEvent::ChannelsChanged);
    h.tell(ClientEvent::ChannelsChanged);
    h.answered();
    assert_eq!(h.server.asked().len(), 2);
}

/// The server is slow to say who's left: they aren't shown until it does.
#[gpui::test]
fn whoever_was_removed_goes_though_the_answer_hangs(cx: &mut TestAppContext) {
    let people = ["Ida", "Lise"].map(person);
    let mut h = two(cx, &people);
    h.online(&people);
    h.point_at(1);
    let open = h.card().expect("open");
    h.server.hangs(true);
    h.there(1, &people[..1]);
    h.tell(ClientEvent::ChannelsChanged);
    assert_eq!(h.lines(), ["2 online"], "no flicker if it's quick");
    h.after(1_100);
    assert_eq!(h.lines(), [""; 0]);
    assert!(h.bounds("pointed-coming".into()).is_some());
    assert_eq!(h.card(), Some(open), "it keeps its size");
    h.server.hangs(false);
    h.answered();
    assert_eq!(h.lines(), ["1 online"]);
}

#[gpui::test]
fn what_isnt_known_yet_isnt_shown_as_nobody(cx: &mut TestAppContext) {
    let ida = person("Ida");
    let mut work = workspace("Work", Role::Member, &["general"]);
    work.channels[0].latest_seq = seq(1);
    let hello = message(work.channels[0].id, 1, &ida, "hello");
    let mut h = here(cx, vec![work]);
    h.arrived(vec![hello]);
    h.there(0, &[ida]);
    // Connected, and neither statuses nor seats are in.
    h.o.shell(|s, _, cx| {
        s.client.pretend_presence_unknown();
        s.client.pretend_voice_unknown();
        cx.notify();
    });
    h.point_at(0);
    assert_eq!(h.lines(), ["Unread in 1 channel"]);
    assert_eq!(h.server.asked(), [""; 0], "it would say nothing");
}

/// Just after connecting, the server has more than has come.
#[gpui::test]
fn while_messages_are_on_their_way_there_may_be_more(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let mut work = workspace("Work", Role::Member, &["general", "news"]);
    for channel in &mut work.channels {
        channel.latest_seq = seq(1);
    }
    let ids: Vec<_> = work.channels.iter().map(|c| c.id).collect();
    let mut h = here(cx, vec![work]);
    let hello = format!("hello @{}", h.me().username);
    h.point_at(0);
    let unread = |h: &mut Here<'_>| h.lines().pop();
    assert_eq!(unread(&mut h), None, "nothing it could say");
    h.arrived(vec![message(ids[0], 1, &mira, &hello)]);
    assert_eq!(
        unread(&mut h).as_deref(),
        Some("1+ for you, unread in 1+ channels")
    );
    h.arrived(vec![message(ids[1], 1, &mira, "news")]);
    assert_eq!(
        unread(&mut h).as_deref(),
        Some("1 for you, unread in 2 channels")
    );
}

/// The server lists all that's for you, so the number is as sure as the one on the icon.
#[gpui::test]
fn with_the_list_of_whats_for_you_the_number_is_sure(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let mut work = workspace("Work", Role::Member, &["general"]);
    work.channels[0].latest_seq = seq(300);
    let general = work.channels[0].id;
    let mut h = here(cx, vec![work]);
    let hello = format!("hello @{}", h.me().username);
    let last = message(general, 300, &mira, &hello);
    // Only the newest are here.
    let page =
        h.o.cache
            .adopt_latest_page(Timeline::Channel(general), vec![last.clone()]);
    h.o.rt.block_on(page).expect("kept");
    h.arrived(vec![]);
    h.point_at(0);
    let says = |h: &mut Here<'_>| h.lines().pop().expect("unread");
    assert_eq!(says(&mut h), "1+ for you, unread in 1 channel");
    let listed = json!([{ "message": last, "kind": "mention", "since": "2026-01-01T00:00:00Z", "seen": false }]);
    let listed = serde_json::from_value(listed).expect("a list");
    let client = h.o.shell(|s, _, _| s.client.clone());
    (h.o.rt.block_on(client.pretend_inbox(Some(listed)))).expect("kept");
    h.tell(ClientEvent::InboxChanged);
    assert_eq!(says(&mut h), "1 for you, unread in 1 channel");
}

#[gpui::test]
fn nobody_else_online_is_said_so(cx: &mut TestAppContext) {
    let (ida, bot) = (
        person("Ida"),
        UserDto {
            bot: true,
            ..person("Helper")
        },
    );
    let mut h = two(cx, &[]);
    let me = h.me();
    h.there(1, &[me, ida, bot.clone()]);
    h.online(&[bot]);
    h.point_at(1);
    assert_eq!(h.lines(), ["Only you online"], "an app isn't somebody");
    // As others see you, so it says the same as the list of people.
    h.o.shell(|s, _, cx| {
        s.client.pretend_my_status(Presence::Invisible, None);
        cx.notify();
    });
    assert_eq!(h.lines(), ["Nobody else online"]);
}

#[gpui::test]
fn whoever_you_blocked_is_neither_counted_as_online_nor_named(cx: &mut TestAppContext) {
    let people = ["Ida", "Bo"].map(person);
    let mut work = workspace("Work", Role::Member, &["general", "Helpdesk"]);
    work.channels[1].medium = ChannelMedium::Voice;
    let helpdesk = work.channels[1].id;
    let mut h = here(cx, vec![work]);
    h.there(0, &people);
    h.online(&people);
    let client = h.o.shell(|s, _, _| s.client.clone());
    (h.o.rt.block_on(client.pretend_people(people.to_vec()))).expect("kept");
    let seats = people.each_ref().map(|u| sit(u.id, helpdesk));
    h.o.shell(|s, _, cx| {
        s.client.pretend_blocked(people[1].id);
        s.client.pretend_voice(seats.into());
        cx.notify();
    });
    h.point_at(0);
    assert_eq!(h.lines(), ["1 online", "Ida and 1 other in Helpdesk"]);
}

/// The server tells nobody of a room they can't read. Were it to, or were the room lost a
/// moment ago, it still isn't one of the workspace's channels here.
#[gpui::test]
fn a_room_you_cant_see_isnt_there(cx: &mut TestAppContext) {
    let mut h = two(cx, &[]);
    h.o.shell(|s, _, cx| {
        let hidden = seat(ChannelId::new(), None);
        s.client.pretend_voice(vec![hidden]);
        cx.notify();
    });
    h.point_at(1);
    assert_eq!(h.lines(), ["Nobody else online"]);
    a11y_tree::tree(h.o.cx).labelled("Workspace Work");
}

#[gpui::test]
fn a_muted_channel_counts_only_with_something_for_you(cx: &mut TestAppContext) {
    let mut work = workspace("Work", Role::Member, &["general", "news"]);
    for channel in &mut work.channels {
        (channel.latest_seq, channel.muted) = (seq(1), true);
    }
    let ids: Vec<_> = work.channels.iter().map(|c| c.id).collect();
    let mut h = here(cx, vec![work]);
    let me = h.me().username;
    let mira = person("Mira");
    let said = vec![
        message(ids[0], 1, &mira, "hello"),
        message(ids[1], 1, &mira, &format!("hello @{me}")),
    ];
    let cache = h.o.cache.clone();
    (h.o.rt.block_on(cache.apply_messages(said))).expect("kept");
    h.o.shell(|s, _, cx| {
        s.reload_workspaces();
        cx.notify();
    });
    h.point_at(0);
    let lines = h.lines();
    assert_eq!(
        lines.last().map(String::as_str),
        Some("1 for you, unread in 1 channel")
    );
}

#[gpui::test]
fn offline_it_has_the_name_alone(cx: &mut TestAppContext) {
    let mut work = workspace("Work", Role::Member, &["general"]);
    work.channels[0].latest_seq = seq(3);
    let mut o = crate::shell_fixture::open(cx, vec![work], vec![]);
    o.bring_to_front();
    let icon = o.cx.debug_bounds("ws-0").expect("its icon").center();
    (o.cx).simulate_mouse_move(icon, None, Modifiers::none());
    o.cx.executor().advance_clock(Duration::from_millis(510));
    o.cx.run_until_parked();
    let mut h = Here {
        o,
        server: Server::default(),
        places: vec![],
    };
    assert!(h.card().is_some());
    assert_eq!(h.lines(), [""; 0]);
    assert!(h.bounds("pointed-coming".into()).is_none());
}

#[gpui::test]
fn it_stays_in_a_small_window_whatever_the_name(cx: &mut TestAppContext) {
    let long = "The Society for Slow Boats and Everything That Floats ".repeat(2);
    let mut places: Vec<_> = (1..=4)
        .map(|n| workspace(&format!("Place {n}"), Role::Member, &["general"]))
        .collect();
    let mut last = workspace(long.trim(), Role::Member, &["a", "b", "c", "d", "e"]);
    for room in &mut last.channels {
        room.medium = ChannelMedium::Voice;
        room.name = "a-room-with-quite-a-long-name-for-a-room".into();
    }
    let rooms: Vec<_> = last.channels.iter().map(|c| c.id).collect();
    places.push(last);
    let mut h = here(cx, places);
    let people: Vec<_> = (0..9)
        .map(|n| person(&format!("Bartholomew Montgomery {n}")))
        .collect();
    h.there(4, &people);
    h.online(&people);
    let seats = rooms.iter().map(|room| seat(*room, None)).collect();
    h.o.shell(|s, _, cx| {
        s.client.pretend_voice(seats);
        cx.notify();
    });
    let window = size(px(crate::NARROWEST_WINDOW), px(300.0));
    h.o.cx.simulate_resize(window);
    h.o.cx.run_until_parked();
    h.point_at(4);
    let card = h.card().expect("open");
    assert!(card.top() >= px(0.0) && card.bottom() <= window.height);
    assert!(card.left() >= px(0.0) && card.right() <= window.width);
    assert!(h.says("and 3 more voice rooms"));
    for words in ["1 person", "9 online"] {
        let line = h.bounds(format!("pointed: {words}")).expect(words);
        assert!(line.right() <= card.right(), "{words} stays in the card");
    }
}

#[gpui::test]
fn what_changes_there_shows_while_its_open(cx: &mut TestAppContext) {
    let people = ["Ida", "Lise"].map(person);
    let mut h = two(cx, &people);
    h.online(&people[..1]);
    h.point_at(1);
    assert_eq!(h.lines(), ["1 online"]);
    h.o.shell(|s, _, cx| {
        s.client.pretend_shown(people[1].id, Status::Idle, None);
        s.on_event(Some(ClientEvent::PresenceChanged), cx);
    });
    assert_eq!(h.lines(), ["2 online"]);
    assert!(h.says("2 online"));
}

#[gpui::test]
fn a_screen_reader_hears_how_many_are_in_voice(cx: &mut TestAppContext) {
    let mut work = workspace("Work", Role::Member, &["general", "Helpdesk"]);
    work.channels[1].medium = ChannelMedium::Voice;
    let helpdesk = work.channels[1].id;
    let mut h = here(
        cx,
        vec![workspace("Home", Role::Member, &["general"]), work],
    );
    a11y_tree::tree(h.o.cx).labelled("Workspace Work");
    h.o.shell(|s, _, cx| {
        let seats = vec![seat(helpdesk, None), seat(helpdesk, None)];
        s.client.pretend_voice(seats);
        cx.notify();
    });
    let tree = a11y_tree::tree(h.o.cx);
    tree.labelled("Workspace Work, 2 in voice");
    tree.labelled("Workspace Home, open");
}

/// The icon has a speaker then, and says so: not also how many.
#[gpui::test]
fn a_friend_in_voice_is_said_once(cx: &mut TestAppContext) {
    let mut work = workspace("Work", Role::Member, &["Helpdesk"]);
    work.channels[0].medium = ChannelMedium::Voice;
    let (helpdesk, tom) = (work.channels[0].id, person("Tom"));
    let mut h = here(
        cx,
        vec![workspace("Home", Role::Member, &["general"]), work],
    );
    let friends = json!({
        "friends": [{"user": tom, "since": "2026-01-01T00:00:00Z", "status": "online"}],
        "incoming": [], "outgoing": [], "blocked": [],
    });
    let friends = serde_json::from_value(friends).expect("friends");
    h.o.shell(|s, _, cx| {
        s.show_friends(true, friends, cx);
        s.client.pretend_voice(vec![sit(tom.id, helpdesk)]);
        cx.notify();
    });
    let tree = a11y_tree::tree(h.o.cx);
    tree.labelled("Workspace Work, a friend is in a voice room");
}

#[gpui::test]
fn signing_out_forgets_who_was_there(cx: &mut TestAppContext) {
    let ida = person("Ida");
    let mut h = two(cx, &[ida]);
    h.point_at(1);
    h.o.shell(|s, _, cx| {
        assert!(!s.pointed.came.is_empty());
        s.end_session(None, cx);
        assert!(s.pointed.came.is_empty());
    });
}

/// Home, over the workspaces, is no workspace: it says its name and its keys.
#[gpui::test]
fn home_has_a_plain_tooltip(cx: &mut TestAppContext) {
    let mut h = two(cx, &[]);
    let home = h.bounds("home".into()).expect("Home").center();
    h.move_to(home);
    h.after(510);
    assert!(h.bounds("tooltip: Home".into()).is_some());
    assert!(h.card().is_none());
    let first = h.icon(0).center();
    h.move_to(first);
    h.after(510);
    assert!(h.bounds("tooltip: Home".into()).is_none());
    assert!(h.card().is_some(), "the first workspace has it");
}
