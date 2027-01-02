//! Talking aside in the shell, over a call that isn't connected to anything: a server that
//! agrees to everyone and an engine that's ready at once.

use std::sync::Arc;
use std::time::Duration;

use gpui::{Modifiers, MouseButton, TestAppContext, px, size};
use yapp_client_core::call::{
    AsideError, AsideWay, CallState, CallStats, PretendCall, TalkingAside,
};
use yapp_domain::{ChannelId, ChannelMedium, Role, UserId};
use yapp_protocol::aside::AsideDto;
use yapp_protocol::http::{UserDto, VoiceStateDto};
use yapp_protocol::share::{ShareDto, ShareKind};

use crate::a11y_tree::tree;
use crate::camera_view::shell_tests::OneCamera;
use crate::composer::ComposeTarget;
use crate::lifecycle::PutAway;
use crate::person_menu::shell_tests::{choose, menu, seat};
use crate::shell_fixture::{Opened, message, open, person, workspace};

struct Call<'a> {
    o: Opened<'a>,
    call: PretendCall,
    rooms: [ChannelId; 2],
    people: Vec<UserDto>,
}

/// You're in lounge with Bo, Eve, Cem, Dan and Fay, whose messages you look at in general.
fn in_a_call(cx: &mut TestAppContext) -> Call<'_> {
    let mut dto = workspace("Home", Role::Member, &["general", "lounge", "focus"]);
    dto.channels[1].medium = ChannelMedium::Voice;
    dto.channels[2].medium = ChannelMedium::Voice;
    let people: Vec<UserDto> = ["Bo", "Eve", "Cem", "Dan", "Fay"].map(person).into();
    let general = dto.channels[0].id;
    let said = (people.iter().zip(1..)).map(|(one, n)| message(general, n, one, "hello"));
    let said = said.collect();
    let rooms = [dto.channels[1].id, dto.channels[2].id];
    let mut o = open(cx, vec![dto], said);
    let call = o.shell(|s, _, cx| {
        s.client.pretend_online();
        s.client.pretend_server_has_asides(true);
        s.left_at.details_open = false;
        cx.notify();
        s.client.pretend_engine(Arc::new(OneCamera::default()))
    });
    let mut c = Call {
        o,
        call,
        rooms,
        people,
    };
    c.join(c.rooms[0], &["Bo", "Eve", "Cem", "Dan", "Fay"]);
    c
}

impl Call<'_> {
    fn id(&self, name: &str) -> UserId {
        let mut people = self.people.iter();
        people.find(|one| one.display_name == name).expect(name).id
    }

    fn person(&self, name: &str) -> UserDto {
        let mut people = self.people.iter();
        (people.find(|one| one.display_name == name).expect(name)).clone()
    }

    /// You're in `room`'s call with `names`.
    fn join(&mut self, room: ChannelId, names: &[&str]) {
        let them = names.iter().map(|name| seat(self.id(name), room));
        let seats: Vec<_> = them.collect();
        self.sits(room, seats);
    }

    /// The client says that you're in another room.
    fn moved(&mut self) {
        let news = yapp_client_core::ClientEvent::VoiceChanged;
        self.o.shell(|s, _, cx| s.on_event(Some(news), cx));
        self.follows();
    }

    fn sits(&mut self, room: ChannelId, mut seats: Vec<VoiceStateDto>) {
        self.o.shell(|s, _, cx| {
            seats.push(seat(s.client.user_id(), room));
            s.client.pretend_in_voice(room, seats);
            cx.notify();
        });
        self.follows();
    }

    /// The call does what it was asked, and the shell hears of it.
    fn follows(&mut self) {
        let (call, mut rounds) = (&mut self.call, 0);
        self.o.until(|_| {
            call.catch_up();
            rounds += 1;
            rounds > 6
        });
    }

    fn yours(&mut self) -> Option<TalkingAside> {
        self.o.shell(|s, _, _| s.client.talking_aside())
    }

    /// Those you talk aside to.
    fn to(&mut self) -> Vec<String> {
        let yours = self.yours().map(|yours| yours.to).unwrap_or_default();
        let named = |one: &UserDto| yours.contains(&one.id);
        let names = self.people.iter().filter(|one| named(one));
        names.map(|one| one.display_name.clone()).collect()
    }

    /// Whether they alone hear you.
    fn is_held(&mut self) -> bool {
        self.follows();
        let shown = self.yours().is_some_and(|yours| yours.held);
        assert_eq!(shown, self.call.holds_aside(), "shown as it is");
        shown
    }

    /// Choose `label` in the menu of `name`.
    fn picks(&mut self, name: &str, label: &str) {
        self.rows(name);
        choose(&mut self.o, label);
        self.follows();
    }

    /// `name`'s menu, open.
    fn rows(&mut self, name: &str) -> Vec<String> {
        let one = self.person(name);
        (self.o).shell(|s, window, cx| s.open_person_menu_at(one, Default::default(), window, cx));
        menu(&mut self.o).expect("a menu").1
    }

    /// What `name`'s menu has about talking aside to them.
    fn offers(&mut self, name: &str) -> Vec<String> {
        let rows = self.rows(name);
        self.o.cx.simulate_keystrokes("escape");
        rows.into_iter().filter(|r| r.contains("aside")).collect()
    }

    /// Bo is chosen, and `key` is the one to hold.
    fn with_key(&mut self, key: &'static str) {
        self.picks("Bo", "Talk aside to Bo");
        self.sets_key(Some(key));
    }

    fn sets_key(&mut self, key: Option<&'static str>) {
        self.o
            .shell(|s, _, cx| s.set_aside_key(key.map(str::to_owned), cx));
        let set = self.o.until(|s| s.client.aside_key().as_deref() == key);
        assert!(set, "the key is kept");
        self.follows();
    }

    /// `name` shares, and you watch that large.
    fn watches(&mut self, name: &str) {
        let (room, who) = (self.rooms[0], self.id(name));
        let shares = VoiceStateDto {
            sharing: Some(ShareDto {
                kind: Some(ShareKind::Screen),
                since: time::OffsetDateTime::UNIX_EPOCH,
                sound: false,
            }),
            ..seat(who, room)
        };
        self.sits(room, vec![shares]);
        self.o.shell(|s, _, cx| {
            s.client.watch_share(who);
            s.select_channel(room, cx);
            s.enlarged_share = Some(who.into());
            cx.notify();
        });
    }

    /// Large, and nothing else in the window.
    fn watches_only(&mut self, name: &str) {
        self.watches(name);
        self.o.press("cmd-shift-f");
        assert!(self.o.shell(|s, _, _| s.picture_alone()));
    }

    /// The mouse goes down on the chip.
    fn presses_the_chip(&mut self) {
        let at = self.o.cx.debug_bounds("aside-hold").expect("the chip");
        let (left, none) = (MouseButton::Left, Modifiers::default());
        self.o.cx.simulate_mouse_down(at.center(), left, none);
    }

    fn opens_the_chips_menu(&mut self) {
        let at = self.o.cx.debug_bounds("aside-hold").expect("the chip");
        let (right, none) = (MouseButton::Right, Modifiers::none());
        self.o.cx.simulate_mouse_down(at.center(), right, none);
        self.o.cx.simulate_mouse_up(at.center(), right, none);
        assert_eq!(tree(self.o.cx).with_role("Menu").len(), 1);
    }

    /// And comes up somewhere else.
    fn lets_go_of_the_chip(&mut self) {
        let (left, none) = (MouseButton::Left, Modifiers::default());
        self.o.cx.simulate_mouse_up(Default::default(), left, none);
    }

    /// Enter on the chip.
    fn locks(&mut self) {
        for _ in 0..80 {
            self.o.cx.simulate_keystrokes("tab");
            if self.focused().is_some_and(|on| on.starts_with("Aside: ")) {
                return self.o.press("enter");
            }
        }
        panic!("Tab never reached the chip");
    }

    fn focused(&mut self) -> Option<String> {
        let tree = tree(self.o.cx);
        let on = tree
            .nodes
            .iter()
            .find(|n| Some(&n.key) == tree.focus.as_ref());
        on.and_then(|n| n.label.clone())
    }

    fn says(&mut self) -> Vec<String> {
        let tree = tree(self.o.cx);
        let said = tree.with_role("Status").into_iter();
        said.filter_map(|one| one.label.clone()).collect()
    }

    fn toast(&mut self) -> Option<String> {
        let showing =
            |s: &mut crate::shell::Shell| s.toasts.showing().map(|(said, _)| said.to_string());
        self.o.shell(|s, _, _| showing(s))
    }

    fn puts_away(&mut self, away: PutAway) {
        self.o.cx.update(|_, cx| cx.set_global(away));
        self.o.cx.run_until_parked();
    }
}

