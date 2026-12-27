//! How loud someone in voice is for you: the slider and Mute for me in their menu, and
//! the sign beside them.

use yapp_client_core::call::PersonVolume;

use super::*;

impl Rooms<'_> {
    /// Kim's menu, from a right-click on their row in the voice list.
    fn open_kims_menu(&mut self) {
        let kim = self.kim_at();
        self.cx
            .simulate_mouse_down(kim, MouseButton::Right, Modifiers::none());
        self.cx.run_until_parked();
    }

    fn kims_volume(&self) -> PersonVolume {
        self.client.person_volume(self.kim)
    }

    /// What the slider says, if the menu has one.
    fn slider(&mut self) -> Option<String> {
        let tree = a11y_tree::tree(self.cx);
        tree.with_role("Slider").first()?.value.clone()
    }

    /// The label Kim's row is read out with.
    fn kims_row(&mut self) -> String {
        let rows = self.labels("ListItem");
        let kims = rows.into_iter().find(|row| row.starts_with("Kim"));
        kims.expect("in the list")
    }

    /// Whether `selector` is drawn.
    fn drawn(&mut self, selector: String) -> bool {
        self.cx
            .debug_bounds(Box::leak(selector.into_boxed_str()))
            .is_some()
    }

    fn menu_is_open(&mut self) -> bool {
        let shell = self.shell.clone();
        (self.cx).update(|_, cx| shell.read(cx).person_menu.target().is_some())
    }
}

#[gpui::test]
fn anyone_in_voice_can_be_turned_down_with_the_keys_and_the_menu_stays(cx: &mut TestAppContext) {
    // A member, who may do nothing to others there: this is only for themselves.
    let mut r = open(cx, Role::Member);
    r.open_kims_menu();
    assert_eq!(r.slider().as_deref(), Some("100 %"));
    // Up from the end: Mute for me is the last row, the slider above it.
    r.cx.simulate_keystrokes("end up left left left left");
    r.cx.run_until_parked();
    assert_eq!(r.kims_volume(), PersonVolume::new(80));
    assert_eq!(r.slider().as_deref(), Some("80 %"), "still open");
    r.cx.simulate_keystrokes("escape");
    r.cx.run_until_parked();
    assert_eq!(r.kims_row(), "Kim, at 80 % for you");
    let sign = format!("list-volume-{}", r.kim);
    assert!(r.drawn(sign.clone()));

    r.client.set_person_volume(r.kim, PersonVolume::default());
    r.shell.update(r.cx, |_, cx| cx.notify());
    r.cx.run_until_parked();
    assert_eq!(r.kims_row(), "Kim");
    assert!(!r.drawn(sign), "nothing to say about the usual");
}

#[gpui::test]
fn mute_for_me_says_so_beside_them_and_unmuting_brings_their_volume_back(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Member);
    r.client.set_person_volume(r.kim, PersonVolume::new(80));
    r.open_kims_menu();
    r.choose("Mute for me");
    assert!(!r.menu_is_open());
    assert_eq!(r.kims_volume(), PersonVolume::new(80).muted(true));
    assert_eq!(r.kims_row(), "Kim, muted for you");

    r.open_kims_menu();
    assert_eq!(r.slider().as_deref(), Some("Muted"));
    r.choose("Unmute for me");
    assert_eq!(r.kims_volume(), PersonVolume::new(80));
}

#[gpui::test]
fn moving_the_slider_unmutes_them(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Member);
    let muted = PersonVolume::default().muted(true);
    r.client.set_person_volume(r.kim, muted);
    r.open_kims_menu();
    r.cx.simulate_keystrokes("end up right");
    assert_eq!(r.kims_volume(), PersonVolume::new(105));
}

