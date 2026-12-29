//! The faces in the rail, in the window: what they say, open and offer, and who has them
//! while a hand is on the rail.

use std::time::Duration;

use gpui::{
    Bounds, Focusable as _, Modifiers, MouseButton, MouseExitEvent, Pixels, Point, TestAppContext,
    point, px, size,
};
use yapp_client_core::ConnectionState;
use yapp_client_core::call::YourCamera;
use yapp_domain::{ChannelId, Role};
use yapp_protocol::http::{DirectDto, UserDto};

use crate::a11y_tree::tree;
use crate::person_menu::shell_tests::choose;
use crate::room_row::tests::asked;
use crate::shell_fixture::{Opened, message, open, person, workspace};
use crate::watch_and_talk::tests::{press, seat};

const LIST: &str = "People you talk with";

struct Talks<'a> {
    o: Opened<'a>,
    /// Who you talk with, a conversation each, and how many messages it has.
    all: Vec<(ChannelId, Vec<UserDto>, i64)>,
    said: u64,
}

/// You talked with each of `names` once and read it, the last one last: "Ada Bo" is a group.
fn talks<'a>(cx: &'a mut TestAppContext, names: &[&str]) -> Talks<'a> {
    let mut talks = nothing_held(cx, names, 0);
    for name in names {
        talks.keep_a_message(name);
        talks.read(name);
    }
    talks.are_known();
    talks
}

/// The same just after signing in: the server has `there` messages in each conversation, and
/// this device none.
fn signed_in<'a>(cx: &'a mut TestAppContext, names: &[&str], there: i64) -> Talks<'a> {
    let mut talks = nothing_held(cx, names, there);
    talks.are_known();
    talks
}

fn nothing_held<'a>(cx: &'a mut TestAppContext, names: &[&str], there: i64) -> Talks<'a> {
    let home = workspace("Home", Role::Member, &["general"]);
    let mut o = open(cx, vec![home.clone()], Vec::new());
    o.cx.simulate_resize(size(px(1200.0), px(800.0)));
    let all = names.iter().map(|names| {
        let people = names.split(' ').map(person).collect();
        (ChannelId::new(), people, 0)
    });
    let all: Vec<_> = all.collect();
    let me = o.shell(|s, _, _| s.client.user());
    let directs = all.iter().map(|(id, people, _): &(_, Vec<_>, _)| {
        let members: Vec<_> = people.iter().chain([&me]).collect();
        serde_json::from_value(serde_json::json!({
            "id": id, "members": members, "latest_seq": there,
        }))
        .expect("a conversation")
    });
    let directs: Vec<DirectDto> = directs.collect();
    let kept = o.cache.upsert_directory(vec![home], directs);
    o.rt.block_on(kept).expect("kept");
    Talks { o, all, said: 0 }
}

