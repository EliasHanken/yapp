//! The open card in the window: Join joins, it follows what changes, and a banner that
//! couldn't be had is tried again.

use std::time::Duration;

use gpui::{Modifiers, TestAppContext};
use yapp_client_core::ClientEvent;
use yapp_domain::{
    ChannelMedium, ChannelUse, Level, ProfileImageId, Role as WorkspaceRole, UserId,
};
use yapp_protocol::http::VoiceStateDto;

use super::*;
use crate::a11y_tree;
use crate::room_row::tests::asked;
use crate::shell_fixture::{Opened, not_for_you, open, person, workspace};

fn seat(user: UserId, room: ChannelId) -> VoiceStateDto {
    let seat = serde_json::json!({ "user_id": user, "channel_id": room });
    serde_json::from_value(seat).expect("a seat")
}

/// #general, and two rooms: lounge and focus.
fn home(cx: &mut TestAppContext) -> (Opened<'_>, [ChannelId; 2]) {
    let mut home = workspace(
        "Home",
        WorkspaceRole::Member,
        &["general", "lounge", "focus"],
    );
    let [_, lounge, focus] = &mut home.channels[..] else {
        unreachable!("three of them");
    };
    (lounge.medium, focus.medium) = (ChannelMedium::Voice, ChannelMedium::Voice);
    let rooms = [lounge.id, focus.id];
    let mut o = open(cx, vec![home], Vec::new());
    o.shell(|s, _, _| s.client.pretend_online());
    (o, rooms)
}

fn show(o: &mut Opened<'_>, user: &UserDto) {
    let at = gpui::point(gpui::px(40.0), gpui::px(40.0));
    let user = user.clone();
    o.shell(|s, window, cx| s.open_profile_card(user, Opener::Author, at, window, cx));
}

fn card<R>(o: &mut Opened<'_>, f: impl FnOnce(&mut OpenCard) -> R) -> R {
    o.shell(|s, _, cx| {
        cx.notify();
        f(s.profile_card.open.as_mut().expect("a card"))
    })
}

#[gpui::test]
fn join_on_a_card_joins_once_it_could_be_seen(cx: &mut TestAppContext) {
    let (mut o, [lounge, _]) = home(cx);
    let ida = person("Ida");
    let room = o.shell(|s, _, _| {
        s.client.pretend_voice(vec![seat(ida.id, lounge)]);
        s.channel
    });
    show(&mut o, &ida);
    let join = o.cx.debug_bounds("JoinVoice").expect("drawn").center();
    o.cx.simulate_click(join, Modifiers::none());
    assert_eq!(asked(&mut o), [], "it has only just turned up");
    o.cx.executor().advance_clock(Duration::from_secs(1));
    o.cx.simulate_click(join, Modifiers::none());
    o.cx.run_until_parked();
    assert_eq!(asked(&mut o), [(lounge, false)]);
    o.shell(|s, _, _| {
        assert!(!s.profile_card.is_open());
        assert_eq!(s.channel, room, "as in Details, you stay where you are");
    });
}

#[gpui::test]
fn a_card_offers_no_way_into_a_room_only_others_may_join(cx: &mut TestAppContext) {
    let (mut o, [lounge, _]) = home(cx);
    let ida = person("Ida");
    o.shell(|s, _, _| {
        s.client.pretend_voice(vec![seat(ida.id, lounge)]);
        let home = s.workspaces[0].id;
        (s.client).pretend_access(home, lounge, not_for_you(ChannelUse::Join));
    });
    show(&mut o, &ida);
    assert!(o.cx.debug_bounds("JoinVoice").is_none());
    let room = o.shell(|s, _, _| s.voice_room_of(ida.id).map(|(_, name)| name));
    assert_eq!(room.as_deref(), Some("lounge"), "the card still names it");
}

#[gpui::test]
fn in_another_call_the_card_says_switch_and_the_keyboard_works(cx: &mut TestAppContext) {
    let (mut o, [lounge, focus]) = home(cx);
    let ida = person("Ida");
    o.shell(|s, _, _| {
        let seats = vec![seat(ida.id, lounge), seat(s.client.user_id(), focus)];
        s.client.pretend_voice(seats);
    });
    show(&mut o, &ida);
    o.tab_to("Switch to lounge");
    o.press("enter");
    assert_eq!(asked(&mut o), [(lounge, false)]);
}

#[gpui::test]
fn your_own_card_goes_to_your_room_without_joining(cx: &mut TestAppContext) {
    let (mut o, [lounge, _]) = home(cx);
    let me = o.shell(|s, _, _| {
        let me = s.client.user().clone();
        s.client.pretend_voice(vec![seat(me.id, lounge)]);
        me
    });
    show(&mut o, &me);
    o.tab_to("Go to lounge");
    o.press("enter");
    assert_eq!(asked(&mut o), []);
    assert_eq!(o.shell(|s, _, _| s.channel), Some(lounge));
}

