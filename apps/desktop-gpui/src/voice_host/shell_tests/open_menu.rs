//! Kim's menu while the call goes on around it: rows come and go, and it's drawn again and
//! again, but a press on it is never lost to that, nor becomes another one.

use super::*;

impl Rooms<'_> {
    fn right_click_kim(&mut self) {
        let kim = self.kim_at();
        self.cx
            .simulate_mouse_down(kim, MouseButton::Right, Modifiers::none());
        self.cx
            .simulate_mouse_up(kim, MouseButton::Right, Modifiers::none());
        self.cx.run_until_parked();
    }

    fn row(&mut self, label: &str) -> Point<Pixels> {
        self.at(format!("menu: {label}"))
    }

    fn open_for_kim(&mut self) -> bool {
        let shell = self.shell.clone();
        (self.cx).update(|_, cx| shell.read(cx).person_menu.target().is_some())
    }

    /// Whether Mention is among the rows, above the ones for voice.
    fn mention_is_offered(&mut self, offered: bool) {
        let (shell, lounge) = (self.shell.clone(), self.lounge);
        (self.cx).update(|_, cx| {
            shell.update(cx, |s, cx| {
                s.channel = offered.then_some(lounge);
                cx.notify();
            })
        });
        self.cx.run_until_parked();
    }
}

#[gpui::test]
fn the_call_drawing_again_during_a_click_changes_nothing(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Moderator);
    r.right_click_kim();
    let move_to = r.row("Move to");
    r.press(move_to);
    for _ in 0..3 {
        r.shell.update(r.cx, |_, cx| cx.notify());
        r.cx.run_until_parked();
    }
    r.let_go(move_to);
    assert!(r.open_for_kim());
    assert!(r.labels("MenuItem").iter().any(|l| l.starts_with("Studio")));
}

#[gpui::test]
fn a_second_click_in_the_same_place_keeps_the_menu(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Moderator);
    r.right_click_kim();
    let move_to = r.row("Move to");
    for click in 1..=2 {
        r.cx.simulate_click(move_to, Modifiers::none());
        r.cx.run_until_parked();
        assert!(r.open_for_kim(), "after click {click}");
        assert!(
            r.labels("MenuItem").iter().any(|l| l.starts_with("Studio")),
            "after click {click}"
        );
    }
}

#[gpui::test]
fn a_row_that_goes_during_a_press_never_makes_it_another_one(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Moderator);
    r.mention_is_offered(true);
    r.right_click_kim();
    let mute = r.row("Mute for everyone");
    r.press(mute);
    r.mention_is_offered(false);
    r.let_go(mute);
    let shell = r.shell.clone();
    let asks = (r.cx).update(|_, cx| shell.read(cx).confirming.is_some());
    assert!(!asks, "Disconnect was never pressed");
    assert!(r.open_for_kim());
}

#[gpui::test]
fn a_room_made_while_the_rooms_are_open_leaves_the_keys_where_they_were(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Moderator);
    r.right_click_kim();
    r.choose("Move to");
    r.cx.simulate_keystrokes("left right");
    let shell = r.shell.clone();
    (r.cx).update(|_, cx| {
        shell.update(cx, |s, cx| {
            let mut attic = s.workspaces[0].channels[0].clone();
            attic.id = ChannelId::new();
            attic.name = "Attic".into();
            s.workspaces[0].channels.insert(0, attic);
            cx.notify();
        })
    });
    r.cx.run_until_parked();
    let rooms = r.items_in("Move Kim to");
    assert_eq!(rooms, ["Attic", "Lounge", "Studio", "Office"]);
    let tree = a11y_tree::tree(r.cx);
    let lit = tree
        .nodes
        .iter()
        .find(|n| Some(&n.key) == tree.active.as_ref());
    assert_eq!(lit.and_then(|n| n.label.as_deref()), Some("Studio"));
}

#[gpui::test]
fn once_they_leave_voice_only_what_was_about_it_closes(cx: &mut TestAppContext) {
    let mut r = open(cx, Role::Moderator);
    let leaves = |r: &mut Rooms<'_>| {
        let shell = r.shell.clone();
        r.client.pretend_voice(Vec::new());
        r.cx.update(|_, cx| shell.update(cx, |_, cx| cx.notify()));
        r.cx.run_until_parked();
    };
    // From their name in a message, the menu is about more than voice.
    let kim = r.client.known_user(r.kim).expect("known");
    let shell = r.shell.clone();
    (r.cx).update(|window, cx| {
        shell.update(cx, |s, cx| {
            s.open_person_menu_at(kim, Point::default(), window, cx)
        })
    });
    r.cx.run_until_parked();
    r.choose("Move to");
    assert_eq!(r.labels("Menu").len(), 2);
    leaves(&mut r);
    assert_eq!(r.labels("Menu"), ["Kim"]);
    // The keys are still the menu's.
    r.cx.simulate_keystrokes("home enter");
    r.cx.run_until_parked();
    assert!(!r.open_for_kim(), "Message was chosen");

    // From their row in the voice list, it goes with the row.
    r.client.pretend_voice(vec![seat(r.kim, r.lounge)]);
    r.cx.update(|_, cx| shell.update(cx, |_, cx| cx.notify()));
    r.cx.run_until_parked();
    r.right_click_kim();
    r.choose("Move to");
    leaves(&mut r);
    assert!(r.labels("Menu").is_empty());
}