impl Talks<'_> {
    /// The window hears of the conversations.
    fn are_known(&mut self) {
        self.o.shell(|s, _, cx| {
            s.client.pretend_online();
            s.reload_workspaces();
            cx.notify();
        });
    }

    fn id(&self, name: &str) -> ChannelId {
        let names = |people: &[UserDto]| {
            let names: Vec<_> = people.iter().map(|p| p.display_name.clone()).collect();
            names.join(" ")
        };
        let mut all = self.all.iter();
        all.find(|(_, people, _)| names(people) == name)
            .expect(name)
            .0
    }

    fn keep_a_message(&mut self, name: &str) {
        let id = self.id(name);
        let one = self.all.iter_mut().find(|one| one.0 == id).expect("there");
        one.2 += 1;
        let nth = one.2;
        self.keep_the(nth, name);
    }

    /// The `nth` message of `name` comes, which may leave out some before it.
    fn keep_the(&mut self, nth: i64, name: &str) {
        let id = self.id(name);
        self.said += 1;
        let one = self.all.iter().find(|one| one.0 == id).expect("there");
        let mut said = message(id, nth, &one.1[0], "hello");
        said.created_at += time::Duration::seconds(self.said as i64);
        let kept = self.o.cache.apply_messages(vec![said]);
        self.o.rt.block_on(kept).expect("kept");
    }

    fn read(&mut self, name: &str) {
        let id = self.id(name);
        let client = self.o.shell(|s, _, _| s.client.clone());
        // Nothing hears of it: there's no server.
        let _ = self.o.rt.block_on(client.mark_read(id));
    }

    /// `name` writes to you now.
    fn writes(&mut self, name: &str) {
        self.keep_a_message(name);
        self.hears_of(name);
    }

    /// The window hears that messages of `name` came.
    fn hears_of(&mut self, name: &str) {
        let channel_id = self.id(name);
        let news = yapp_client_core::ClientEvent::MessagesChanged { channel_id };
        self.o.shell(|s, _, cx| s.on_event(Some(news), cx));
    }

    fn wait_a_minute(&mut self) {
        self.o.cx.executor().advance_clock(Duration::from_secs(60));
        self.o.cx.run_until_parked();
    }

    fn connection(&mut self, state: ConnectionState) {
        self.o.shell(|s, _, cx| {
            s.client.pretend_connection(state.clone());
            s.connection_is(state, cx);
            cx.notify();
        });
    }

    fn block(&mut self, name: &str) {
        let id = self.id(name);
        self.o.shell(|s, _, cx| {
            let with = s.directs.iter().find(|d| d.id == id).expect("there");
            s.client.pretend_blocked(with.others[0].id);
            s.on_event(Some(yapp_client_core::ClientEvent::BlocksChanged), cx);
            cx.notify();
        });
    }

    /// The first `many` of those in the conversation with `name` delete their accounts.
    fn are_deleted(&mut self, name: &str, many: usize) {
        let id = self.id(name);
        self.o.shell(|s, _, cx| {
            let with = s.directs.iter_mut().find(|d| d.id == id).expect("there");
            for one in &mut with.others[..many] {
                one.username = "deleted-0123456789abcdef01234567".into();
                one.display_name = "Deleted account".into();
            }
            s.look_who_may_have_a_face();
            cx.notify();
        });
    }

    /// What has the keys, to a screen reader.
    fn keys_on(&mut self) -> Option<String> {
        let tree = tree(self.o.cx);
        let mut nodes = tree.nodes.iter();
        let on = nodes.find(|n| Some(&n.key) == tree.focus.as_ref());
        on.and_then(|n| n.label.clone())
    }

    /// What a screen reader hears of the faces, from the top down.
    fn faces(&mut self) -> Vec<String> {
        let tree = tree(self.o.cx);
        let lists = tree.with_role("List").into_iter();
        let mut list = lists.filter(|n| n.label.as_deref() == Some(LIST));
        let Some(list) = list.next() else {
            return Vec::new();
        };
        let faces = tree.children_of(list).into_iter();
        faces.filter_map(|n| n.label.clone()).collect()
    }

    /// Only their names.
    fn names(&mut self) -> Vec<String> {
        let first = |said: String| said.split(',').next().unwrap_or_default().to_owned();
        self.faces().into_iter().map(first).collect()
    }

    fn at(&mut self, what: &'static str) -> Bounds<Pixels> {
        let at = self.o.cx.debug_bounds(what);
        at.unwrap_or_else(|| panic!("{what} isn't drawn"))
    }

    fn move_to(&mut self, x: f32) {
        let at = point(px(x), px(300.0));
        self.o.cx.simulate_mouse_move(at, None, Modifiers::none());
        self.o.cx.run_until_parked();
    }

    /// The pointer goes there and rests.
    fn point_at(&mut self, at: Point<Pixels>) {
        self.o.cx.simulate_mouse_move(at, None, Modifiers::none());
        self.o.cx.run_until_parked();
    }

    /// You're in a call, with your camera on or not.
    fn in_a_call(&mut self, camera: YourCamera) {
        self.o.shell(|s, _, cx| {
            let (room, me) = (s.workspaces[0].channels[0].id, s.client.user_id());
            s.client
                .pretend_in_call(room, vec![seat(room, me, false)], camera);
            cx.notify();
        });
    }

    fn left_the_call(&mut self) {
        self.o.shell(|s, _, cx| {
            s.client.pretend_left_call();
            cx.notify();
        });
    }

    fn small_window(&mut self, high: f32) {
        self.o.cx.simulate_resize(size(px(700.0), px(high)));
        self.o.cx.run_until_parked();
    }

    fn open_one(&mut self) -> Option<ChannelId> {
        self.o.shell(|s, _, _| s.channel)
    }

    fn right_click(&mut self, what: &'static str) {
        let at = self.at(what).center();
        let (right, none) = (MouseButton::Right, Modifiers::none());
        self.o.cx.simulate_mouse_down(at, right, none);
        self.o.cx.simulate_mouse_up(at, right, none);
        self.o.cx.run_until_parked();
    }

    fn rows(&mut self) -> Vec<String> {
        let tree = tree(self.o.cx);
        let rows = tree.with_role("MenuItem").into_iter();
        rows.filter_map(|n| n.label.clone()).collect()
    }
}

