//! The faces in the rail, in the window: what they say, open and offer, and who has them
//! while a hand is on the rail.

use gpui::{Bounds, Modifiers, MouseButton, Pixels, TestAppContext, point, px, size};
use yapp_domain::{ChannelId, Role};
use yapp_protocol::http::{DirectDto, UserDto};

use crate::a11y_tree::tree;
use crate::shell_fixture::{Opened, message, open, person, workspace};
use crate::watch_and_talk::tests::seat;

const LIST: &str = "People you talk with";

struct Talks<'a> {
    o: Opened<'a>,
    /// Who you talk with, a conversation each, and how many messages it has.
    all: Vec<(ChannelId, Vec<UserDto>, i64)>,
    said: u64,
}

/// You talked with each of `names` once and read it, the last one last: "Ada Bo" is a group.
fn talks<'a>(cx: &'a mut TestAppContext, names: &[&str]) -> Talks<'a> {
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
            "id": id, "members": members, "latest_seq": 0,
        }))
        .expect("a conversation")
    });
    let directs: Vec<DirectDto> = directs.collect();
    let kept = o.cache.upsert_directory(vec![home], directs);
    o.rt.block_on(kept).expect("kept");
    let mut talks = Talks { o, all, said: 0 };
    for name in names {
        talks.keep_a_message(name);
        talks.read(name);
    }
    talks.o.shell(|s, _, cx| {
        s.reload_workspaces();
        cx.notify();
    });
    talks
}

impl Talks<'_> {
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
        self.said += 1;
        let one = self.all.iter_mut().find(|one| one.0 == id).expect("there");
        one.2 += 1;
        let mut said = message(id, one.2, &one.1[0], "hello");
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
        let channel_id = self.id(name);
        let news = yapp_client_core::ClientEvent::MessagesChanged { channel_id };
        self.o.shell(|s, _, cx| s.on_event(Some(news), cx));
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
    t.o.press("home");
    t.o.press("enter");
    t.move_to(700.0);
    t.o.shell(|s, window, cx| s.focus_composer(window, cx));
    t.writes("Ada");
    assert_eq!(t.names(), ["Bo", "Ada", "Dan", "Eve"], "Cem went");
    t.o.restart();
    assert_eq!(t.names(), ["Bo", "Ada", "Dan", "Eve"]);
    t.o.tab_to("Bo, offline");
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
    let menus = tree(t.o.cx).with_role("Menu").len();
    assert_eq!(menus, 1, "not at its row in the sidebar as well");
}

#[gpui::test]
fn a_muted_one_is_quiet_and_a_blocked_one_has_none(cx: &mut TestAppContext) {
    let mut t = talks(cx, &["Ada", "Bo"]);
    t.writes("Ada");
    t.writes("Bo");
    let (ada, bo) = (t.id("Ada"), t.id("Bo"));
    t.o.shell(|s, _, cx| {
        let muted = s.directs.iter_mut().find(|d| d.id == ada);
        muted.expect("there").muted = true;
        cx.notify();
    });
    assert!(t.faces()[0].ends_with("muted"));
    assert!(!t.faces()[0].contains("new messages"));
    t.o.shell(|s, _, cx| {
        let with = s.directs.iter().find(|d| d.id == bo).expect("there");
        s.client.pretend_blocked(with.others[0].id);
        s.on_event(Some(yapp_client_core::ClientEvent::BlocksChanged), cx);
        cx.notify();
    });
    assert_eq!(t.names(), ["Ada"]);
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
    t.o.cx.simulate_resize(size(px(700.0), px(400.0)));
    t.o.cx.run_until_parked();
    assert_eq!(t.names().len(), 4, "no call");
    t.o.shell(|s, _, cx| {
        let (room, me) = (s.workspaces[0].channels[0].id, s.client.user_id());
        let camera = yapp_client_core::call::YourCamera::Off;
        s.client
            .pretend_in_call(room, vec![seat(room, me, false)], camera);
        cx.notify();
    });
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
