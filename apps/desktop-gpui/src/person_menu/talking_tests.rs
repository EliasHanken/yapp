//! Calling and joining someone from their menu: one rule wherever it opens.

use gpui::{Focusable as _, Point, TestAppContext};
use yapp_domain::{ChannelId, ChannelMedium, Role, UserId};
use yapp_protocol::http::{DirectDto, MemberDto, UserDto, WorkspaceDto};

use super::MenuPlace;
use super::shell_tests::{choose, menu, seat};
use crate::composer::ComposeTarget;
use crate::role_look::tests::{a_member, a_role};
use crate::room_row::tests::asked;
use crate::running::RunPage;
use crate::shell_fixture::{Opened, message, open, person, workspace};

struct Home<'a> {
    o: Opened<'a>,
    dto: WorkspaceDto,
    mira: UserDto,
    /// Your messages with Mira, who isn't a friend.
    direct: ChannelId,
}

/// Connected, looking at general, where Mira wrote; lounge and focus are voice rooms.
fn home(cx: &mut TestAppContext) -> Home<'_> {
    let mut dto = workspace("Home", Role::Member, &["general", "lounge", "focus"]);
    dto.channels[1].medium = ChannelMedium::Voice;
    dto.channels[2].medium = ChannelMedium::Voice;
    let mira = person("Mira");
    let said = message(dto.channels[0].id, 1, &mira, "hello");
    let mut o = open(cx, vec![dto.clone()], vec![said]);
    let direct = ChannelId::new();
    let me = o.shell(|s, _, _| s.client.user());
    let conversation: DirectDto = serde_json::from_value(serde_json::json!({
        "id": direct, "members": [me, mira], "latest_seq": 0,
    }))
    .expect("a conversation");
    let kept = o
        .cache
        .upsert_directory(vec![dto.clone()], vec![conversation]);
    o.rt.block_on(kept).expect("kept");
    o.shell(|s, _, cx| {
        s.client.pretend_online();
        s.reload_workspaces();
        s.left_at.details_open = false;
        cx.notify();
    });
    Home {
        o,
        dto,
        mira,
        direct,
    }
}

impl Home<'_> {
    fn room(&self, name: &str) -> ChannelId {
        let mut channels = self.dto.channels.iter();
        channels.find(|c| c.name == name).expect("a room").id
    }

    /// Those in voice are `seats`; you're in one of them if you're there.
    fn in_voice(&mut self, seats: &[(UserId, ChannelId)]) {
        let me = self.me();
        let all: Vec<_> = seats
            .iter()
            .map(|(user, room)| seat(*user, *room))
            .collect();
        let mine = seats
            .iter()
            .find(|(user, _)| *user == me)
            .map(|(_, room)| *room);
        self.o.shell(|s, _, cx| {
            if let Some(room) = mine {
                let there = all.iter().filter(|seat| seat.channel_id == room);
                s.client.pretend_in_voice(room, there.cloned().collect());
            }
            s.client.pretend_voice(all);
            cx.notify();
        });
    }

    fn me(&mut self) -> UserId {
        self.o.shell(|s, _, _| s.client.user_id())
    }

    /// Mira's menu, opened over the window; its rows.
    fn open(&mut self) -> Vec<String> {
        let mira = self.mira.clone();
        (self.o).shell(|s, window, cx| s.open_person_menu_at(mira, Point::default(), window, cx));
        self.rows()
    }

    fn rows(&mut self) -> Vec<String> {
        menu(&mut self.o).expect("a menu").1
    }

    /// The rows for talking to Mira, as her menu says now.
    fn talking(&mut self) -> Vec<String> {
        let rows = self.open();
        self.o.cx.simulate_keystrokes("escape");
        let person = rows.iter().position(|row| row == "View profile");
        rows[..person.expect("View profile")].to_vec()
    }

    fn notice(&mut self, starts: &str) -> bool {
        self.o.until(|s| {
            let notice = s.composer_notice.as_ref();
            let line = notice.and_then(|n| n.line(std::time::Instant::now()));
            line.is_some_and(|line| line.starts_with(starts))
        })
    }
}