#[gpui::test]
fn those_who_talked_last_are_there_and_one_who_writes_comes_in(cx: &mut TestAppContext) {
    let mut t = talks(cx, &["Ada", "Bo", "Cem", "Dan", "Eve"]);
    assert_eq!(t.names(), ["Bo", "Cem", "Dan", "Eve"], "the last one below");
    let before = t.at("face-Dan");
    t.writes("Ada");
    assert_eq!(t.names(), ["Ada", "Cem", "Dan", "Eve"], "Bo was quietest");
    assert_eq!(t.at("face-Dan"), before);
    let said = t.faces();
    assert!(said[0].ends_with("new messages"), "{said:?}");
    assert!(!said[1].contains("new"), "{said:?}");
    assert!(
        t.o.cx.debug_bounds("row-Bo").is_some(),
        "the sidebar has everyone"
    );
}

#[gpui::test]
fn nobody_comes_while_the_pointer_the_keys_or_a_menu_is_there(cx: &mut TestAppContext) {
    let mut t = talks(cx, &["Ada", "Bo", "Cem", "Dan", "Eve"]);
    t.move_to(20.0);
    t.writes("Ada");
    let as_before = ["Bo", "Cem", "Dan", "Eve"];
    assert_eq!(t.names(), as_before);
    t.move_to(700.0);
    assert_eq!(t.names(), ["Ada", "Cem", "Dan", "Eve"]);

    t.o.tab_to("Workspace Home, open");
    t.writes("Bo");
    assert_eq!(t.names(), ["Ada", "Cem", "Dan", "Eve"], "the keys");
    t.o.shell(|s, window, cx| s.focus_composer(window, cx));
    assert_eq!(t.names(), ["Ada", "Bo", "Dan", "Eve"]);

    t.right_click("face-Dan");
    t.move_to(700.0);
    t.writes("Cem");
    assert_eq!(t.names(), ["Ada", "Bo", "Dan", "Eve"], "its menu");
    t.o.press("escape");
    t.o.shell(|s, window, cx| s.focus_composer(window, cx));
    assert_eq!(t.names(), ["Ada", "Bo", "Cem", "Eve"]);
}

#[gpui::test]
fn a_press_opens_the_conversation_and_tab_reaches_it(cx: &mut TestAppContext) {
    let mut t = talks(cx, &["Ada", "Bo"]);
    let ada = t.id("Ada");
    let at = t.at("face-Ada").center();
    t.o.cx.simulate_click(at, Modifiers::none());
    t.o.cx.run_until_parked();
    assert_eq!(t.o.shell(|s, _, _| s.channel), Some(ada));
    assert!(t.faces()[0].contains("open"), "{:?}", t.faces());
    let bo = t.faces()[1].clone();
    t.o.tab_to(&bo);
    t.o.press("enter");
    let bo = t.id("Bo");
    assert_eq!(t.o.shell(|s, _, _| s.channel), Some(bo));
}

