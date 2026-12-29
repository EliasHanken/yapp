//! A bell on a voice room through the shell: who comes, what is told, and what its
//! notification does.

use gpui::{Modifiers, SystemNotification, TestAppContext};
use yapp_client_core::ClientEvent;
use yapp_domain::{ChannelId, ChannelMedium, ChannelUse, Role};
use yapp_protocol::http::{UserDto, VoiceStateDto};

use super::rules::clicked;
use crate::a11y_tree;
use crate::room_row::tests::{asked, joined, seat};
use crate::settings::SettingsTab;
use crate::settings::find::Found;
use crate::shell_fixture::{Opened, not_for_you, open, person, workspace};

const TOLD: &str = "tells you when someone's here";

/// Home with the voice rooms hangout, which has a bell, and studio; nobody is in either.
struct Rooms<'a> {
    o: Opened<'a>,
    hangout: ChannelId,
    studio: ChannelId,
}

fn rooms(cx: &mut TestAppContext) -> Rooms<'_> {
    let mut home = workspace("Home", Role::Member, &["general", "hangout", "studio"]);
    home.channels[1].medium = ChannelMedium::Voice;
    home.channels[2].medium = ChannelMedium::Voice;
    let (hangout, studio) = (home.channels[1].id, home.channels[2].id);
    let mut o = open(cx, vec![home], Vec::new());
    o.cx.update(|_, cx| cx.set_app_identity("test", "Test"));
    o.shell(|s, _, cx| {
        s.notifications = Some(Default::default());
        s.window_active = false;
        s.client.pretend_voice(Vec::new());
        s.on_event(Some(ClientEvent::VoiceChanged), cx);
        s.client.set_room_bell(hangout, true).unwrap();
        s.on_event(Some(ClientEvent::RoomBellsChanged), cx);
    });
    Rooms { o, hangout, studio }
}

impl Rooms<'_> {
    /// Someone called `name`, whom this device knows.
    fn knows(&mut self, name: &str) -> UserDto {
        let person = person(name);
        let cache = self.o.cache.clone();
        self.o
            .rt
            .block_on(cache.store_user(person.clone()))
            .unwrap();
        person
    }

    fn comes(&mut self, person: &UserDto, room: ChannelId) {
        let seat = VoiceStateDto {
            user_id: person.id,
            ..seat(room, None)
        };
        self.voice(|s| s.client.pretend_voice_joined(seat));
    }

    fn leaves(&mut self, person: &UserDto, room: ChannelId) {
        let user = person.id;
        self.voice(|s| s.client.pretend_voice_left(user, room));
    }

    fn voice(&mut self, change: impl FnOnce(&mut crate::shell::Shell)) {
        self.o.shell(|s, _, cx| {
            change(s);
            s.on_event(Some(ClientEvent::VoiceChanged), cx);
        });
        self.o.cx.run_until_parked();
    }

    fn there(&mut self) -> Vec<SystemNotification> {
        self.o.cx.delivered_system_notifications()
    }

    fn told(&mut self) -> Vec<String> {
        let there = self.there().into_iter();
        there.map(|n| n.title.to_string()).collect()
    }

    /// Click the one notification there, or its button.
    fn click(&mut self, button: bool) {
        let there = self.there();
        let [notice] = there.as_slice() else {
            panic!("{there:?}")
        };
        let action = button.then(|| notice.actions[0].id.to_string());
        let click = clicked(&notice.tag, action.as_deref()).expect("a click");
        self.o.shell(|s, _, cx| s.notification_clicked(click, cx));
        self.o.cx.run_until_parked();
    }

    fn open_channel(&mut self) -> Option<ChannelId> {
        self.o.shell(|s, _, _| s.channel)
    }

    fn has_bell(&mut self, room: ChannelId) -> bool {
        self.o.shell(|s, _, _| s.client.has_room_bell(room))
    }

    /// Whether `room`'s row says that it tells you.
    fn row_says(&mut self, room: &str) -> bool {
        let label = format!("Voice channel {room}, {TOLD}");
        a11y_tree::tree(self.o.cx).has("ListItem", &label)
    }
}

#[gpui::test]
fn someone_in_your_room_is_told_with_join_and_goes_when_they_do(cx: &mut TestAppContext) {
    let mut r = rooms(cx);
    let bob = r.knows("Bob");
    r.comes(&bob, r.studio);
    assert!(r.told().is_empty(), "no bell on that one");
    r.comes(&bob, r.hangout);
    let there = r.there();
    assert_eq!(r.told(), ["Bob is in hangout"]);
    assert_eq!(there[0].body.as_ref(), "Home");
    assert_eq!(there[0].actions[0].label.as_ref(), "Join");
    r.leaves(&bob, r.hangout);
    assert!(r.told().is_empty());
}