/// Something done in a call.
type Does = fn(&mut Call<'_>);

/// Each way to hold it: begins, and is what the check is about.
const WAYS: [(&str, Does); 3] = [
    ("the key", |c| c.o.cx.simulate_keystrokes("f8")),
    ("the mouse", |c| c.presses_the_chip()),
    ("Enter", |c| c.locks()),
];

#[gpui::test]
fn it_is_let_go_of_as_the_window_loses_the_keyboard(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.with_key("f8");
    for (how, hold) in WAYS {
        c.o.bring_to_front();
        hold(&mut c);
        assert!(c.is_held(), "{how}");
        c.o.cx.deactivate_window();
        c.o.cx.run_until_parked();
        assert!(!c.is_held(), "{how}");
    }
}

/// macOS says nothing of a key that comes up while ⌘ is down. The mouse and Enter are let go
/// of as ever.
#[gpui::test]
fn the_key_is_let_go_of_as_command_goes_down(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.with_key("f8");
    for (how, hold) in WAYS {
        hold(&mut c);
        assert!(c.is_held(), "{how}");
        c.o.cx.simulate_modifiers_change(Modifiers::command());
        c.o.cx.run_until_parked();
        assert_eq!(c.is_held(), how != "the key", "{how}");
        c.o.cx.simulate_modifiers_change(Modifiers::none());
        c.o.cx.run_until_parked();
        assert_eq!(c.is_held(), how != "the key", "{how}, and ⌘ up again");
        c.o.shell(|s, _, _| s.let_go_of_aside());
        c.follows();
    }
    c.o.cx.simulate_keystrokes("f8");
    assert!(c.is_held());
    c.o.goes_on("cmd-f8", 1);
    assert!(!c.is_held(), "⌘ is down, though nobody said so");
}

/// macOS's Ctrl-click is a right click, and so is the end of a click that Ctrl came into.
#[gpui::test]
fn the_chip_is_let_go_of_with_control_down(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.picks("Bo", "Talk aside to Bo");
    let on_it =
        c.o.cx
            .debug_bounds("aside-hold")
            .expect("the chip")
            .center();
    for up_at in [on_it, Default::default()] {
        c.presses_the_chip();
        assert!(c.is_held());
        let (right, none) = (MouseButton::Right, Modifiers::default());
        c.o.cx.simulate_mouse_up(up_at, right, none);
        assert!(!c.is_held(), "at {up_at:?}");
    }
}

#[gpui::test]
fn it_is_let_go_of_as_the_screen_locks(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.with_key("f8");
    for (how, hold) in WAYS {
        hold(&mut c);
        assert!(c.is_held(), "{how}");
        c.puts_away(PutAway::ScreenLocked);
        assert!(!c.is_held(), "{how}");
    }
}

#[gpui::test]
fn it_is_let_go_of_as_the_window_closes(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.with_key("f8");
    for (how, hold) in WAYS {
        hold(&mut c);
        assert!(c.is_held(), "{how}");
        c.puts_away(PutAway::WindowClosed);
        assert!(!c.is_held(), "{how}");
    }
}

/// Signing out, or a screen that takes the chat's place.
#[gpui::test]
fn it_is_let_go_of_as_the_chat_goes(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.with_key("f8");
    c.locks();
    assert!(c.is_held());
    let Call { o, call, .. } = c;
    let Opened { shell, cx, .. } = o;
    cx.update(|window, cx| {
        window.replace_root(cx, |_, _| gpui::Empty);
        drop(shell);
    });
    cx.run_until_parked();
    assert!(!call.holds_aside());
}

#[gpui::test]
fn held_as_you_leave_it_isnt_held_in_the_next_call(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    for (how, hold) in &WAYS[1..] {
        c.join(c.rooms[0], &["Bo", "Eve"]);
        c.picks("Bo", "Talk aside to Bo");
        hold(&mut c);
        assert!(c.is_held(), "{how}");
        c.o.shell(|s, _, _| s.client.pretend_left_call());
        c.follows();
        assert!(!c.call.holds_aside(), "{how}: nothing is left to let go of");
        c.join(c.rooms[1], &["Bo", "Eve"]);
        c.picks("Eve", "Talk aside to Eve");
        assert!(!c.is_held(), "{how}");
        c.o.shell(|s, _, cx| s.end_aside(cx));
        c.follows();
    }
}

/// A key you hold on to as the call changes: what you say meanwhile isn't for the next one.
#[gpui::test]
fn a_key_thats_still_down_stays_held_until_it_comes_up(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.with_key("f8");
    c.o.cx.simulate_keystrokes("f8");
    c.follows();
    c.o.shell(|s, _, _| s.client.pretend_left_call());
    c.follows();
    assert!(c.call.holds_aside());
    c.join(c.rooms[1], &["Bo", "Eve"]);
    assert!(c.is_held());
    c.o.comes_up("f8");
    assert!(!c.is_held());
}

#[gpui::test]
fn whom_you_took_off_stays_off_though_the_server_hasnt_answered(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.picks("Bo", "Talk aside to Bo");
    c.picks("Eve", "Talk aside to Eve too");
    assert_eq!(c.to(), ["Bo", "Eve"]);
    c.call.hold_asides_up();
    c.picks("Bo", "Stop talking aside to Bo");
    assert_eq!(c.offers("Bo"), ["Talk aside to Bo too"], "asked for");
    c.picks("Cem", "Talk aside to Cem too");
    c.call.answer_aside(None);
    c.follows();
    assert_eq!(c.to(), ["Eve", "Cem"]);
    assert_eq!(c.toast(), None, "you took Bo off yourself");
}

/// You press it as you choose the first of them: you believe it's for them already.
#[gpui::test]
fn the_key_counts_while_the_server_hasnt_answered(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.sets_key(Some("f8"));
    c.call.hold_asides_up();
    c.picks("Bo", "Talk aside to Bo");
    assert_eq!(c.yours(), None);
    c.o.cx.simulate_keystrokes("f8");
    assert!(c.is_held());
    c.call.answer_aside(None);
    assert!(c.is_held());
    assert_eq!(c.to(), ["Bo"]);
    c.o.comes_up("f8");
    assert!(!c.is_held());
}

#[gpui::test]
fn a_no_is_said_and_the_next_choice_goes_by_who_is_left(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.picks("Bo", "Talk aside to Bo");
    c.call.hold_asides_up();
    c.picks("Eve", "Talk aside to Eve too");
    let no = AsideError::Refused("Eve can't be reached aside.".into());
    c.call.answer_aside(Some(no));
    c.follows();
    assert_eq!(c.toast().as_deref(), Some("Eve can't be reached aside."));
    assert_eq!(c.to(), ["Bo"]);
    c.picks("Cem", "Talk aside to Cem too");
    assert_eq!(c.to(), ["Bo", "Cem"]);
}

/// Each lets go only of what it holds.
#[gpui::test]
fn a_key_that_comes_up_ends_only_what_it_began(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.with_key("f8");
    c.locks();
    assert!(c.is_held());
    c.o.comes_up("f8");
    assert!(c.is_held(), "it never went down");
    c.o.cx.simulate_keystrokes("f8");
    c.o.comes_up("f8");
    assert!(c.is_held(), "Enter holds it still");
    c.locks();
    assert!(!c.is_held(), "and lets go");
    c.presses_the_chip();
    c.o.cx.simulate_keystrokes("f8");
    c.o.comes_up("f8");
    assert!(c.is_held(), "the mouse is still down");
    c.lets_go_of_the_chip();
    assert!(!c.is_held());
}

#[gpui::test]
fn another_key_doesnt_let_go_of_what_is_held(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.with_key("f8");
    c.locks();
    c.sets_key(Some("f9"));
    assert!(c.is_held(), "Enter holds it");
    c.locks();
    c.o.cx.simulate_keystrokes("f9");
    c.sets_key(None);
    assert!(c.is_held(), "that key is still down");
    c.o.comes_up("f9");
    assert!(!c.is_held(), "and lets go though it isn't the one any more");
}

/// In a list a letter does something. While someone is chosen, yours is for them first: or
/// you'd talk to the room, thinking you don't.
#[gpui::test]
fn the_key_is_taken_before_what_else_it_does(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.sets_key(Some("a"));
    (c.o).shell(|s, window, cx| s.go_to_rows(ComposeTarget::Channel, window, cx));
    c.o.cx.simulate_keystrokes("a");
    assert!(
        menu(&mut c.o).is_some(),
        "with nobody chosen, the author's menu"
    );
    c.o.comes_up("a");
    c.o.cx.simulate_keystrokes("escape");
    c.picks("Bo", "Talk aside to Bo");
    for round in 0..2 {
        (c.o).shell(|s, window, cx| s.go_to_rows(ComposeTarget::Channel, window, cx));
        c.o.cx.simulate_keystrokes("a");
        assert!(menu(&mut c.o).is_none(), "round {round}");
        assert!(c.is_held(), "round {round}");
        c.o.goes_on("a", 2);
        assert!(c.is_held(), "round {round}: repeated");
        c.o.comes_up("a");
        assert!(!c.is_held(), "round {round}");
    }
    // Over Settings, too.
    c.o.shell(|s, window, cx| s.toggle_settings(window, cx));
    c.o.cx.simulate_keystrokes("a");
    assert!(c.is_held());
    c.o.comes_up("a");
    assert!(!c.is_held());
}

#[gpui::test]
fn a_menu_offers_it_where_there_is_someone_to_keep_it_from(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    let (lounge, focus) = (c.rooms[0], c.rooms[1]);
    assert_eq!(c.offers("Bo"), ["Talk aside to Bo"]);
    c.join(lounge, &["Bo"]);
    assert!(c.offers("Bo").is_empty(), "just the two of you");
    assert!(c.offers("Eve").is_empty(), "she isn't there");
    let bo = c.id("Bo");
    let seats = vec![
        seat(bo, focus),
        seat(c.id("Eve"), lounge),
        seat(c.id("Cem"), lounge),
    ];
    c.sits(lounge, seats);
    assert!(c.offers("Bo").is_empty(), "in another room");
    c.join(lounge, &["Bo", "Eve", "Cem", "Dan", "Fay"]);
    c.picks("Bo", "Talk aside to Bo");
    for name in ["Eve", "Cem", "Dan"] {
        c.picks(name, &format!("Talk aside to {name} too"));
    }
    assert_eq!(c.to(), ["Bo", "Eve", "Cem", "Dan"]);
    c.picks("Fay", "Talk aside to Fay too");
    assert_eq!(c.to().len(), 4, "as many as there can be");
    c.o.cx.simulate_keystrokes("escape");
    c.picks("Bo", "Stop talking aside to Bo");
    assert_eq!(c.to(), ["Eve", "Cem", "Dan"]);
    c.o.shell(|s, _, _| s.client.pretend_server_has_asides(false));
    assert!(c.offers("Fay").is_empty(), "a server without it");
}

#[gpui::test]
fn the_chip_says_who_hears_you_and_goes_with_its_button(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.with_key("f8");
    assert!(c.says().contains(&"Hold F8 to talk to them".to_owned()));
    c.o.cx.simulate_keystrokes("f8");
    c.follows();
    assert!(c.says().contains(&"Only Bo hears you".to_owned()));
    c.o.comes_up("f8");
    c.follows();
    c.o.tab_to("Stop talking aside");
    c.o.press("enter");
    c.follows();
    assert_eq!(c.yours(), None);
    assert!(c.o.cx.debug_bounds("aside-hold").is_none());
}

#[gpui::test]
fn all_of_the_chip_is_there_by_keyboard_and_in_its_menu(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.picks("Bo", "Talk aside to Bo");
    c.picks("Eve", "Talk aside to Eve too");
    let chip = "Aside: Bo, Eve. Hold this to talk to them";
    c.o.tab_to(chip);
    c.o.press("space");
    assert!(c.is_held(), "Space locks as Enter does");
    c.o.press("space");
    assert!(!c.is_held());
    c.o.cx.simulate_keystrokes("shift-f10");
    let (name, rows) = menu(&mut c.o).expect("its menu");
    assert_eq!(name, "Talking aside");
    let all = [
        "Stop talking aside to Bo",
        "Stop talking aside to Eve",
        "Stop talking aside",
        "Set a key to hold…",
    ];
    assert_eq!(rows, all);
    choose(&mut c.o, "Stop talking aside to Bo");
    c.follows();
    assert_eq!(c.to(), ["Eve"]);
    let at =
        c.o.cx
            .debug_bounds("aside-hold")
            .expect("the chip")
            .center();
    (c.o.cx).simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    assert!(menu(&mut c.o).is_some(), "a right-click has it too");
    assert!(!c.is_held(), "and holds nothing");
    choose(&mut c.o, "Stop talking aside");
    c.follows();
    assert_eq!(c.yours(), None);
}

#[gpui::test]
fn a_key_is_set_by_pressing_it(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.picks("Bo", "Talk aside to Bo");
    let asks = |c: &mut Call<'_>, link: &str| {
        c.o.tab_to(link);
        c.o.press("enter");
        let waits = c.says().iter().any(|line| line.starts_with("Press a key"));
        assert!(waits, "{link}");
    };
    let key = |c: &mut Call<'_>| c.o.shell(|s, _, _| s.client.aside_key());
    asks(&mut c, "Set a key");
    let sure = c
        .says()
        .iter()
        .any(|line| line.contains("An F-key is the sure choice"));
    assert!(sure, "an input method can take a letter");
    // Whose names change with Shift: their release could be missed.
    for renamed in ["å", "1", ";", "eacute", "end", "f36", "f0"] {
        c.o.cx.simulate_keystrokes(renamed);
        c.follows();
        assert_eq!(key(&mut c), None, "{renamed}");
        let said = c.toast().expect("says why not");
        assert!(said.contains("letter from A to Z"), "{renamed}: {said}");
    }
    // Those the app can't be used without, by keyboard alone.
    for needed in ["enter", "tab", "up", "cmd-b"] {
        c.o.cx.simulate_keystrokes(needed);
        c.follows();
        assert_eq!(key(&mut c), None, "{needed}");
        let said = c.toast().expect("says why not");
        assert!(said.contains("needs that key"), "{needed}: {said}");
    }
    c.o.cx.simulate_keystrokes("escape");
    assert!(c.says().contains(&"Hold this to talk to them".to_owned()));
    asks(&mut c, "Set a key");
    c.o.cx.simulate_keystrokes("a");
    assert!(c.o.until(|s| s.client.aside_key().as_deref() == Some("a")));
    c.o.comes_up("a");
    c.follows();
    assert!(c.says().contains(&"Hold A to talk to them".to_owned()));
    asks(&mut c, "Change key");
    c.o.cx.simulate_keystrokes("escape");
    assert_eq!(key(&mut c).as_deref(), Some("a"), "as it was");
    c.o.tab_to("Aside: Bo. Hold A to talk to them");
    c.o.cx.simulate_keystrokes("shift-f10");
    choose(&mut c.o, "Clear the key");
    assert!(c.o.until(|s| s.client.aside_key().is_none()));
}