#[gpui::test]
fn keep_here_keeps_the_spot_after_a_restart_too(cx: &mut TestAppContext) {
    let mut t = talks(cx, &["Ada", "Bo", "Cem", "Dan", "Eve"]);
    t.right_click("face-Bo");
    let rows = t.rows();
    assert_eq!(rows[..2], ["Keep here", "Message"]);
    // It lies over the faces, so it says whose it is.
    let (whose, menu) = (t.at("person-menu-0-note"), t.at("person-menu"));
    assert!(whose.top() - menu.top() < px(12.0), "{whose:?} {menu:?}");
    t.o.press("home");
    t.o.press("enter");
    t.move_to(700.0);
    t.o.shell(|s, window, cx| s.focus_composer(window, cx));
    t.writes("Ada");
    assert_eq!(t.names(), ["Bo", "Ada", "Dan", "Eve"], "Cem went");
    t.o.restart();
    assert_eq!(t.names(), ["Bo", "Ada", "Dan", "Eve"]);
    t.o.tab_to("Bo, offline, kept");
    t.o.cx.simulate_keystrokes("shift-f10");
    assert_eq!(t.rows()[0], "Don't keep here");
}

#[gpui::test]
fn a_group_has_one_too_with_its_own_menu(cx: &mut TestAppContext) {
    let mut t = talks(cx, &["Ada", "Bo Cem"]);
    let said = t.faces();
    assert_eq!(said[1], "Bo, Cem, group");
    t.right_click("face-Bo, Cem");
    let rows = t.rows();
    assert_eq!(rows[0], "Keep here");
    assert!(rows[1].starts_with("Mute"), "{rows:?}");
    t.at("group-menu-0-note");
    let menus = tree(t.o.cx).with_role("Menu").len();
    assert_eq!(menus, 1, "not at its row in the sidebar as well");
}

#[gpui::test]
fn a_muted_one_is_quiet_and_a_blocked_one_has_none(cx: &mut TestAppContext) {
    let mut t = talks(cx, &["Ada", "Bo"]);
    t.writes("Ada");
    t.writes("Bo");
    let ada = t.id("Ada");
    t.o.shell(|s, _, cx| {
        let muted = s.directs.iter_mut().find(|d| d.id == ada);
        muted.expect("there").muted = true;
        cx.notify();
    });
    assert!(t.faces()[0].ends_with("muted"));
    assert!(!t.faces()[0].contains("new messages"));
    t.block("Bo");
    assert_eq!(t.names(), ["Ada"]);
}

/// Their menu gives the keys back to the face, which goes.
#[gpui::test]
fn the_keys_go_on_from_the_face_of_whom_you_block(cx: &mut TestAppContext) {
    let mut t = talks(cx, &["Ada", "Bo"]);
    assert_eq!(t.names(), ["Ada", "Bo"]);
    t.o.tab_to("Ada, offline");
    t.block("Ada");
    assert_eq!(t.keys_on().as_deref(), Some("Bo, offline"));
    t.block("Bo");
    let writes = (t.o).shell(|s, window, cx| s.composer.input.focus_handle(cx).is_focused(window));
    assert!(writes, "nobody is left");
}

#[gpui::test]
fn who_waves_does_so_on_their_face(cx: &mut TestAppContext) {
    let mut t = talks(cx, &["Ada", "Bo"]);
    let ada = t.id("Ada");
    t.o.shell(|s, _, cx| {
        let with = s.directs.iter().find(|d| d.id == ada).expect("there");
        s.client.pretend_wave(with.others[0].id);
        cx.notify();
    });
    assert!(t.faces()[0].contains("waves at you"));
    assert!(t.o.cx.debug_bounds("face-waves").is_some());
}

/// The workspaces scroll and the call stays; those who wrote go last.
#[gpui::test]
fn in_a_low_window_there_are_fewer(cx: &mut TestAppContext) {
    let mut t = talks(cx, &["Ada", "Bo", "Cem", "Dan"]);
    t.small_window(400.0);
    assert_eq!(t.names().len(), 4, "no call");
    t.in_a_call(YourCamera::Off);
    assert_eq!(t.names(), ["Bo", "Cem", "Dan"], "Ada was quietest");
    let (faces, call) = (t.at("faces"), t.at("rail-call"));
    assert!(faces.bottom() <= call.top(), "{faces:?} {call:?}");
    assert!(call.bottom() <= px(400.0));
    let new = t.at("new-workspace");
    assert!(new.bottom() <= faces.top(), "{new:?}");
    t.writes("Bo");
    t.writes("Ada");
    assert_eq!(t.names(), ["Ada", "Bo", "Dan"], "Cem has nothing new");
}