/// The menu hangs in Kim's row, which a moderator can drag to another room.
#[gpui::test]
fn dragging_the_slider_carries_nobody_to_another_room(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Moderator);
    let kim = r.kim_at();
    r.cx.simulate_click(kim, Modifiers::none());
    r.cx.run_until_parked();
    // The rows before it: View profile, Message, (Mention,) Copy username, Block, a line.
    let line = (0..12)
        .map(|i| format!("person-menu-{i}-line"))
        .find(|line| r.drawn(line.clone()))
        .expect("a slider");
    let line = r.cx.debug_bounds(Box::leak(line.into_boxed_str())).unwrap();
    let at = |along: f32| gpui::point(line.left() + line.size.width * along, line.center().y);
    r.press(at(0.5));
    r.move_to(at(0.4));
    r.move_to(at(0.25));
    assert_eq!(r.kims_volume(), PersonVolume::new(50));
    assert_eq!(r.landing(r.studio), None, "nobody is being carried");
    r.let_go(at(0.25));
    assert!(r.menu_is_open());
}

#[gpui::test]
fn it_is_offered_for_others_in_voice_and_on_a_card_only_in_your_call(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Member);
    let me = r.client.user_id();
    let card = |r: &mut Rooms<'_>| {
        let kim = r.client.known_user(r.kim).expect("known");
        let shell = r.shell.clone();
        (r.cx).update(|window, cx| {
            shell.update(cx, |s, cx| {
                s.open_card_more(kim, Default::default(), None, window, cx)
            })
        });
        r.cx.run_until_parked();
        let offered = r.slider().is_some();
        r.cx.simulate_keystrokes("escape");
        offered
    };
    assert!(!card(&mut r), "Kim is in a room and you aren't");
    r.client.pretend_my_seat(seat(me, r.lounge));
    r.shell.update(r.cx, |_, cx| cx.notify());
    r.cx.run_until_parked();
    assert!(card(&mut r), "you share a call");

    let own = r.at(format!("in-voice-{me}"));
    r.cx.simulate_mouse_down(own, MouseButton::Right, Modifiers::none());
    r.cx.run_until_parked();
    assert!(r.menu_is_open());
    assert_eq!(r.slider(), None, "not on yourself");
}

#[gpui::test]
fn someone_you_blocked_is_muted_the_sign_says_why_and_you_can_hear_them_again(
    cx: &mut TestAppContext,
) {
    let mut r = open(cx, Role::Member);
    r.client.pretend_blocked(r.kim);
    r.shell.update(r.cx, |_, cx| cx.notify());
    r.cx.run_until_parked();
    assert_eq!(r.kims_row(), "Kim, blocked: muted for you");
    assert!(r.drawn(format!("list-volume-{}", r.kim)));

    r.open_kims_menu();
    assert_eq!(r.slider().as_deref(), Some("Muted"));
    r.choose("Unmute for me");
    assert_eq!(r.kims_volume(), PersonVolume::default());
    assert_eq!(r.kims_row(), "Kim");
}

#[gpui::test]
fn enter_on_someone_muted_only_unmutes_them(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Member);
    let quiet = PersonVolume::new(80);
    r.client.set_person_volume(r.kim, quiet.muted(true));
    r.open_kims_menu();
    r.cx.simulate_keystrokes("end up enter");
    r.cx.run_until_parked();
    assert_eq!(r.kims_volume(), quiet);
    assert!(r.menu_is_open());
    r.cx.simulate_keystrokes("enter");
    assert_eq!(r.kims_volume(), PersonVolume::default(), "then the usual");
}

#[gpui::test]
fn the_menu_closes_when_they_leave_and_gives_the_keys_back(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Member);
    let before = r.cx.update(|window, cx| window.focused(cx));
    r.open_kims_menu();
    assert_ne!(r.cx.update(|window, cx| window.focused(cx)), before);
    r.client.pretend_voice(Vec::new());
    r.shell.update(r.cx, |_, cx| cx.notify());
    r.cx.run_until_parked();
    assert!(!r.menu_is_open());
    assert_eq!(r.cx.update(|window, cx| window.focused(cx)), before);
}