/// With Shift "å" comes up as "Å", and "1" as another sign still: what's held by such a key
/// could go on after you let go. One kept from before goes, and that's said.
#[gpui::test]
fn a_key_that_shift_renames_holds_nothing(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.sets_key(Some("å"));
    c.picks("Bo", "Talk aside to Bo");
    c.o.cx.simulate_keystrokes("å");
    c.o.comes_up("Å");
    assert!(!c.is_held(), "nothing goes on being held");
    assert!(c.o.until(|s| s.client.aside_key().is_none()), "it goes");
    let said = c.toast().expect("said");
    assert!(
        said.starts_with("Å ") && said.contains("letter from A to Z"),
        "{said}"
    );
}

#[gpui::test]
fn a_letter_holds_with_shift_down_and_lets_go_whatever_shift_does(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.with_key("a");
    for (down, up) in [("shift-a", "a"), ("a", "shift-a"), ("shift-a", "shift-a")] {
        c.o.cx.simulate_keystrokes(down);
        assert!(c.is_held(), "{down}");
        c.o.comes_up(up);
        assert!(!c.is_held(), "{down}, then {up}");
    }
}

/// The last one you chose goes by themselves while a key is waited for: the chip goes, and
/// the next key is one like any other.
#[gpui::test]
fn no_key_is_waited_for_once_nobody_is_chosen(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.picks("Bo", "Talk aside to Bo");
    c.o.tab_to("Set a key");
    c.o.press("enter");
    c.o.shell(|s, _, _| s.client.pretend_talking_aside(None));
    c.follows();
    c.o.press("f7");
    c.follows();
    assert_eq!(c.o.shell(|s, _, _| s.client.aside_key()), None);
}

