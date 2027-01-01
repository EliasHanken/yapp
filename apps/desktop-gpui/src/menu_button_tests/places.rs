//! The places in the shell.

use gpui::{Modifiers, MouseButton, TestAppContext, point, px, size};
use time::{Duration, OffsetDateTime};
use yapp_client_core::call::YourCamera;
use yapp_client_core::play_cards::testing::a_card;
use yapp_domain::{
    ChannelMedium, ClientMessageId, PollChoice, PollOptionId, Role, ScheduledMessageId, SectionId,
};
use yapp_protocol::http::MessageDto;
use yapp_protocol::polls::{PollDto, PollOptionDto};
use yapp_protocol::scheduled::ScheduledMessageDto;
use yapp_protocol::sections::SectionDto;

use super::{click, middle_of, open_now, problem_with, toggles};
use crate::at_rest;
use crate::call_controls::shell_tests::in_call;
use crate::call_menu::shell_tests::with_devices;
use crate::channel_events::testing::an_event;
use crate::send_menu::SendPage;
use crate::shell_fixture::{Opened, message, open, person, seq, workspace};

/// #general with a message of Kim's that names Kim, a poll and an event of yours, one message
/// of yours waiting to be sent, and a section you may arrange. The Details are open.
fn general(cx: &mut TestAppContext) -> (Opened<'_>, SectionId) {
    let mut home = workspace("Home", Role::Owner, &["general", "design"]);
    let section = SectionId::new();
    home.sections = vec![SectionDto {
        id: section,
        name: "Work".into(),
        channels: vec![home.channels[1].id],
    }];
    let (ws, channel) = (home.id, home.channels[0].id);
    let kim = person("Kim");
    let said = message(channel, 1, &kim, "@kim hello");
    let mut o = open(cx, vec![home], vec![said]);
    o.cx.simulate_resize(size(px(1400.0), px(1000.0)));
    let me = o.shell(|s, _, _| s.client.user());
    let option = |text: &str| PollOptionDto {
        id: PollOptionId::new(),
        text: text.into(),
        votes: 0,
    };
    let poll = MessageDto {
        poll: Some(PollDto {
            options: vec![option("Pizza"), option("Sushi")],
            choice: PollChoice::One,
            ends_at: None,
            closed: false,
            voters: 0,
            mine: None,
        }),
        ..message(channel, 2, &me, "Dinner?")
    };
    let mut event = an_event("Games", OffsetDateTime::now_utc() + Duration::hours(3));
    (event.made_by, event.channel_id) = (me.clone(), channel);
    event.message_seq = seq(3);
    let gathering = MessageDto {
        id: event.message_id,
        event: Some(Box::new(event.clone())),
        ..message(channel, 3, &me, "Event: Games")
    };
    let asks = MessageDto {
        play: Some(Box::new(a_card("Chess", Some(2)))),
        ..message(channel, 4, &me, "Wants to play Chess.")
    };
    let cache = o.cache.clone();
    (o.rt
        .block_on(cache.apply_messages(vec![poll, gathering, asks])))
    .expect("kept");
    let waiting = ScheduledMessageDto {
        id: ScheduledMessageId::new(),
        channel_id: channel,
        client_message_id: ClientMessageId::new(),
        body: "standup".into(),
        reply_to: None,
        thread_root: None,
        silent: false,
        send_at: OffsetDateTime::now_utc() + Duration::days(1),
        failed: None,
    };
    o.shell(|s, window, cx| {
        s.client.pretend_online();
        s.client.pretend_server_has_sections_for_tests();
        s.client.pretend_scheduled(vec![waiting]);
        s.client.pretend_events(Some(vec![event]), &[ws]);
        s.refresh_list();
        s.events_changed(cx);
        s.focus_composer(window, cx);
    });
    o.cx.simulate_input("half a thought");
    // What's read late moves the messages by a few pixels, and a press meets nothing then.
    o.run_jobs();
    (o, section)
}

/// The id of the `nth` message on screen, as its buttons are named by.
fn message_of(o: &mut Opened<'_>, nth: usize) -> String {
    o.shell(|s, _, _| {
        let row = s.list.as_mut().and_then(|l| l.row(nth)).expect("a message");
        row.id.expect("sent").to_string()
    })
}