#[gpui::test]
fn its_join_joins_and_a_click_only_opens_the_room(cx: &mut TestAppContext) {
    let mut r = rooms(cx);
    let bob = r.knows("Bob");
    r.comes(&bob, r.hangout);
    r.click(false);
    assert_eq!(r.open_channel(), Some(r.hangout));
    assert!(asked(&mut r.o).is_empty());
    r.click(true);
    assert_eq!(asked(&mut r.o), [(r.hangout, false)]);
}

/// Join said nothing of the call you've gone into since.
#[gpui::test]
fn an_old_join_never_takes_you_out_of_a_call(cx: &mut TestAppContext) {
    let mut r = rooms(cx);
    let bob = r.knows("Bob");
    r.comes(&bob, r.hangout);
    let old = r.there()[0].clone();
    let studio = r.studio;
    joined(&mut r.o, studio);
    r.comes(&bob, r.hangout);
    let join = clicked(&old.tag, Some(&old.actions[0].id)).unwrap();
    r.o.shell(|s, _, cx| s.notification_clicked(join, cx));
    assert!(asked(&mut r.o).is_empty());
    assert_eq!(r.open_channel(), Some(r.hangout));
}

#[gpui::test]
fn a_room_you_may_not_join_is_told_without_join(cx: &mut TestAppContext) {
    let mut r = rooms(cx);
    let (bob, hangout) = (r.knows("Bob"), r.hangout);
    r.o.shell(|s, _, _| {
        let home = s.workspaces[0].id;
        (s.client).pretend_access(home, hangout, not_for_you(ChannelUse::Join));
    });
    r.comes(&bob, hangout);
    assert_eq!(r.told(), ["Bob is in hangout"]);
    assert!(r.there()[0].actions.is_empty());
}

#[gpui::test]
fn someone_you_blocked_is_not_told_of(cx: &mut TestAppContext) {
    let mut r = rooms(cx);
    let (eve, bob) = (r.knows("Eve"), r.knows("Bob"));
    r.o.shell(|s, _, _| s.client.pretend_blocked(eve.id));
    r.comes(&eve, r.hangout);
    assert!(r.told().is_empty());
    r.comes(&bob, r.hangout);
    assert_eq!(r.told(), ["Bob is in hangout"]);
}

#[gpui::test]
fn who_came_while_the_line_was_down_is_no_news(cx: &mut TestAppContext) {
    let mut r = rooms(cx);
    let (bob, hangout) = (r.knows("Bob"), r.hangout);
    r.voice(|s| s.client.pretend_voice_unknown());
    let there = VoiceStateDto {
        user_id: bob.id,
        ..seat(hangout, None)
    };
    r.voice(|s| s.client.pretend_voice(vec![there]));
    assert!(r.told().is_empty());
}

/// By the keyboard: Menu's last key opens it, and the row is found by its name.
#[gpui::test]
fn its_menu_puts_a_bell_on_and_takes_it_off(cx: &mut TestAppContext) {
    let mut r = rooms(cx);
    let studio = r.studio;
    assert!(r.row_says("hangout") && !r.row_says("studio"));
    for on in [true, false] {
        r.o.shell(|s, window, cx| {
            s.channel_keyed(
                studio,
                crate::channel_menu::opening::Place::Sidebar,
                window,
                cx,
            )
        });
        r.o.cx.run_until_parked();
        // Join voice, Join muted, and it.
        r.o.cx.simulate_keystrokes("down down down enter");
        r.o.cx.run_until_parked();
        assert_eq!(r.has_bell(studio), on);
        r.o.shell(|s, _, cx| s.on_event(Some(ClientEvent::RoomBellsChanged), cx));
        r.o.cx.run_until_parked();
        assert_eq!(r.row_says("studio"), on);
    }
}

#[gpui::test]
fn settings_lists_the_bells_while_there_are_any(cx: &mut TestAppContext) {
    let mut r = rooms(cx);
    let hangout = r.hangout;
    let found = Found::on(SettingsTab::Notifications, "Bells on voice rooms");
    r.o.shell(|s, window, cx| s.open_setting(found, window, cx));
    r.o.cx.run_until_parked();
    let has = |r: &mut Rooms<'_>, role: &str, label: &str| a11y_tree::tree(r.o.cx).has(role, label);
    assert!(has(&mut r, "Group", "Bells on voice rooms"));
    assert!(has(&mut r, "Button", "Turn off the bell on hangout, Home"));
    let off = r.o.cx.debug_bounds("bell-off-hangout").expect("drawn");
    r.o.cx.simulate_click(off.center(), Modifiers::none());
    r.o.cx.run_until_parked();
    assert!(!r.has_bell(hangout));
    assert!(!has(&mut r, "Group", "Bells on voice rooms"));
}