/// Straight from one room to another: what Enter or the mouse held in the first isn't held
/// in the second, also with nobody left of those you chose.
#[gpui::test]
fn held_as_you_move_to_another_room_it_is_let_go_of(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    for (how, hold) in &WAYS[1..] {
        for all_went in [false, true] {
            c.join(c.rooms[0], &["Bo", "Eve"]);
            c.moved();
            c.picks("Bo", "Talk aside to Bo");
            hold(&mut c);
            assert!(c.is_held(), "{how}");
            if all_went {
                c.o.shell(|s, _, _| {
                    let yours = s.client.talking_aside().expect("held");
                    let to = Vec::new();
                    let nobody = TalkingAside { to, ..yours };
                    s.client.pretend_talking_aside(Some(nobody));
                });
                c.follows();
            }
            c.join(c.rooms[1], &["Bo", "Eve"]);
            c.moved();
            assert!(!c.call.holds_aside(), "{how}, all went {all_went}");
            c.o.shell(|s, _, cx| s.end_aside(cx));
            c.follows();
        }
    }
}

#[gpui::test]
fn deafened_you_cant_begin(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.with_key("f8");
    let lounge = c.rooms[0];
    c.o.shell(|s, _, cx| {
        let me = s.client.user_id();
        let mut seats = s.client.voice_in(lounge);
        for one in seats.iter_mut().filter(|one| one.user_id == me) {
            (one.self_mute, one.self_deaf) = (true, true);
        }
        s.client.pretend_in_voice(lounge, seats);
        cx.notify();
    });
    for (how, hold) in WAYS {
        hold(&mut c);
        assert!(!c.is_held(), "{how}");
        c.o.comes_up("f8");
        c.lets_go_of_the_chip();
    }
    assert!(c.says().contains(&"Undeafen to talk aside".to_owned()));
}