#[gpui::test]
fn in_a_channel(cx: &mut TestAppContext) {
    let (mut o, section) = general(cx);
    let (poll, event) = (message_of(&mut o, 1), message_of(&mut o, 2));
    let card = message_of(&mut o, 3);
    let mut wrong = Vec::new();
    for button in [
        "workspace-name".to_owned(),
        format!("section-menu-{section}"),
        "composer-actions-button".into(),
        "composer-add".into(),
        "composer-format".into(),
        "composer-emoji".into(),
        "composer-scheduled".into(),
        "send-options".into(),
        format!("poll-more-{poll}"),
        format!("event-more-{event}"),
        format!("play-more-{card}"),
    ] {
        let at = middle_of(o.cx, &button);
        wrong.extend(problem_with(o.cx, at).map(|why| format!("{button}: {why}")));
    }
    // The first message's: its text begins with a mention, and pointing at it shows its
    // buttons.
    let text = o.cx.debug_bounds("text-0").expect("drawn");
    let mention = point(text.left() + px(12.0), text.center().y);
    wrong.extend(problem_with(o.cx, mention).map(|why| format!("a mention: {why}")));
    o.cx.simulate_mouse_move(text.center(), None, Default::default());
    let more = middle_of(o.cx, "More");
    wrong.extend(problem_with(o.cx, more).map(|why| format!("a message's More: {why}")));
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A menu, a list or a card from a button rests once it's there, and when it's gone.
#[gpui::test]
fn what_a_button_opens_rests(cx: &mut TestAppContext) {
    let (mut o, section) = general(cx);
    at_rest::watch(&o.shell, o.cx);
    let (poll, event) = (message_of(&mut o, 1), message_of(&mut o, 2));
    let mut wrong = Vec::new();
    for button in [
        "workspace-name".to_owned(),
        format!("section-menu-{section}"),
        "composer-actions-button".into(),
        "composer-add".into(),
        "composer-format".into(),
        "composer-emoji".into(),
        "send-options".into(),
        format!("poll-more-{poll}"),
        format!("event-more-{event}"),
    ] {
        let at = middle_of(o.cx, &button);
        click(o.cx, at);
        wrong.extend(at_rest::wrongs(o.cx, &format!("{button}, open"), &[]));
        click(o.cx, at);
        wrong.extend(at_rest::wrongs(o.cx, &format!("{button}, closed"), &[]));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[gpui::test]
fn one_press_on_another_button_closes_the_first_and_opens_the_second(cx: &mut TestAppContext) {
    let (mut o, _) = general(cx);
    let (poll, event) = (message_of(&mut o, 1), message_of(&mut o, 2));
    let (poll, event) = (format!("poll-more-{poll}"), format!("event-more-{event}"));
    let mut wrong = Vec::new();
    for (first, second) in [
        ("composer-add", "send-options"),
        // Two pages of the same menu.
        ("composer-scheduled", "send-options"),
        ("send-options", "composer-scheduled"),
        (poll.as_str(), event.as_str()),
        ("workspace-name", "send-options"),
    ] {
        let (a, b) = (middle_of(o.cx, first), middle_of(o.cx, second));
        click(o.cx, b);
        let wanted = open_now(o.cx);
        click(o.cx, b);
        click(o.cx, a);
        click(o.cx, b);
        let got = open_now(o.cx);
        if got != wanted {
            wrong.push(format!("{first}, then {second}: {got:?}, not {wanted:?}"));
        }
        o.cx.simulate_keystrokes("escape");
        o.cx.run_until_parked();
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[gpui::test]
fn in_a_call(cx: &mut TestAppContext) {
    let mut o = in_call(cx, YourCamera::Off);
    with_devices(&mut o);
    toggles(o.cx, "stage-more");
}

#[gpui::test]
fn someone_in_a_voice_room(cx: &mut TestAppContext) {
    let mut home = workspace("Home", Role::Owner, &["general", "lounge"]);
    home.channels[1].medium = ChannelMedium::Voice;
    let (general, lounge) = (home.channels[0].id, home.channels[1].id);
    let kim = person("Kim");
    let said = message(general, 1, &kim, "hello");
    let mut o = open(cx, vec![home], vec![said]);
    let seat = serde_json::json!({ "user_id": kim.id, "channel_id": lounge });
    let seat = serde_json::from_value(seat).expect("a seat");
    o.shell(|s, _, cx| {
        s.client.pretend_online();
        s.client.pretend_voice(vec![seat]);
        cx.notify();
    });
    let row = format!("in-voice-{}", kim.id);
    toggles(o.cx, &row);
    // From a right-click too, a press on the row only closes it.
    let (at, before) = (middle_of(o.cx, &row), open_now(o.cx));
    let right = gpui::MouseButton::Right;
    o.cx.simulate_mouse_down(at, right, Default::default());
    o.cx.simulate_mouse_up(at, right, Default::default());
    assert_ne!(open_now(o.cx), before);
    // Beside the menu: its corner is at the pointer, and a press there is on the menu.
    click(o.cx, at - gpui::point(gpui::px(40.0), gpui::px(0.0)));
    assert_eq!(open_now(o.cx), before);
}

/// ⇧⌘J's "Send later" opens the menu of Send's options on another page than their button does.
#[gpui::test]
fn the_send_options_close_whichever_page_they_are_on(cx: &mut TestAppContext) {
    let (mut o, _) = general(cx);
    let button = middle_of(o.cx, "send-options");
    let before = open_now(o.cx);
    o.shell(|s, window, cx| s.toggle_send_menu(SendPage::Later, None, window, cx));
    o.cx.run_until_parked();
    assert_ne!(open_now(o.cx), before);
    click(o.cx, button);
    assert_eq!(open_now(o.cx), before);
    click(o.cx, button);
    assert_ne!(open_now(o.cx), before, "the next press opens them");
}

/// Only a left press goes on to click the button, so only that one is kept.
#[gpui::test]
fn a_right_press_on_the_button_does_not_cost_the_next_left_one(cx: &mut TestAppContext) {
    let (o, _) = general(cx);
    let mut wrong = Vec::new();
    for button in ["composer-actions-button", "composer-add", "send-options"] {
        let at = middle_of(o.cx, button);
        click(o.cx, at);
        let wanted = open_now(o.cx);
        o.cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        o.cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
        o.cx.run_until_parked();
        if open_now(o.cx) == wanted {
            wrong.push(format!("{button}: a right press doesn't close it"));
        }
        click(o.cx, at);
        let got = open_now(o.cx);
        if got != wanted {
            wrong.push(format!("{button}: {got:?}, not {wanted:?}"));
        }
        o.cx.simulate_keystrokes("escape");
        o.cx.run_until_parked();
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