/// Its place stays empty under them until the hand has left.
#[gpui::test]
fn a_call_that_ends_moves_no_face_under_a_hand(cx: &mut TestAppContext) {
    let mut t = talks(cx, &["Ada", "Bo", "Cem", "Dan"]);
    t.small_window(400.0);
    t.in_a_call(YourCamera::Off);
    let before = t.at("face-Dan");
    t.point_at(before.center());
    t.left_the_call();
    assert_eq!(t.at("face-Dan"), before);
    assert_eq!(t.names(), ["Bo", "Cem", "Dan"], "nor how many there are");
    t.move_to(400.0);
    assert!(t.at("face-Dan").top() > before.bottom());
    assert_eq!(t.names().len(), 4);

    // The camera is a part of it.
    t.small_window(800.0);
    t.in_a_call(YourCamera::On);
    let before = t.at("face-Dan");
    t.point_at(before.center());
    t.in_a_call(YourCamera::Off);
    assert_eq!(t.at("face-Dan"), before);
    assert!(t.at("rail-call").top() > before.bottom());
}

/// It's there at once, over the faces.
#[gpui::test]
fn a_call_that_starts_moves_no_face_under_a_hand(cx: &mut TestAppContext) {
    let mut t = talks(cx, &["Ada", "Bo", "Cem", "Dan"]);
    for high in [400.0, 800.0] {
        t.small_window(high);
        let before = t.at("face-Dan");
        t.point_at(before.center());
        t.in_a_call(YourCamera::Off);
        assert_eq!(t.at("face-Dan"), before);
        assert_eq!(t.names().len(), 4);
        let call = t.at("rail-call");
        assert!(call.top() >= px(0.0) && call.bottom() <= t.at("faces").top());
        // It ends there: what's over it doesn't come under the hand either.
        t.point_at(call.center());
        let new = t.at("new-workspace");
        t.left_the_call();
        assert_eq!(t.at("new-workspace"), new);
        assert_eq!(t.at("face-Dan"), before);
        t.in_a_call(YourCamera::Off);
        t.move_to(400.0);
        assert!(t.at("faces").bottom() <= t.at("rail-call").top());
        t.left_the_call();
    }
}

#[gpui::test]
fn a_second_press_on_what_went_opens_nobody(cx: &mut TestAppContext) {
    let mut t = talks(cx, &["Ada", "Bo", "Cem", "Dan"]);
    t.small_window(800.0);
    t.in_a_call(YourCamera::Off);
    let there = t.open_one();
    let (leave, room) = (t.at("rail-call-leave"), t.at("rail-call-room"));
    t.point_at(leave.center());
    t.left_the_call();
    for at in [leave, room] {
        press(&mut t.o, at.center(), 2);
        press(&mut t.o, at.center(), 1);
        assert_eq!(t.open_one(), there);
    }
    t.move_to(400.0);

    // The sidebar over the page has the call instead.
    t.in_a_call(YourCamera::Off);
    let before = t.at("face-Dan");
    t.point_at(room.center());
    t.o.lay_sidebar_over();
    assert_eq!(t.at("face-Dan"), before);
    press(&mut t.o, room.center(), 2);
    assert_eq!(t.open_one(), there);
}

#[gpui::test]
fn a_face_takes_no_second_press_of_another_thing(cx: &mut TestAppContext) {
    let mut t = talks(cx, &["Ada", "Bo"]);
    let there = t.open_one();
    let (ada, bo) = (t.at("face-Ada").center(), t.at("face-Bo").center());
    press(&mut t.o, ada, 2);
    press(&mut t.o, ada, 3);
    assert_eq!(t.open_one(), there);
    press(&mut t.o, ada, 1);
    press(&mut t.o, bo, 2);
    assert_eq!(t.open_one(), Some(t.id("Ada")));
    press(&mut t.o, bo, 1);
    press(&mut t.o, bo, 2);
    assert_eq!(t.open_one(), Some(t.id("Bo")));
}