#[gpui::test]
fn everyone_reads_who_talks_aside_to_whom(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    let lounge = c.rooms[0];
    c.o.shell(|s, _, cx| s.select_channel(lounge, cx));
    let me = c.o.shell(|s, _, _| s.client.user_id());
    let (bo, eve, cem) = (c.id("Bo"), c.id("Eve"), c.id("Cem"));
    let talks = |who, to: &[UserId], talking| VoiceStateDto {
        aside: Some(AsideDto {
            to: to.iter().copied().collect(),
            talking,
        }),
        ..seat(who, lounge)
    };
    let tiles = |c: &mut Call<'_>| -> Vec<String> {
        let tree = tree(c.o.cx);
        let all = tree.nodes.iter().filter_map(|n| n.label.clone());
        all.collect()
    };
    let seats = vec![
        talks(bo, &[me], true),
        talks(cem, &[eve], true),
        seat(eve, lounge),
    ];
    c.sits(lounge, seats);
    let read = tiles(&mut c);
    let has = |of: &str, what: &str| {
        let mut read = read.iter();
        read.any(|label| label.starts_with(of) && label.contains(what))
    };
    assert!(has("Bo", "aside to you"), "{read:?}");
    assert!(has("Cem", "talking aside to"), "{read:?}");
    assert!(has("Cem", "Eve"), "to whom: {read:?}");
    assert!(c.says().contains(&"Bo talks aside to you".to_owned()));
    assert!(!c.says().iter().any(|line| line.starts_with("Cem talks")));
    // Chosen, and not talked to: they're heard as always.
    let seats = vec![
        talks(bo, &[me], false),
        talks(cem, &[eve], false),
        seat(eve, lounge),
    ];
    c.sits(lounge, seats);
    assert!(!tiles(&mut c).iter().any(|label| label.contains("aside to")));
}

#[gpui::test]
fn whoever_goes_by_themselves_and_whom_you_cant_hear_is_said(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.picks("Bo", "Talk aside to Bo");
    c.picks("Eve", "Talk aside to Eve too");
    let (bo, eve) = (c.id("Bo"), c.id("Eve"));
    c.o.shell(|s, _, _| {
        let yours = s.client.talking_aside().expect("chosen");
        let left = TalkingAside {
            to: vec![eve],
            ..yours
        };
        s.client.pretend_talking_aside(Some(left));
        s.client.pretend_unheard(vec![bo]);
    });
    c.follows();
    let said = c.toast();
    assert_eq!(said.as_deref(), Some("Bo can't be reached aside any more"));
    assert!(c.says().contains(&"You can't hear Bo".to_owned()));
}

/// Nor is anyone kept in the dark who has no tiles in view: the list under the room, the
/// folded call, and what's along and over a share made large all show it.
#[gpui::test]
fn who_talks_aside_is_seen_without_the_open_stage_too(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    let lounge = c.rooms[0];
    c.o.cx.simulate_resize(size(px(1200.0), px(800.0)));
    c.o.shell(|s, _, cx| s.select_channel(lounge, cx));
    let (bo, eve, ada) = (c.id("Bo"), c.id("Eve"), UserId::new());
    let list: &'static str = format!("aside-list-{bo}").leak();
    let strip: &'static str = format!("aside-strip-{bo}").leak();
    let picture: &'static str = format!("aside-picture-{bo}").leak();
    for talking in [true, false] {
        let talks = VoiceStateDto {
            aside: Some(AsideDto {
                to: [eve].into_iter().collect(),
                talking,
            }),
            ..seat(bo, lounge)
        };
        let shares = VoiceStateDto {
            sharing: Some(ShareDto {
                kind: Some(ShareKind::Screen),
                since: time::OffsetDateTime::UNIX_EPOCH,
                sound: false,
            }),
            ..seat(ada, lounge)
        };
        c.sits(lounge, vec![talks, seat(eve, lounge), shares]);
        c.o.cx.run_until_parked();
        let mut seen = |what: &'static str| c.o.cx.debug_bounds(what).is_some();
        assert_eq!(seen(list), talking, "in the list under the room");

        c.o.shell(|s, _, cx| {
            s.stage_folded = Some(lounge);
            cx.notify();
        });
        c.o.cx.run_until_parked();
        let mut seen = |what: &'static str| c.o.cx.debug_bounds(what).is_some();
        assert_eq!(seen(strip), talking, "in the folded call");

        c.o.shell(|s, _, cx| {
            s.stage_folded = None;
            s.client.watch_share(ada);
            s.enlarged_share = Some(ada.into());
            cx.notify();
        });
        c.o.cx.run_until_parked();
        let mut seen = |what: &'static str| c.o.cx.debug_bounds(what).is_some();
        assert!(seen("call-strip"), "a share is large");
        assert_eq!(seen("aside-sign"), talking, "on their tile along it");

        c.o.shell(|s, _, cx| s.toggle_only_picture(cx));
        c.o.cx.run_until_parked();
        let mut seen = |what: &'static str| c.o.cx.debug_bounds(what).is_some();
        assert!(!seen("call-strip"), "the picture alone");
        assert_eq!(seen(picture), talking, "over the picture");
        c.o.shell(|s, _, cx| {
            s.toggle_only_picture(cx);
            s.enlarged_share = None;
            cx.notify();
        });
        c.o.cx.run_until_parked();
    }
}

