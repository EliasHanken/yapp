//! The card by the keyboard alone.

use super::*;

impl Here<'_> {
    /// What a screen reader says of the second one by itself.
    fn said(&mut self) -> Vec<String> {
        let tree = a11y_tree::tree(self.o.cx);
        let said = tree.said().into_iter().map(|(_, words)| words.to_owned());
        said.filter(|words| words.starts_with("Work")).collect()
    }

    fn has_keys(&mut self) -> Option<String> {
        let tree = a11y_tree::tree(self.o.cx);
        let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
        on.and_then(|n| n.label.clone())
    }

    fn press(&mut self, keys: &'static str) {
        self.o.press(keys);
        self.o.cx.run_until_parked();
    }

    /// The keys are on the second icon, and ⌘I opened its card.
    fn opened_by_key(&mut self) {
        self.o.tab_to("Workspace Work");
        self.press("cmd-i");
        self.answered();
        assert!(self.card().is_some(), "it's open");
    }
}

#[gpui::test]
fn a_key_on_the_icon_opens_it_and_closes_it(cx: &mut TestAppContext) {
    let ida = person("Ida");
    let mut h = two(cx, std::slice::from_ref(&ida));
    h.online(std::slice::from_ref(&ida));
    let details = h.o.shell(|s, _, _| s.left_at.details_open);
    let says = "says what's going on there";
    assert_eq!(
        a11y_tree::tree(h.o.cx).times_said(says),
        2,
        "each icon tells of it"
    );
    h.opened_by_key();
    assert_eq!(h.lines(), ["1 online"], "who is there was asked for");
    let (icon, card) = (h.icon(1), h.card().expect("open"));
    assert!(card.left() >= icon.right(), "beside the rail");
    assert!((card.top() - icon.top()).abs() < px(4.0), "level with it");
    for closes in ["cmd-i", "escape"] {
        assert!(h.card().is_some(), "before {closes}");
        h.press(closes);
        assert!(h.card().is_none(), "{closes}");
        assert_eq!(h.has_keys().as_deref(), Some("Workspace Work"), "{closes}");
        h.press("cmd-i");
    }
    let now = h.o.shell(|s, _, _| s.left_at.details_open);
    assert_eq!(now, details, "on an icon it isn't the key for Details");
}

#[gpui::test]
fn a_screen_reader_says_it_once_all_of_it_is_there(cx: &mut TestAppContext) {
    let people = ["Ida", "Lise"].map(person);
    let mut work = workspace("Work", Role::Member, &["general", "Helpdesk"]);
    work.channels[0].latest_seq = seq(1);
    work.channels[1].medium = ChannelMedium::Voice;
    let (general, helpdesk) = (work.channels[0].id, work.channels[1].id);
    let mut h = here(
        cx,
        vec![workspace("Home", Role::Member, &["general"]), work],
    );
    h.there(1, &people);
    h.online(&people);
    h.arrived(vec![message(general, 1, &people[0], "hello")]);
    let client = h.o.shell(|s, _, _| s.client.clone());
    (h.o.rt.block_on(client.pretend_people(people.to_vec()))).expect("kept");
    let seats = vec![sit(people[0].id, helpdesk)];
    h.o.shell(|s, _, cx| {
        s.client.pretend_voice(seats);
        cx.notify();
    });
    h.o.tab_to("Workspace Work, unread, 1 in voice");
    h.server.hangs(true);
    h.press("cmd-i");
    assert_eq!(h.said(), [""; 0], "not in two parts");
    h.server.hangs(false);
    h.answered();
    let all = "Work. 2 online. Ida in Helpdesk. Unread in 1 channel";
    assert_eq!(h.said(), [all]);
    assert!(a11y_tree::tree(h.o.cx).has("Tooltip", all), "to read again");
    // Not again with each change while it's open.
    h.after(3_100);
    h.online(&people[..1]);
    assert_eq!(h.lines()[0], "1 online");
    assert_eq!(h.said(), [""; 0]);
}

#[gpui::test]
fn it_goes_as_the_keys_go_on(cx: &mut TestAppContext) {
    let mut h = two(cx, &[]);
    h.opened_by_key();
    h.press("tab");
    assert!(h.card().is_none(), "Tab");
    h.o.tab_to("Workspace Work");
    assert!(h.card().is_none(), "nor is it there again");
    h.press("cmd-i");
    h.press("shift-f10");
    assert!(a11y_tree::tree(h.o.cx).has("Menu", "Work"));
    assert!(h.card().is_none(), "nothing lies over the menu");
    h.press("escape");
    h.press("cmd-i");
    assert!(h.card().is_some());
    h.press("enter");
    assert_eq!(h.o.shell(|s, _, _| s.ws_ix), 1);
    assert!(h.card().is_none(), "you went there");
}

