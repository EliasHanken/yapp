use gpui::{TestAppContext, px, size};
use yapp_domain::{ChannelMedium, Role, UserId};

use super::JOIN_AND_THEY_SEE;
use crate::a11y_tree::tree;
use crate::shell::ModalKind;
use crate::shell_fixture::{Opened, open, workspace};
use crate::stage::shell_tests::seat;

#[gpui::test]
fn without_a_community_there_are_three_ways_to_begin(cx: &mut TestAppContext) {
    let mut o = open(cx, Vec::new(), Vec::new());
    fn buttons(o: &mut Opened<'_>) -> Vec<String> {
        let tree = tree(o.cx);
        let lines = tree.children_of(tree.labelled("Ways to begin"));
        let labels = lines.iter().filter_map(|line| line.label.as_deref());
        labels.flat_map(|line| tree.buttons_in(line)).collect()
    }
    let ways = ["Join with a link", "Create a community", "Add friend"];
    assert_eq!(buttons(&mut o), ways[..2]);
    o.shell(|s, _, cx| {
        s.client.pretend_server_has(true, true);
        cx.notify();
    });
    assert_eq!(buttons(&mut o), ways);
    tree(o.cx).explains(&["First you need some people. There are three ways to begin."]);
    for (way, opens) in
        ways.into_iter()
            .zip([ModalKind::NewItem, ModalKind::NewItem, ModalKind::AddFriend])
    {
        o.tab_to(way);
        o.press("enter");
        assert!(o.shell(|s, _, _| s.modal_is(opens)), "{way}");
        o.press("escape");
    }
}

#[gpui::test]
fn the_ways_to_begin_fit_the_smallest_window(cx: &mut TestAppContext) {
    let mut o = open(cx, Vec::new(), Vec::new());
    o.shell(|s, _, cx| {
        s.client.pretend_server_has(true, true);
        cx.notify();
    });
    let wide = px(crate::NARROWEST_WINDOW);
    o.cx.simulate_resize(size(wide, px(400.0)));
    for (way, button) in [
        ("Join with a link", "welcome-join"),
        ("Create a community", "welcome-create"),
        ("Add friend", "welcome-friend"),
    ] {
        o.tab_to(way);
        o.cx.run_until_parked();
        let at = o.cx.debug_bounds(button).expect("drawn");
        let inside = at.right() <= wide && at.bottom() <= px(400.0) && at.top() >= px(0.0);
        assert!(inside, "{way}: {at:?}");
    }
}

#[gpui::test]
fn an_empty_voice_room_says_what_joining_does(cx: &mut TestAppContext) {
    let mut home = workspace("Home", Role::Member, &["lounge", "den"]);
    for room in &mut home.channels {
        room.medium = ChannelMedium::Voice;
    }
    let (lounge, den) = (home.channels[0].id, home.channels[1].id);
    let mut o = open(cx, vec![home], Vec::new());
    let mut says = |seats: Vec<_>| {
        o.shell(|s, _, cx| {
            s.client.pretend_online();
            s.client.pretend_voice(seats);
            cx.notify();
        });
        tree(o.cx).times_said(JOIN_AND_THEY_SEE)
    };
    assert_eq!(says(Vec::new()), 1);
    assert_eq!(
        says(vec![seat(lounge, UserId::new())]),
        0,
        "somebody's in it"
    );
    assert_eq!(
        says(vec![seat(den, UserId::new())]),
        1,
        "only the other one isn't empty"
    );
    o.shell(|s, _, cx| {
        s.client.pretend_voice_unknown();
        cx.notify();
    });
    assert_eq!(tree(o.cx).times_said(JOIN_AND_THEY_SEE), 0, "nobody knows");
}