/// That somebody talks aside is seen on their tile in the smallest window too, and whom to
/// where there's room for a name. It outlasts every other sign: nobody is kept in the dark.
#[gpui::test]
fn a_tile_says_who_talks_aside_at_every_size(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    let lounge = c.rooms[0];
    c.o.shell(|s, _, cx| s.select_channel(lounge, cx));
    let (bo, eve) = (c.id("Bo"), c.id("Eve"));
    for camera in [false, true] {
        let talks = VoiceStateDto {
            aside: Some(AsideDto {
                to: [eve].into_iter().collect(),
                talking: true,
            }),
            self_mute: true,
            camera,
            ..seat(bo, lounge)
        };
        let mut seats = vec![talks, seat(eve, lounge)];
        seats.extend((0..14).map(|_| seat(UserId::new(), lounge)));
        c.sits(lounge, seats);
        for ([wide, high], named) in [([1600.0, 1200.0], true), ([560.0, 400.0], false)] {
            c.o.cx.simulate_resize(size(px(wide), px(high)));
            c.o.cx.run_until_parked();
            let at = format!("camera {camera}, {wide} × {high}");
            let sign = c.o.cx.debug_bounds("aside-sign").expect(&at);
            let tile: &'static str = format!("tile-{bo}").leak();
            let tile = c.o.cx.debug_bounds(tile).expect("a tile");
            assert!(tile.contains(&sign.center()), "{at}: {sign:?} in {tile:?}");
            let whom = c.o.cx.debug_bounds("aside-sign-whom");
            assert_eq!(whom.is_some(), named, "{at}: whom to");
        }
    }
}

/// Through all of a hold (chosen, ready, held, heard, let go) what's under your hand and
/// round it stays where it is: only the words change.
#[gpui::test]
fn holding_it_moves_nothing(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    let lounge = c.rooms[0];
    c.o.shell(|s, _, cx| s.select_channel(lounge, cx));
    let me = c.o.shell(|s, _, _| s.client.user_id());
    let tile: &'static str = format!("tile-{me}").leak();
    let row: &'static str = format!("in-voice-{me}").leak();
    let all = ["Bo", "Eve", "Cem", "Dan"].map(|name| c.id(name));
    // One that goes well, then all that can go wrong.
    let hold = [
        (false, AsideWay::GettingReady, None),
        (false, AsideWay::Ready, None),
        (true, AsideWay::GettingReady, None),
        (true, AsideWay::Open, None),
        (true, AsideWay::Failed, None),
        (
            true,
            AsideWay::Ready,
            Some("This device isn't in the call any more."),
        ),
        (false, AsideWay::Failed, None),
        (false, AsideWay::Ready, None),
    ];
    let mut moved = Vec::new();
    for (key, chosen, deafened) in [None, Some("f8"), Some("space")]
        .into_iter()
        .flat_map(|key| (1..=all.len()).map(move |chosen| (key, chosen)))
        .flat_map(|(key, chosen)| [false, true].map(|deafened| (key, chosen, deafened)))
    {
        c.sets_key(key);
        let seats = all.iter().map(|one| VoiceStateDto {
            self_deaf: deafened && *one == all[0],
            ..seat(*one, lounge)
        });
        c.sits(lounge, seats.collect());
        let mut before = None;
        for (held, way, refused) in hold {
            let yours = TalkingAside {
                to: all[..chosen].to_vec(),
                held,
                way,
                refused: refused.map(str::to_owned),
            };
            c.o.shell(|s, _, cx| {
                s.client.pretend_talking_aside(Some(yours));
                cx.notify();
            });
            c.o.cx.run_until_parked();
            for what in ["your-call", "aside", "aside-hold", "aside-end", tile, row] {
                let at = c.o.cx.debug_bounds(what).expect(what);
                let was = before.get_or_insert_with(std::collections::HashMap::new);
                let was = *was.entry(what).or_insert(at);
                if was != at {
                    moved.push(format!(
                        "{key:?}, {chosen} chosen, deafened {deafened}, held {held} {way:?}: \
                         {what} {was:?} -> {at:?}"
                    ));
                }
            }
        }
    }
    assert!(moved.is_empty(), "{}", moved.join("\n"));
}

/// The chip has no room for the reason: it's said once, and read out.
#[gpui::test]
fn why_you_cant_talk_aside_is_said_once(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.picks("Bo", "Talk aside to Bo");
    let why = "This device isn't in the call any more.";
    let refused = TalkingAside {
        held: true,
        refused: Some(why.to_owned()),
        ..c.yours().expect("chosen")
    };
    c.o.shell(|s, _, cx| {
        s.client.pretend_talking_aside(Some(refused));
        s.aside_changed(cx);
    });
    assert_eq!(c.toast().as_deref(), Some(why));
    c.o.shell(|s, _, cx| {
        s.show_toast("Something else", None, cx);
        s.aside_changed(cx);
    });
    assert_eq!(c.toast().as_deref(), Some("Something else"), "no news");
}

/// What ⌘K finds for `words`, about talking aside.
fn found(c: &mut Call<'_>, words: &str) -> Vec<String> {
    c.o.cx.simulate_keystrokes("cmd-k");
    c.o.cx.simulate_input(words);
    let shown = tree(c.o.cx);
    let rows = shown.with_role("ListItem").into_iter();
    let rows: Vec<_> = rows.filter_map(|row| row.label.clone()).collect();
    c.o.cx.simulate_keystrokes("escape");
    rows.into_iter()
        .filter(|row| row.contains("aside"))
        .collect()
}

/// By keyboard alone, without finding them in the call first.
#[gpui::test]
fn the_search_begins_and_ends_it(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    let one = found(&mut c, "aside bo");
    assert_eq!(one[0], "Talk aside to Bo");
    assert!(
        found(&mut c, "bo").is_empty(),
        "their name alone is for them"
    );
    let all = found(&mut c, "talk aside");
    for name in ["Bo", "Eve", "Cem", "Dan", "Fay"] {
        assert!(all.contains(&format!("Talk aside to {name}")), "{all:?}");
    }
    assert!(!all.contains(&"Stop talking aside".to_owned()), "{all:?}");

    c.o.cx.simulate_keystrokes("cmd-k");
    c.o.cx.simulate_input("aside bo");
    c.o.cx.simulate_keystrokes("enter");
    c.follows();
    assert_eq!(c.to(), ["Bo"]);

    let now = found(&mut c, "aside");
    assert!(now.contains(&"Stop talking aside".to_owned()), "{now:?}");
    assert!(now.contains(&"Talk aside to Eve too".to_owned()), "{now:?}");
    assert!(!now.contains(&"Talk aside to Bo".to_owned()), "{now:?}");
    c.o.cx.simulate_keystrokes("cmd-k");
    c.o.cx.simulate_input("stop talking aside");
    c.o.cx.simulate_keystrokes("enter");
    c.follows();
    assert!(c.to().is_empty());
}