#[gpui::test]
fn anyone_you_can_write_to_can_be_called_from_everywhere_their_menu_opens(cx: &mut TestAppContext) {
    let mut h = home(cx);
    let (lounge, mira) = (h.room("lounge"), h.mira.clone());
    h.in_voice(&[(mira.id, lounge)]);
    let first = ["Message", "Call", "Join lounge"];
    assert_eq!(h.open()[..3], first, "a friend's row, a name in Details");
    h.o.cx.simulate_keystrokes("escape");
    for (place, yours) in [
        (MenuPlace::VoiceList(mira.id), false),
        (MenuPlace::Conversation(h.direct), true),
    ] {
        if yours {
            (h.o).shell(|s, window, cx| s.open_your_place(window, cx));
        }
        let mira = mira.clone();
        (h.o).shell(|s, window, cx| s.person_keyed(mira, place, window, cx));
        // There it can be pinned too, before these.
        let from = usize::from(yours);
        assert_eq!(h.rows()[from..][..3], first, "{place:?}");
        h.o.cx.simulate_keystrokes("escape");
    }
    h.o.press("cmd-1");
    (h.o).shell(|s, window, cx| s.go_to_rows(ComposeTarget::Channel, window, cx));
    h.o.cx.simulate_keystrokes("a");
    assert_eq!(h.rows()[..3], first, "a message's author");
    h.o.cx.simulate_keystrokes("escape");
    // Their tile in the room, which you look at without being in it.
    h.o.shell(|s, _, cx| s.select_channel(lounge, cx));
    h.o.tab_to("Mira");
    h.o.tab_to("Mira");
    h.o.cx.simulate_keystrokes("shift-f10");
    assert_eq!(h.rows()[..3], first, "a tile");
}

#[gpui::test]
fn only_what_would_work_now_is_offered(cx: &mut TestAppContext) {
    let mut h = home(cx);
    let (lounge, focus) = (h.room("lounge"), h.room("focus"));
    let (me, mira, direct) = (h.me(), h.mira.id, h.direct);
    let tom = UserId::new();
    assert_eq!(h.talking(), ["Message", "Call"]);
    h.in_voice(&[(me, focus), (mira, lounge)]);
    assert_eq!(h.talking(), ["Message", "Call", "Switch to lounge"]);
    h.in_voice(&[(me, lounge), (mira, lounge), (tom, lounge)]);
    assert_eq!(h.talking(), ["Message", "Call"], "with others there too");
    h.in_voice(&[(me, lounge), (mira, lounge)]);
    assert_eq!(h.talking(), ["Message"], "it's just you two already");
    h.in_voice(&[(me, direct)]);
    assert_eq!(h.talking(), ["Message"], "you're calling her");
    h.in_voice(&[(me, direct), (mira, direct)]);
    assert_eq!(h.talking(), ["Message"]);

    h.in_voice(&[(mira, lounge)]);
    h.o.shell(|s, _, _| s.client.pretend_blocked(mira));
    assert_eq!(h.talking(), ["Message", "Join lounge"], "you blocked her");
    h.mira.bot = true;
    h.mira.id = tom;
    assert_eq!(h.talking(), ["Message"], "an app");
}

#[gpui::test]
fn no_more_than_one_row_comes_with_it(cx: &mut TestAppContext) {
    let mut h = home(cx);
    let (lounge, mira) = (h.room("lounge"), h.mira.id);
    h.in_voice(&[(mira, lounge)]);
    let rows = h.open();
    // Call and Join came; muting her waits until you hear her.
    assert!(!rows.contains(&"Mute for me".to_owned()), "{rows:?}");
}

#[gpui::test]
fn join_never_turns_up_in_a_menu_thats_open_and_goes_when_they_do(cx: &mut TestAppContext) {
    let mut h = home(cx);
    let (lounge, focus, mira) = (h.room("lounge"), h.room("focus"), h.mira.id);
    h.open();
    h.in_voice(&[(mira, lounge)]);
    assert!(!h.rows().contains(&"Join lounge".to_owned()));
    h.o.cx.simulate_keystrokes("escape");
    assert_eq!(h.open()[2], "Join lounge");
    h.in_voice(&[(mira, focus)]);
    assert!(!h.rows().iter().any(|row| row.starts_with("Join")));
}

#[gpui::test]
fn join_and_call_by_keyboard_do_what_they_say(cx: &mut TestAppContext) {
    let mut h = home(cx);
    let (lounge, mira) = (h.room("lounge"), h.mira.id);
    h.in_voice(&[(mira, lounge)]);
    h.open();
    choose(&mut h.o, "Join lounge");
    assert_eq!(asked(&mut h.o), [(lounge, false)]);
    assert!(h.notice(""), "nothing answers here");
    h.open();
    choose(&mut h.o, "Call");
    // It says whose call that was.
    assert!(h.notice("Couldn't call Mira: "));
}