/// A double-click would open your microphone, and the face doesn't say that there's a call.
#[gpui::test]
fn a_double_click_on_a_face_only_opens(cx: &mut TestAppContext) {
    let mut t = talks(cx, &["Ada", "Bo"]);
    let ada = t.id("Ada");
    t.o.shell(|s, _, cx| {
        s.client.pretend_online();
        let with = s.directs.iter().find(|d| d.id == ada).expect("there");
        s.client
            .pretend_voice(vec![seat(ada, with.others[0].id, false)]);
        cx.notify();
    });
    let at = t.at("face-Ada").center();
    press(&mut t.o, at, 1);
    press(&mut t.o, at, 2);
    assert_eq!(t.open_one(), Some(ada));
    assert_eq!(asked(&mut t.o), []);
}

#[gpui::test]
fn a_pointer_that_rests_counts_after_something_lay_over_it(cx: &mut TestAppContext) {
    let mut t = talks(cx, &["Ada", "Bo", "Cem", "Dan", "Eve"]);
    let as_before = ["Bo", "Cem", "Dan", "Eve"];
    let at = t.at("face-Bo").center();
    t.point_at(at);
    t.right_click("face-Bo");
    t.o.press("escape");
    t.o.shell(|s, window, cx| s.focus_composer(window, cx));
    t.writes("Ada");
    assert_eq!(t.names(), as_before, "its menu");
    for _ in 0..2 {
        t.o.shell(|s, window, cx| s.toggle_settings(window, cx));
    }
    t.o.shell(|s, window, cx| s.focus_composer(window, cx));
    t.o.shell(|_, _, cx| cx.notify());
    assert_eq!(t.names(), as_before, "Settings");
    t.o.cx.simulate_event(MouseExitEvent {
        position: at,
        ..Default::default()
    });
    t.o.cx.run_until_parked();
    assert_eq!(t.names(), ["Ada", "Cem", "Dan", "Eve"], "it left");
}

/// The buttons of the call are on the rail too.
#[gpui::test]
fn nobody_comes_while_the_keys_are_on_your_call(cx: &mut TestAppContext) {
    let mut t = talks(cx, &["Ada", "Bo", "Cem", "Dan", "Eve"]);
    t.small_window(800.0);
    t.in_a_call(YourCamera::Off);
    t.o.tab_to("Leave voice");
    t.writes("Ada");
    assert_eq!(t.names(), ["Bo", "Cem", "Dan", "Eve"]);
}

#[gpui::test]
fn a_deleted_account_has_none(cx: &mut TestAppContext) {
    let mut t = talks(cx, &["Ada", "Bo", "Cem Dan"]);
    t.are_deleted("Bo", 1);
    assert_eq!(t.names().len(), 2);
    // A group has one for as long as somebody is left in it.
    t.are_deleted("Cem Dan", 1);
    assert_eq!(t.names().len(), 2);
    t.are_deleted("Cem Dan", 2);
    assert_eq!(t.names(), ["Ada"]);
}

/// Their messages come one conversation after the other.
#[gpui::test]
fn just_signed_in_they_come_once_and_in_order(cx: &mut TestAppContext) {
    let names = ["Ada", "Bo", "Cem", "Dan", "Eve"];
    let mut t = signed_in(cx, &names, 1);
    assert_eq!(t.faces(), [""; 0]);
    for name in &names[..4] {
        t.writes(name);
        assert_eq!(t.faces(), [""; 0]);
    }
    t.writes("Eve");
    assert_eq!(t.names(), ["Bo", "Cem", "Dan", "Eve"]);
}