/// Enter can't reach someone who left while the search was open, nor another in their place.
#[gpui::test]
fn whoever_leaves_goes_from_the_open_search(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.o.cx.simulate_keystrokes("cmd-k");
    c.o.cx.simulate_input("aside bo");
    c.join(c.rooms[0], &["Eve", "Cem", "Dan", "Fay"]);
    let shown = tree(c.o.cx);
    let rows = shown.with_role("ListItem").into_iter();
    let rows: Vec<_> = rows.filter_map(|row| row.label.clone()).collect();
    assert!(!rows.contains(&"Talk aside to Bo".to_owned()), "{rows:?}");
    c.o.cx.simulate_keystrokes("enter");
    c.follows();
    assert!(c.to().is_empty());
}

/// Its button isn't there any more to be let go of.
#[gpui::test]
fn the_chip_is_let_go_of_as_the_sidebar_goes(cx: &mut TestAppContext) {
    for narrow in [false, true] {
        let mut c = in_a_call(cx);
        c.o.cx
            .simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(800.0)));
        c.picks("Bo", "Talk aside to Bo");
        c.presses_the_chip();
        assert!(c.is_held());
        match narrow {
            true => {
                c.o.cx
                    .simulate_resize(gpui::size(gpui::px(600.0), gpui::px(800.0)))
            }
            false => c.o.press("cmd-shift-b"),
        }
        c.o.cx.run_until_parked();
        assert!(!c.is_held(), "only Bo hears you: narrow {narrow}");
        c.lets_go_of_the_chip();
        assert!(!c.is_held());
    }
}

/// Only Bo hears you, for as long as you like: the rail says so and leads to what ends it.
#[gpui::test]
fn a_locked_aside_is_in_the_rail_while_the_sidebar_is_away(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.picks("Bo", "Talk aside to Bo");
    c.locks();
    c.o.press("cmd-shift-b");
    assert!(c.is_held(), "it stays locked");
    let now = tree(c.o.cx);
    let status = now.with_role("Status").into_iter();
    let mut said = status.filter_map(|n| n.label.clone());
    let says = said.find(|l| l.starts_with("Aside: Bo. "));
    assert!(says.is_some(), "read out");
    let room = now.labelled("Your aside is held. Show the call in the sidebar");
    let hint = room.description.clone().expect("the whole of it");
    assert!(
        hint.starts_with("In voice: lounge") && hint.contains("Aside: Bo"),
        "{hint}"
    );

    let at = c.o.cx.debug_bounds("rail-call-room").expect("the room");
    c.o.cx.simulate_click(at.center(), Modifiers::default());
    c.o.cx.run_until_parked();
    assert!(c.o.cx.debug_bounds("aside-hold").is_some(), "the chip");
    assert!(c.is_held());
}

#[gpui::test]
fn who_talks_aside_to_you_is_in_the_rail_too(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.o.press("cmd-shift-b");
    let me = c.o.shell(|s, _, _| s.client.user_id());
    let talks = AsideDto {
        to: [me].into_iter().collect(),
        talking: true,
    };
    let bo = VoiceStateDto {
        aside: Some(talks),
        ..seat(c.id("Bo"), c.rooms[0])
    };
    c.sits(c.rooms[0], vec![bo]);
    let now = tree(c.o.cx);
    assert!(now.has("Status", "Bo talks aside to you"));
    assert!(
        now.has("Button", "Back to the call in lounge"),
        "nothing of yours"
    );
}

/// Who hears you is seen even with only a picture in the window.
#[gpui::test]
fn a_locked_aside_shows_on_a_picture_alone(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.picks("Bo", "Talk aside to Bo");
    c.locks();
    c.watches("Bo");
    let shows = |c: &mut Call<'_>| c.o.cx.debug_bounds("picture-your-aside").is_some();
    assert!(!shows(&mut c), "your bar has it");
    c.o.press("cmd-shift-f");
    assert!(c.o.shell(|s, _, _| s.picture_alone()));
    assert!(c.is_held() && shows(&mut c));
    let now = tree(c.o.cx);
    let said = now.with_role("Status").into_iter();
    let mut said = said.filter_map(|n| n.label.clone());
    assert!(said.any(|says| says.starts_with("Aside: Bo. ")));
}

/// Settings are open over the call, which has numbers to show.
fn in_settings(c: &mut Call<'_>) {
    c.o.cx.simulate_resize(size(px(1200.0), px(900.0)));
    c.o.shell(|s, _, cx| {
        s.client.pretend_call_state(CallState::Connected);
        s.client.pretend_call_sample(CallStats {
            round_trip: Some(Duration::from_millis(12)),
            ..CallStats::default()
        });
        cx.notify();
    });
    c.o.press("cmd-,");
    assert!(c.o.shell(|s, _, _| s.settings_popup().is_some() && s.connection_quality().is_some()));
}

/// Their list has the chip too, also where the sidebar with the other one is away.
#[gpui::test]
fn in_settings_the_chip_works_with_the_sidebar_away(cx: &mut TestAppContext) {
    let away: [(&str, Does); 3] = [
        ("hidden", |c| {
            c.o.cx.simulate_resize(size(px(1200.0), px(900.0)));
            c.o.shell(|s, window, cx| s.toggle_sidebar(window, cx));
            c.o.press("cmd-,");
        }),
        ("no room for it", |c| {
            c.o.cx.simulate_resize(size(px(560.0), px(600.0)));
            c.o.press("cmd-,");
        }),
        ("a picture alone", |c| {
            c.o.cx.simulate_resize(size(px(1200.0), px(900.0)));
            c.watches_only("Bo");
            c.o.press("cmd-,");
        }),
    ];
    for (which, open) in away {
        let mut c = in_a_call(cx);
        c.picks("Bo", "Talk aside to Bo");
        open(&mut c);
        c.presses_the_chip();
        c.o.shell(|_, _, cx| cx.notify());
        assert!(c.is_held(), "{which}: held as long as the mouse is");
        c.o.press("escape");
        assert!(
            !c.is_held(),
            "{which}: the chip went, and can't be let go of"
        );

        c.o.press("cmd-,");
        c.o.shell(|s, _, cx| s.ask_for_aside_key(cx));
        c.o.shell(|_, _, cx| cx.notify());
        c.o.press("f7");
        assert!(
            c.o.until(|s| s.client.aside_key().as_deref() == Some("f7")),
            "{which}"
        );
        c.o.shell(|s, _, cx| s.ask_for_aside_key(cx));
        c.o.press("escape");
        c.o.press("escape");
        c.o.press("f6");
        assert!(
            c.o.until(|s| s.client.aside_key().as_deref() == Some("f7")),
            "{which}: nothing says a key is waited for any more"
        );
    }
}