#[gpui::test]
fn the_people_page_calls_too_and_gives_way(cx: &mut TestAppContext) {
    let mut h = home(cx);
    let (lounge, mira) = (h.room("lounge"), h.mira.clone());
    h.in_voice(&[(mira.id, lounge)]);
    let page = (h.o).shell(|s, window, cx| s.open_run(0, RunPage::People, window, cx));
    let page = page.expect("the page");
    h.o.cx.update(|window, cx| {
        page.update(cx, |page, cx| page.open_menu_for_tests(mira, window, cx));
    });
    h.o.cx.run_until_parked();
    assert_eq!(
        h.rows()[..4],
        ["Message", "Call", "View profile", "Copy username"]
    );
    choose(&mut h.o, "Call");
    assert!(h.o.shell(|s, _, _| s.run_panel().is_none()));
    assert!(h.notice("Couldn't call Mira: "));
}

#[gpui::test]
fn the_people_page_gives_way_to_the_profile_you_asked_for(cx: &mut TestAppContext) {
    let mut h = home(cx);
    let mira = h.mira.clone();
    let page = (h.o).shell(|s, window, cx| s.open_run(0, RunPage::People, window, cx));
    let page = page.expect("the page");
    h.o.cx.update(|window, cx| {
        page.update(cx, |page, cx| page.open_menu_for_tests(mira, window, cx));
    });
    h.o.cx.run_until_parked();
    choose(&mut h.o, "View profile");
    let card = |h: &mut Home<'_>| crate::a11y_tree::tree(h.o.cx).has("Dialog", "Profile of Mira");
    assert!(h.o.shell(|s, _, _| s.run_panel().is_none()));
    assert!(card(&mut h));
    h.o.cx.simulate_keystrokes("escape");
    assert!(!card(&mut h));
    let writing = (h.o).shell(|s, window, cx| s.composer.input.focus_handle(cx).is_focused(window));
    assert!(writing, "the keys are in the message box");
}

/// The People page can be another workspace's than the one on screen.
#[gpui::test]
fn the_profile_opens_in_the_workspace_the_people_page_is_of(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Admin, &["general"]);
    let work = workspace("Work", Role::Member, &["plans"]);
    let mut o = open(cx, vec![home.clone(), work.clone()], vec![]);
    let (host, guide) = (a_role("Host", &[]), a_role("Guide", &[]));
    let mira = a_member("Mira", Role::Member, &[host.id]);
    let at_work = MemberDto {
        roles: vec![guide.id],
        ..mira.clone()
    };
    o.shell(|s, _, cx| {
        s.client.pretend_roles();
        s.select_channel(home.channels[0].id, cx);
    });
    let page = o.shell(|s, window, cx| {
        let work = s.workspaces.iter().position(|w| w.id == work.id);
        s.open_run(work.expect("Work"), RunPage::People, window, cx)
    });
    let (page, user) = (page.expect("the page"), mira.user.clone());
    o.cx.update(|window, cx| {
        page.update(cx, |page, cx| page.open_menu_for_tests(user, window, cx));
    });
    o.cx.run_until_parked();
    choose(&mut o, "View profile");
    o.shell(|s, _, cx| {
        (s.member_roles).one_arrived_for_tests(home.id, mira, vec![host]);
        (s.member_roles).one_arrived_for_tests(work.id, at_work, vec![guide]);
        cx.notify();
    });
    let tree = crate::a11y_tree::tree(o.cx);
    assert!(tree.has("Dialog", "Profile of Mira"));
    assert!(tree.has("Group", "Role: Guide"), "hers at Work");
    assert!(
        !tree.has("Button", "Set roles for Mira"),
        "you may at Home, not at Work"
    );
    assert_eq!(o.shell(|s, _, _| s.channel), Some(work.channels[0].id));
    o.cx.simulate_keystrokes("escape");
    let writing = o.shell(|s, window, cx| s.composer.input.focus_handle(cx).is_focused(window));
    assert!(writing, "the keys are in the message box");
}

#[gpui::test]
fn the_header_of_your_messages_has_the_same_rule(cx: &mut TestAppContext) {
    let mut h = home(cx);
    let (direct, mira) = (h.direct, h.mira.id);
    h.o.shell(|s, _, cx| s.select_channel(direct, cx));
    let offers = |h: &mut Home<'_>| crate::a11y_tree::tree(h.o.cx).has("Button", "Start a call");
    assert!(offers(&mut h));
    h.o.shell(|s, _, cx| {
        s.client.pretend_blocked(mira);
        cx.notify();
    });
    assert!(!offers(&mut h));
}
