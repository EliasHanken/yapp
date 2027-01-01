use gpui::{TestAppContext, px, size};
use yapp_domain::{ChannelId, ChannelMedium, Role, UserId};
use yapp_protocol::welcome::WelcomeDto;

use super::{JOIN_AND_THEY_SEE, ways};
use crate::a11y_tree::tree;
use crate::shell::ModalKind;
use crate::shell_fixture::{Opened, open, workspace};
use crate::stage::shell_tests::seat;
use crate::ui::shortcut::{self, testing::with_both_names};
use crate::welcome_page::WelcomeSheet;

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

/// What the line about talking says and where its button goes, in a community with these rooms.
fn talk_in(o: &mut Opened<'_>) -> Option<(String, bool)> {
    o.shell(|s, _, _| {
        let home = &s.workspaces[0];
        let talk = ways::talk(&s.client, home.id, &ways::rooms_of(home))?;
        Some((talk.words(), talk.room().is_some()))
    })
}

#[gpui::test]
fn how_to_talk_goes_by_whos_where(cx: &mut TestAppContext) {
    let mut home = workspace("Home", Role::Member, &["general", "hangout", "den"]);
    for room in &mut home.channels[1..] {
        room.medium = ChannelMedium::Voice;
    }
    let (hangout, den) = (home.channels[1].id, home.channels[2].id);
    let mut o = open(cx, vec![home], Vec::new());
    let list = "Voice rooms are in the list, like hangout.";
    assert_eq!(talk_in(&mut o), Some((list.into(), true)), "not known yet");
    let mut with = |rooms: &[ChannelId]| {
        o.shell(|s, _, cx| {
            s.client.pretend_online();
            let seats = rooms.iter().map(|room| seat(*room, UserId::new()));
            s.client.pretend_voice(seats.collect());
            cx.notify();
        });
        talk_in(&mut o).expect("a room").0
    };
    assert_eq!(with(&[]), format!("{list} Nobody is in one now."));
    assert_eq!(with(&[den]), "Someone is in den.");
    assert_eq!(with(&[den, hangout]), "Someone is in hangout.", "the first");
    assert_eq!(
        with(&[hangout, den, den]),
        "Someone and Someone are in den."
    );
    let many = [den, den, den, den];
    assert_eq!(with(&many), "Someone, Someone and 2 others are in den.");
}

#[gpui::test]
fn with_no_room_you_start_one_if_you_may(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Member, &["general"]);
    let mut o = open(cx, vec![home], Vec::new());
    assert_eq!(talk_in(&mut o), None);
    o.shell(|s, _, _| {
        let home = &s.workspaces[0];
        s.client.pretend_all_to_run(home.id, home.standing);
    });
    let start = "Start a voice room, and whoever is here can join you.";
    assert_eq!(talk_in(&mut o), Some((start.into(), false)));
}

/// The welcome page of Home, opened from its menu, with nothing written on it.
fn welcome_of_home<'a>(cx: &'a mut TestAppContext) -> Opened<'a> {
    let mut home = workspace("Home", Role::Member, &["general", "hangout"]);
    home.channels[1].medium = ChannelMedium::Voice;
    let mut o = open(cx, vec![home], Vec::new());
    o.shell(|s, window, cx| {
        s.open_welcome(window, cx);
        let sheet = s
            .modal_view::<WelcomeSheet>(ModalKind::Welcome)
            .expect("open");
        sheet.update(cx, |sheet, cx| {
            sheet.pretend_page(WelcomeDto::default(), cx)
        });
    });
    o.cx.run_until_parked();
    o
}

#[gpui::test]
fn from_the_welcome_page_to_the_room_and_to_the_search(cx: &mut TestAppContext) {
    let mut o = welcome_of_home(cx);
    let hangout = o.shell(|s, _, _| s.workspaces[0].channels[1].id);
    o.tab_to("Go to hangout");
    o.press("enter");
    assert!(o.shell(|s, _, _| s.channel == Some(hangout) && !s.modal_is(ModalKind::Welcome)));
    o.shell(|s, window, cx| {
        s.open_welcome(window, cx);
        let sheet = s
            .modal_view::<WelcomeSheet>(ModalKind::Welcome)
            .expect("open");
        sheet.update(cx, |sheet, cx| {
            sheet.pretend_page(WelcomeDto::default(), cx)
        });
    });
    o.tab_to("Search");
    o.press("enter");
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Search)));
}

#[gpui::test]
fn finding_your_way_names_the_key_as_your_system_does(cx: &mut TestAppContext) {
    with_both_names(cx, |cx| {
        let mut o = welcome_of_home(cx);
        let says = format!(
            "Find your way. Press {} and type a person, a channel or what you want to do.",
            shortcut::spoken("mod-k")
        );
        assert!(tree(o.cx).has("ListItem", &says));
        // Its button stays in the page's width.
        let at = |o: &mut Opened<'_>, what| o.cx.debug_bounds(what).expect("drawn");
        let (page, button) = (at(&mut o, "welcome-page"), at(&mut o, "first-day-search"));
        assert!(button.right() <= page.right(), "{button:?} in {page:?}");
    });
}