/// The sidebar's box is still drawn beside them: its controls and menus aren't those in use.
#[gpui::test]
fn in_settings_one_box_has_the_keys_and_the_menus(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.picks("Bo", "Talk aside to Bo");
    in_settings(&mut c);
    // Drawn twice, one of them would have the keys drawn twice in a frame.
    for _ in 0..60 {
        c.o.press("tab");
    }
    c.o.tab_to("Aside: Bo. Hold this to talk to them");
    c.o.cx.simulate_keystrokes("shift-f10");
    assert_eq!(tree(c.o.cx).with_role("Menu").len(), 1);
    choose(&mut c.o, "Stop talking aside to Bo");
    c.follows();
    assert!(c.to().is_empty());
}

#[gpui::test]
fn a_press_on_the_call_details_leaves_settings_open(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    in_settings(&mut c);
    let bounds = |c: &mut Call<'_>, what| c.o.cx.debug_bounds(what).expect(what);
    let bars = bounds(&mut c, "voice-signal").center();
    c.o.cx.simulate_click(bars, Modifiers::none());
    let (rows, settings) = (
        bounds(&mut c, "call-details-rows"),
        bounds(&mut c, "settings"),
    );
    let beside = gpui::point(rows.left() + px(2.0), rows.top() + px(2.0));
    assert!(
        beside.x < settings.left(),
        "{rows:?} hangs out of {settings:?}"
    );
    c.o.cx.simulate_click(beside, Modifiers::none());
    assert!(c.o.shell(|s, _, _| s.settings_popup().is_some() && s.call_details.is_open()));
}

/// There the box is only what you need: the pages' names have the room.
#[gpui::test]
fn in_the_smallest_settings_the_chip_is_one_line(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.picks("Bo", "Talk aside to Bo");
    c.picks("Eve", "Talk aside to Eve too");
    c.o.cx
        .simulate_resize(size(px(crate::NARROWEST_WINDOW), px(400.0)));
    c.o.press("cmd-,");
    let list =
        c.o.cx
            .debug_bounds("settings-tabs")
            .expect("the list")
            .size
            .height;
    assert!(list > px(90.0), "{list:?}");
    assert!(c.o.cx.debug_bounds("aside-hold").is_some());
    let tree = tree(c.o.cx);
    for button in ["Mute", "Deafen", "Leave voice"] {
        assert!(tree.has("Button", button), "{button}");
    }
}

/// There's no line under it there: that nobody hears you is in the chip itself.
#[gpui::test]
fn in_the_smallest_settings_the_chip_says_that_nobody_hears_you(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    let (room, bo) = (c.rooms[0], c.id("Bo"));
    c.picks("Bo", "Talk aside to Bo");
    c.o.cx
        .simulate_resize(size(px(crate::NARROWEST_WINDOW), px(400.0)));
    c.o.press("cmd-,");
    let heading = |c: &mut Call<'_>, says| c.o.cx.debug_bounds(says).is_some();
    c.presses_the_chip();
    c.follows();
    assert!(c.is_held() && heading(&mut c, "aside-heading: Aside: Bo"));
    let deafened = VoiceStateDto {
        self_deaf: true,
        ..seat(bo, room)
    };
    c.sits(room, vec![deafened]);
    assert!(c.is_held() && heading(&mut c, "aside-heading: Deafened"));
    c.lets_go_of_the_chip();
    c.follows();
    assert!(heading(&mut c, "aside-heading: Aside: Bo"));
}

/// It hangs on the chip of one box.
#[gpui::test]
fn the_chips_menu_closes_as_settings_open_and_close(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.o.cx.simulate_resize(size(px(1200.0), px(900.0)));
    c.picks("Bo", "Talk aside to Bo");
    for which in ["open", "close"] {
        c.opens_the_chips_menu();
        c.o.shell(|s, window, cx| s.toggle_settings(window, cx));
        c.o.cx.run_until_parked();
        assert!(tree(c.o.cx).with_role("Menu").is_empty(), "{which}");
    }
}

#[gpui::test]
fn the_chips_menu_makes_way_for_the_search(cx: &mut TestAppContext) {
    let mut c = in_a_call(cx);
    c.o.cx.simulate_resize(size(px(1200.0), px(900.0)));
    c.picks("Bo", "Talk aside to Bo");
    c.opens_the_chips_menu();
    c.o.press("cmd-k");
    assert!(c.o.shell(|s, _, _| s.has_modal()));
    assert!(tree(c.o.cx).with_role("Menu").is_empty());
}

/// Neither has a place in the short form, where Escape would close them unseen.
#[gpui::test]
fn what_hangs_on_the_box_closes_as_the_settings_get_small(cx: &mut TestAppContext) {
    let small = size(px(crate::NARROWEST_WINDOW), px(400.0));
    for keyboard in [false, true] {
        let mut c = in_a_call(cx);
        in_settings(&mut c);
        if keyboard {
            let all = tree(c.o.cx).nodes.into_iter().filter_map(|n| n.label);
            let mut bars = all.filter(|label| label.ends_with(", call details"));
            let bars = bars.next().expect("the bars");
            c.o.tab_to(&bars);
            c.o.press("enter");
        } else {
            let bars = c.o.cx.debug_bounds("voice-signal").expect("the bars");
            c.o.cx.simulate_click(bars.center(), Modifiers::none());
        }
        assert!(c.o.shell(|s, _, _| s.call_details.is_open()));
        c.o.cx.simulate_resize(small);
        c.o.cx.run_until_parked();
        assert!(!c.o.shell(|s, _, _| s.call_details.is_open()));
        assert!(c.o.shell(|s, window, cx| {
            let round = s.round_of_the_large(cx).expect("the settings");
            round[0].contains_focused(window, cx)
        }));
        c.o.press("escape");
        assert!(c.o.shell(|s, _, _| s.settings_popup().is_none()));
    }

    let mut c = in_a_call(cx);
    c.picks("Bo", "Talk aside to Bo");
    in_settings(&mut c);
    c.opens_the_chips_menu();
    c.o.cx.simulate_resize(small);
    c.o.cx.run_until_parked();
    assert!(tree(c.o.cx).with_role("Menu").is_empty());
    c.o.press("escape");
    assert!(c.o.shell(|s, _, _| s.settings_popup().is_none()));
}