#[gpui::test]
fn an_open_card_asks_again_when_they_change_or_a_block_does(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    let ida = person("Ida");
    show(&mut o, &ida);
    let asks = |o: &mut Opened<'_>, event| {
        let whose = ida.id;
        assert!(o.until(|s| !s.is_asking(whose)), "the last one ended");
        card(o, |card| {
            card.profile = Known::Here(ProfileDto::default_for(card.user.clone()));
        });
        o.shell(|s, _, cx| s.on_event(event, cx));
        card(o, |card| {
            assert!(matches!(card.profile, Known::Here(_)), "still shown");
        });
        o.shell(|s, _, _| s.is_asking(whose))
    };
    let changed = |user_id| Some(ClientEvent::UserChanged { user_id });
    assert!(asks(&mut o, changed(ida.id)));
    assert!(!asks(&mut o, changed(UserId::new())), "someone else");
    assert!(asks(&mut o, Some(ClientEvent::BlocksChanged)));
    assert!(asks(&mut o, None), "events were missed");
    assert!(!asks(&mut o, Some(ClientEvent::PresenceChanged)));
}

#[gpui::test]
fn a_banner_that_failed_is_tried_again_by_a_later_card(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    let ida = person("Ida");
    let profile = ProfileDto {
        banner: Some(ProfileImageId::new()),
        ..ProfileDto::default_for(ida.clone())
    };
    let look = |o: &mut Opened<'_>| {
        show(o, &ida);
        card(o, |card| card.profile = Known::Here(profile.clone()));
        o.shell(|s, _, _| s.profile_images.failed_banners())
    };
    look(&mut o);
    assert!(o.until(|s| s.profile_images.failed_banners() == 1));
    assert_eq!(look(&mut o), 1, "left alone for now");
    o.cx.executor().advance_clock(Duration::from_secs(61));
    assert_eq!(look(&mut o), 0, "on its way again");
}

#[gpui::test]
fn with_the_sidebar_away_your_card_opens_beside_your_picture(cx: &mut TestAppContext) {
    let (mut o, _) = home(cx);
    let picture = o.cx.debug_bounds("your-picture").expect("drawn");
    o.shell(|s, window, cx| {
        s.toggle_sidebar(window, cx);
        s.write_status(window, cx)
    });
    o.cx.run_until_parked();
    let card = o.cx.debug_bounds("profile-card").expect("opened");
    assert!(
        card.left() >= picture.right(),
        "{card:?} beside {picture:?}"
    );
    assert!(card.top() < picture.bottom());
}

/// What has the keys, by name.
fn at_keys(o: &mut Opened<'_>) -> Option<String> {
    let tree = a11y_tree::tree(o.cx);
    let mut on = (tree.nodes.iter()).filter(|n| Some(&n.key) == tree.focus.as_ref());
    on.next().and_then(|n| n.label.clone())
}

/// By keyboard nothing is pressed beside the card, which closes it for the mouse: a dialog
/// or a question from its More menu closes it all the same, and can be answered.
#[gpui::test]
fn a_question_from_the_more_menu_by_keyboard_takes_the_cards_place(cx: &mut TestAppContext) {
    let place = workspace("Home", WorkspaceRole::Moderator, &["general"]);
    let id = place.id;
    let mut o = open(cx, vec![place], Vec::new());
    let ida = person("Ida");
    o.shell(|s, _, _| {
        s.client.pretend_online();
        s.client.channel_bans_for_tests(true);
        let levels = &[(ida.id, Level::Member)];
        s.member_roles.arrived_for_tests(id, levels);
    });
    let writing = Some("Message #general".to_owned());
    for (row, role, title, answer) in [
        (
            "Keep out of #general…",
            "Dialog",
            "Keep Ida out of #general",
            "Keep them out",
        ),
        ("Block", "AlertDialog", "Block Ida?", "Block"),
    ] {
        o.shell(|s, window, cx| s.focus_composer(window, cx));
        show(&mut o, &ida);
        o.tab_to("More for Ida");
        o.press("enter");
        o.cx.run_until_parked();
        let tree = a11y_tree::tree(o.cx);
        let rows = tree.with_role("MenuItem");
        let at = rows.iter().position(|n| n.label.as_deref() == Some(row));
        for _ in 0..rows.len() - at.unwrap_or_else(|| panic!("no {row}")) {
            o.cx.simulate_keystrokes("up");
        }
        o.cx.simulate_keystrokes("enter");
        o.cx.run_until_parked();
        assert!(!o.shell(|s, _, _| s.profile_card.is_open()), "{row}");
        let tree = a11y_tree::tree(o.cx);
        assert_eq!(tree.one(role).label.as_deref(), Some(title));
        o.tab_to(answer);
        o.cx.simulate_keystrokes("escape");
        o.cx.run_until_parked();
        assert_eq!(at_keys(&mut o), writing, "after {row}");
    }
}