#[gpui::test]
fn there_is_one_card_the_keys_or_the_pointers(cx: &mut TestAppContext) {
    let mut h = two(cx, &[]);
    h.point_at(1);
    h.o.shell(|s, window, cx| window.focus(&s.rail.keys[0], cx));
    h.press("cmd-i");
    h.answered();
    let first = h.icon(0).top();
    let card = h.card().expect("the keys' one");
    assert!((card.top() - first).abs() < px(4.0), "{card:?}");
    let count = |h: &mut Here<'_>| {
        let tree = a11y_tree::tree(h.o.cx);
        tree.with_role("Tooltip").len()
    };
    assert_eq!(count(&mut h), 1);
    h.move_to(point(px(400.0), px(300.0)));
    assert!(h.card().is_some(), "the pointer that leaves takes nothing");
    h.point_at(0);
    assert_eq!(count(&mut h), 1, "nor does it on the same icon");
    h.point_at(1);
    let card = h.card().expect("the pointer's one");
    assert!(card.top() > first + px(8.0));
    assert_eq!(count(&mut h), 0, "it says nothing: the icon does");
}

#[gpui::test]
fn the_icons_menu_has_it_too(cx: &mut TestAppContext) {
    let mut h = two(cx, &[]);
    let before = h.o.cx.update(|window, cx| window.focused(cx));
    let at = h.icon(1).center();
    let none = Modifiers::none();
    h.o.cx.simulate_mouse_down(at, MouseButton::Right, none);
    h.o.cx.simulate_mouse_up(at, MouseButton::Right, none);
    h.o.cx.run_until_parked();
    let row = h.bounds("menu: What's going on".into()).expect("its row");
    h.o.cx.simulate_click(row.center(), none);
    h.o.cx.run_until_parked();
    h.answered();
    assert!(h.card().is_some());
    h.press("escape");
    assert!(h.card().is_none());
    let now = h.o.cx.update(|window, cx| window.focused(cx));
    assert_eq!(now, before, "the keys are back where they were");
    // The key it shows works in it too.
    h.o.tab_to("Workspace Work");
    h.press("shift-f10");
    h.press("cmd-i");
    assert!(h.card().is_some());
    assert!(!a11y_tree::tree(h.o.cx).has("Menu", "Work"));
}

#[gpui::test]
fn it_goes_with_its_workspace(cx: &mut TestAppContext) {
    let mut h = two(cx, &[]);
    h.opened_by_key();
    h.o.shell(|s, _, cx| {
        s.workspaces.remove(1);
        cx.notify();
    });
    h.o.cx.run_until_parked();
    assert!(h.card().is_none());
    assert!(h.o.shell(|s, _, _| s.pointed.over.is_none()));
}

/// Said a moment ago, and then somebody was removed: it isn't found there longer than on the card.
#[gpui::test]
fn whats_said_goes_as_it_goes_from_the_card(cx: &mut TestAppContext) {
    let people = ["Ida", "Lise"].map(person);
    for hangs in [false, true] {
        let mut h = two(cx, &people);
        h.online(&people);
        // A screen reader is there.
        a11y_tree::tree(h.o.cx);
        h.opened_by_key();
        assert_eq!(h.said(), ["Work. 2 online"], "{hangs}");
        h.server.hangs(hangs);
        h.there(1, &people[..1]);
        h.tell(ClientEvent::ChannelsChanged);
        match hangs {
            true => h.after(1_100),
            false => h.answered(),
        }
        assert_eq!(h.said(), [""; 0], "{hangs}");
        h.server.hangs(false);
        h.answered();
        assert_eq!(h.lines(), ["1 online"], "{hangs}");
    }
}

/// The row in the sidebar you came from is gone by the time you press Escape.
#[gpui::test]
fn the_keys_stay_on_the_icon_if_what_had_them_is_gone(cx: &mut TestAppContext) {
    let mut h = two(cx, &[]);
    h.o.tab_to("Channel news");
    let at = h.icon(1).center();
    let none = Modifiers::none();
    h.o.cx.simulate_mouse_down(at, MouseButton::Right, none);
    h.o.cx.simulate_mouse_up(at, MouseButton::Right, none);
    h.o.cx.run_until_parked();
    h.press("cmd-i");
    assert!(h.card().is_some());
    h.o.shell(|s, _, cx| {
        s.workspaces[0].channels.pop();
        cx.notify();
    });
    h.press("escape");
    assert!(h.card().is_none());
    assert_eq!(h.has_keys().as_deref(), Some("Workspace Work"));
}