/// What was written while the app was closed doesn't have them change places one by one.
#[gpui::test]
fn after_a_start_those_from_before_stay_until_it_caught_up(cx: &mut TestAppContext) {
    let mut t = talks(cx, &["Ada", "Bo", "Cem", "Dan", "Eve"]);
    t.o.restart();
    let as_before = ["Bo", "Cem", "Dan", "Eve"];
    t.writes("Ada");
    t.wait_a_minute();
    assert_eq!(t.names(), as_before, "not online yet");
    t.connection(ConnectionState::Online);
    assert_eq!(t.names(), ["Ada", "Cem", "Dan", "Eve"]);
}

/// As after the computer slept.
#[gpui::test]
fn they_stay_until_it_caught_up_each_time_the_connection_was_lost(cx: &mut TestAppContext) {
    let mut t = talks(cx, &["Ada", "Bo", "Cem", "Dan", "Eve"]);
    t.connection(ConnectionState::Online);
    let first = ("Ada", ["Ada", "Cem", "Dan", "Eve"]);
    for (who, now) in [first, ("Bo", ["Ada", "Bo", "Dan", "Eve"])] {
        let shown = t.names();
        t.connection(ConnectionState::Offline { retry_in_ms: 1000 });
        t.wait_a_minute();
        // The newest of theirs is here, and the one before it isn't.
        t.keep_the(3, who);
        t.connection(ConnectionState::Online);
        t.hears_of(who);
        assert_eq!(t.names(), shown);
        t.keep_the(2, who);
        t.hears_of(who);
        assert_eq!(t.names(), now);
    }
}

#[gpui::test]
fn they_dont_wait_for_ever(cx: &mut TestAppContext) {
    let mut t = signed_in(cx, &["Ada", "Bo"], 1);
    t.writes("Ada");
    assert_eq!(t.faces(), [""; 0]);
    t.o.cx.executor().advance_clock(Duration::from_secs(20));
    t.o.cx.run_until_parked();
    assert_eq!(t.names(), ["Bo", "Ada"]);
}

/// They're put in order with each message.
#[gpui::test]
fn thousands_of_conversations_are_in_order_quickly(cx: &mut TestAppContext) {
    let mut t = talks(cx, &["Ada"]);
    t.o.shell(|s, _, _| {
        let one = s.directs[0].clone();
        let with = |id| yapp_client_core::cache::DirectView { id, ..one.clone() };
        const MANY: usize = 16_000;
        s.directs = (0..MANY).map(|_| with(ChannelId::new())).collect();
        // In no order: 7919 is prime.
        let lately = (0..MANY).map(|at| s.directs[at * 7919 % MANY].id);
        let lately: Vec<_> = lately.collect();
        s.faces.talked(lately.clone());
        let began = std::time::Instant::now();
        assert_eq!(s.may_have_a_face(), lately);
        // Looking each one up in a list took seconds.
        let took = began.elapsed();
        assert!(took < Duration::from_millis(500), "{took:?}");
    });
}

#[gpui::test]
fn they_stay_beside_your_settings_and_lead_out_of_them(cx: &mut TestAppContext) {
    let mut t = talks(cx, &["Ada", "Bo"]);
    let ada = t.id("Ada");
    let open = |t: &mut Talks<'_>| t.o.shell(|s, _, _| s.settings_page().is_some());
    t.o.press("cmd-,");
    assert!(open(&mut t));
    assert_eq!(t.names(), ["Ada", "Bo"]);
    let at = t.at("face-Ada").center();
    t.o.cx.simulate_click(at, Modifiers::none());
    t.o.cx.run_until_parked();
    assert!(!open(&mut t));
    assert_eq!(t.open_one(), Some(ada));

    // Their menu too: Bo's card lies over the settings, a message to Bo leaves them.
    t.o.press("cmd-,");
    t.right_click("face-Bo");
    choose(&mut t.o, "View profile");
    assert!(open(&mut t));
    assert!(t.o.shell(|s, _, cx| s.is_open(crate::escape::Layer::ProfileCard, cx)));
    t.o.press("escape");
    assert!(open(&mut t), "one thing per press");
    t.right_click("face-Bo");
    choose(&mut t.o, "Message");
    assert!(!open(&mut t));
}
