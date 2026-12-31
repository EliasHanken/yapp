//! A double-click on a row of the side bar joins its call, as its Join does.

use gpui::{MouseDownEvent, MouseUpEvent};
use yapp_client_core::IncomingCall;
use yapp_client_core::cache::DirectView;
use yapp_domain::{Seq, Standing};
use yapp_protocol::channel_access::ChannelAccessDto;
use yapp_protocol::http::{ListWorkspacesResponse, WorkspaceDto};
use yapp_protocol::rooms::RoomDto;

use super::*;
use crate::shell_fixture::person;
use crate::watch_and_talk::tests::press;

/// The tests' lounge, with the server there: who sits where is known.
fn lounge(cx: &mut TestAppContext, sharing: Vec<Option<ShareKind>>) -> (Opened<'_>, ChannelId) {
    let (o, [room, _]) = lounge_and_focus(cx, sharing, 0);
    (o, room)
}

fn lounge_and_focus(
    cx: &mut TestAppContext,
    sharing: Vec<Option<ShareKind>>,
    there: usize,
) -> (Opened<'_>, [ChannelId; 2]) {
    let (mut o, rooms) = super::lounge_and_focus(cx, sharing, there);
    o.shell(|s, _, _| s.client.pretend_online());
    (o, rooms)
}

fn twice(o: &mut Opened<'_>, at: Point<Pixels>) {
    press(o, at, 1);
    press(o, at, 2);
}

fn shown(o: &mut Opened<'_>) -> Option<ChannelId> {
    o.shell(|s, _, _| s.channel)
}

/// The conversation with Mira, and where its row is.
fn with_mira(o: &mut Opened<'_>) -> (ChannelId, Point<Pixels>) {
    let id = ChannelId::new();
    o.shell(|s, window, cx| s.open_your_place(window, cx));
    o.shell(|s, _, cx| {
        s.directs = vec![DirectView {
            id,
            others: vec![person("Mira")],
            latest_seq: Seq::ZERO,
            unread: 0,
            waiting: 0,
            muted: false,
            muted_until: None,
        }];
        s.yours.pretend_lately(vec![id]);
        cx.notify();
    });
    (id, drawn(o, "row-Mira").center())
}

#[gpui::test]
fn a_double_click_joins_and_the_first_click_opens_at_once(cx: &mut TestAppContext) {
    let (mut o, room) = lounge(cx, vec![None]);
    let at = on_row(&mut o, "lounge");
    press(&mut o, at, 1);
    assert_eq!(shown(&mut o), Some(room), "at once");
    assert_eq!(asked(&mut o), []);
    press(&mut o, at, 2);
    assert_eq!(asked(&mut o), [(room, false)]);
    // Hasty hands go on.
    press(&mut o, at, 3);
    press(&mut o, at, 4);
    assert_eq!(asked(&mut o), []);
    assert_eq!(shown(&mut o), Some(room));
}

/// Its menu and its stage offer Join too.
#[gpui::test]
fn a_double_click_joins_an_empty_room(cx: &mut TestAppContext) {
    let (mut o, [_, focus]) = lounge_and_focus(cx, vec![], 0);
    let at = on_row(&mut o, "focus");
    twice(&mut o, at);
    assert_eq!(asked(&mut o), [(focus, false)]);
}

#[gpui::test]
fn a_double_click_joins_a_temporary_room(cx: &mut TestAppContext) {
    let mut home = workspace("Home", WorkspaceRole::Member, &["general", "quick chat"]);
    home.channels[1].medium = ChannelMedium::Voice;
    home.channels[1].room = Some(RoomDto { made_by: None });
    let room = home.channels[1].id;
    let mut o = open(cx, vec![home.clone()], Vec::new());
    let client = o.shell(|s, _, _| s.client.clone());
    let listed = client.list_for_tests(ListWorkspacesResponse {
        workspaces: vec![home],
        direct: Vec::new(),
    });
    o.rt.block_on(listed).expect("listed");
    assert!(client.room(room).is_some());
    seated(&mut o, vec![seat(room, None)]);
    client.pretend_online();
    let at = on_row(&mut o, "quick chat");
    twice(&mut o, at);
    assert_eq!(asked(&mut o), [(room, false)]);
}

#[gpui::test]
fn a_double_click_switches_calls_but_only_opens_the_one_youre_in(cx: &mut TestAppContext) {
    let (mut o, [room, focus]) = lounge_and_focus(cx, vec![None], 1);
    joined(&mut o, room);
    let at = on_row(&mut o, "lounge");
    twice(&mut o, at);
    assert_eq!(asked(&mut o), [], "in it already");
    assert_eq!(shown(&mut o), Some(room));
    assert_eq!(o.shell(|s, _, _| s.client.voice_here()), Some(room));
    let at = on_row(&mut o, "focus");
    twice(&mut o, at);
    assert_eq!(asked(&mut o), [(focus, false)], "as Switch does");
}

/// You're in it on another device: taking the call over is what Join here says.
#[gpui::test]
fn a_double_click_doesnt_take_a_call_from_your_other_device(cx: &mut TestAppContext) {
    let (mut o, room) = lounge(cx, vec![None]);
    let you = o.shell(|s, _, _| s.client.user_id());
    let elsewhere = VoiceStateDto {
        user_id: you,
        ..seat(room, None)
    };
    seated(&mut o, vec![elsewhere]);
    assert_eq!(o.shell(|s, _, _| s.client.voice_here()), None);
    let at = on_row(&mut o, "lounge");
    twice(&mut o, at);
    assert_eq!(asked(&mut o), []);
    assert_eq!(shown(&mut o), Some(room));
}

#[gpui::test]
fn a_double_click_only_opens_a_room_you_may_not_join(cx: &mut TestAppContext) {
    let (mut o, room) = lounge(cx, vec![None]);
    o.shell(|s, _, cx| {
        let home = s.workspaces[0].id;
        (s.client).pretend_access(home, room, not_for_you(ChannelUse::Join));
        cx.notify();
    });
    let at = on_row(&mut o, "lounge");
    twice(&mut o, at);
    assert_eq!(asked(&mut o), []);
    assert_eq!(shown(&mut o), Some(room));
}

#[gpui::test]
fn a_text_channel_has_nothing_to_join(cx: &mut TestAppContext) {
    let (mut o, _) = lounge(cx, vec![None]);
    let at = drawn(&mut o, "row-general").center();
    twice(&mut o, at);
    assert_eq!(asked(&mut o), []);
}

/// The second click found another row where the first one's was, or the first was elsewhere.
#[gpui::test]
fn both_clicks_are_on_the_same_row(cx: &mut TestAppContext) {
    let (mut o, [room, _]) = lounge_and_focus(cx, vec![None, None], 1);
    let (lounge, focus) = (on_row(&mut o, "lounge"), on_row(&mut o, "focus"));
    press(&mut o, lounge, 1);
    press(&mut o, focus, 2);
    assert_eq!(asked(&mut o), [], "two rows");

    // Opened some time ago; the first press of this pair was on nothing.
    press(&mut o, lounge, 1);
    press(&mut o, point(px(600.0), px(5.0)), 1);
    press(&mut o, lounge, 2);
    assert_eq!(asked(&mut o), [], "one on the row");

    // Everyone leaves the lounge as you press: focus moves up under the pointer.
    press(&mut o, focus, 1);
    let there = o.shell(|s, _, _| s.client.voice_in(room));
    let more = (0..2).map(|_| seat(room, None));
    seated(&mut o, there.into_iter().chain(more).collect());
    assert_ne!(on_row(&mut o, "focus"), focus);
    press(&mut o, focus, 2);
    assert_eq!(asked(&mut o), []);
}

/// What covers the window takes a press before the row does: that's a first one too.
#[gpui::test]
fn a_press_on_what_covers_the_row_is_a_new_first_one(cx: &mut TestAppContext) {
    let (mut o, room) = lounge(cx, vec![None]);
    let at = on_row(&mut o, "lounge");
    press(&mut o, at, 1);
    o.shell(|s, window, cx| s.toggle_settings(window, cx));
    press(&mut o, at, 1);
    if o.shell(|s, _, _| s.modal_is(crate::shell::ModalKind::Settings)) {
        o.shell(|s, window, cx| s.toggle_settings(window, cx));
    }
    press(&mut o, at, 2);
    assert_eq!(asked(&mut o), []);
    assert_eq!(shown(&mut o), Some(room));
}

/// Join shows under a pointer that rests on the row: pressed twice, it joins once.
#[gpui::test]
fn a_double_click_on_join_joins_once(cx: &mut TestAppContext) {
    let (mut o, room) = lounge(cx, vec![None]);
    let at = drawn(&mut o, "join-lounge").center();
    rest(&mut o, at);
    twice(&mut o, at);
    assert_eq!(asked(&mut o), [(room, false)]);
}

/// Before Join could be seen, a press there is one on the row.
#[gpui::test]
fn a_hasty_double_click_where_join_turns_up_joins_once(cx: &mut TestAppContext) {
    let (mut o, room) = lounge(cx, vec![None]);
    let at = drawn(&mut o, "join-lounge").center();
    point_at(&mut o, at);
    press(&mut o, at, 1);
    assert_eq!(asked(&mut o), []);
    assert_eq!(shown(&mut o), Some(room));
    press(&mut o, at, 2);
    assert_eq!(asked(&mut o), [(room, false)]);
}

/// Enter on the row, however fast.
#[gpui::test]
fn keys_are_no_double_click(cx: &mut TestAppContext) {
    let (mut o, room) = lounge(cx, vec![None]);
    o.shell(|s, window, cx| {
        let row = s.channel_list.row_keys(room).expect("drawn").clone();
        window.focus(&row, cx);
    });
    o.press("enter");
    o.press("enter");
    assert_eq!(asked(&mut o), []);
    assert_eq!(shown(&mut o), Some(room));
}

/// The left button goes down at `at` for the `nth` time, and up at `to`.
fn slip(o: &mut Opened<'_>, at: Point<Pixels>, to: Point<Pixels>, nth: usize) {
    o.cx.simulate_event(MouseDownEvent {
        position: at,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: nth,
        first_mouse: false,
    });
    o.cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    o.cx.simulate_event(MouseUpEvent {
        position: to,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: nth,
    });
    o.cx.run_until_parked();
}

/// Where rows can be carried, a press that slips still opens the room, and joins nothing.
#[gpui::test]
fn a_slip_is_no_click_of_a_double_click(cx: &mut TestAppContext) {
    let (mut o, room) = lounge(cx, vec![None]);
    o.shell(|s, _, cx| {
        s.workspaces[0].standing = Standing::before_roles(WorkspaceRole::Admin);
        s.client.pretend_server_has_sections_for_tests();
        cx.notify();
    });
    assert!(
        o.shell(|s, _, _| s.may_arrange_here()),
        "rows can be carried"
    );
    let at = on_row(&mut o, "lounge");
    let near = at + point(px(4.0), px(0.0));
    slip(&mut o, at, near, 1);
    assert_eq!(shown(&mut o), Some(room), "it opens all the same");
    press(&mut o, at, 2);
    assert_eq!(asked(&mut o), [], "the first slipped");
    press(&mut o, at, 1);
    slip(&mut o, at, near, 2);
    assert_eq!(asked(&mut o), [], "the second slipped");
}

/// A call going on in a conversation has Join too; an empty conversation would ring them.
#[gpui::test]
fn a_double_click_joins_a_conversations_call_and_never_starts_one(cx: &mut TestAppContext) {
    let (mut o, _) = lounge(cx, vec![]);
    let (dm, at) = with_mira(&mut o);
    twice(&mut o, at);
    assert_eq!(asked(&mut o), [], "it would ring");
    assert_eq!(shown(&mut o), Some(dm));
    seated(&mut o, vec![seat(dm, None)]);
    let at = drawn(&mut o, "row-Mira").center();
    twice(&mut o, at);
    assert_eq!(asked(&mut o), [(dm, false)]);
}

/// The click that brings the window to the front is for that, and opens the row as ever.
#[gpui::test]
fn the_click_that_raises_the_window_is_no_first_one(cx: &mut TestAppContext) {
    let (mut o, room) = lounge(cx, vec![None]);
    let at = on_row(&mut o, "lounge");
    o.cx.simulate_event(MouseDownEvent {
        position: at,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: true,
    });
    o.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    assert_eq!(shown(&mut o), Some(room));
    press(&mut o, at, 2);
    assert_eq!(asked(&mut o), []);
}

/// It has to be there to be joined at the first click, and be the same call at the second.
#[gpui::test]
fn a_call_that_starts_between_the_clicks_isnt_joined(cx: &mut TestAppContext) {
    let (mut o, _) = lounge(cx, vec![]);
    let (dm, _) = with_mira(&mut o);
    let at = |o: &mut Opened<'_>| drawn(o, "row-Mira").center();
    let first = at(&mut o);
    press(&mut o, first, 1);
    seated(&mut o, vec![seat(dm, None)]);
    let second = at(&mut o);
    press(&mut o, second, 2);
    assert_eq!(asked(&mut o), [], "nothing to join at the first click");

    let first = at(&mut o);
    press(&mut o, first, 1);
    seated(&mut o, vec![]);
    seated(&mut o, vec![seat(dm, None)]);
    let second = at(&mut o);
    press(&mut o, second, 2);
    assert_eq!(asked(&mut o), [], "another call");

    // Someone more came to the same one.
    let there = o.shell(|s, _, _| s.client.voice_in(dm));
    let first = at(&mut o);
    press(&mut o, first, 1);
    seated(&mut o, [there, vec![seat(dm, None)]].concat());
    let second = at(&mut o);
    press(&mut o, second, 2);
    assert_eq!(asked(&mut o), [(dm, false)]);
}

/// It was closed to you at the first click.
#[gpui::test]
fn a_room_that_opens_to_you_between_the_clicks_isnt_joined(cx: &mut TestAppContext) {
    let (mut o, room) = lounge(cx, vec![None]);
    let access = |o: &mut Opened<'_>, access: ChannelAccessDto| {
        o.shell(|s, _, cx| {
            let home = s.workspaces[0].id;
            s.client.pretend_access(home, room, access);
            cx.notify();
        })
    };
    access(&mut o, not_for_you(ChannelUse::Join));
    let at = on_row(&mut o, "lounge");
    press(&mut o, at, 1);
    access(&mut o, ChannelAccessDto::default());
    assert!(o.shell(|s, _, _| s.client.may_use(room, ChannelUse::Join)));
    press(&mut o, at, 2);
    assert_eq!(asked(&mut o), []);
}

/// Answer has its button.
#[gpui::test]
fn a_double_click_never_answers_a_call_that_rings_you(cx: &mut TestAppContext) {
    let (mut o, _) = lounge(cx, vec![]);
    let (dm, _) = with_mira(&mut o);
    let from = seat(dm, None);
    seated(&mut o, vec![from]);
    let ring = IncomingCall {
        channel: dm,
        from: from.user_id,
        since: time::OffsetDateTime::UNIX_EPOCH,
    };
    let rings = |o: &mut Opened<'_>, calls: Vec<IncomingCall>| {
        o.shell(|s, _, cx| {
            s.client.pretend_rings(calls);
            cx.notify();
        })
    };
    rings(&mut o, vec![ring]);
    let at = drawn(&mut o, "row-Mira").center();
    twice(&mut o, at);
    assert_eq!(asked(&mut o), []);
    assert_eq!(shown(&mut o), Some(dm), "it opens");
    // It starts to ring at the second click.
    rings(&mut o, vec![]);
    let at = drawn(&mut o, "row-Mira").center();
    press(&mut o, at, 1);
    rings(&mut o, vec![ring]);
    let at = drawn(&mut o, "row-Mira").center();
    press(&mut o, at, 2);
    assert_eq!(asked(&mut o), []);
}

/// Your other device may be in it, for all that's known now.
#[gpui::test]
fn a_double_click_only_opens_while_reconnecting(cx: &mut TestAppContext) {
    let (mut o, room) = lounge(cx, vec![None]);
    let at = on_row(&mut o, "lounge");
    o.shell(|s, _, _| s.client.pretend_voice_unknown());
    twice(&mut o, at);
    assert_eq!(asked(&mut o), []);
    assert_eq!(shown(&mut o), Some(room));
}

/// The row of the first click isn't kept for later: not past another window, nor past its
/// channel.
#[gpui::test]
fn the_first_click_is_forgotten_with_the_window_or_the_channel(cx: &mut TestAppContext) {
    let mut home = workspace("Home", WorkspaceRole::Member, &["general", "lounge"]);
    home.channels[1].medium = ChannelMedium::Voice;
    let mut o = open(cx, vec![home.clone()], Vec::new());
    o.bring_to_front();
    let client = o.shell(|s, _, _| s.client.clone());
    client.pretend_online();
    seated(&mut o, vec![seat(home.channels[1].id, None)]);
    let at = on_row(&mut o, "lounge");
    press(&mut o, at, 1);
    o.cx.deactivate_window();
    o.bring_to_front();
    press(&mut o, at, 2);
    assert_eq!(asked(&mut o), [], "you were elsewhere");

    let list = |o: &mut Opened<'_>, home: &WorkspaceDto| {
        let listed = client.list_for_tests(ListWorkspacesResponse {
            workspaces: vec![home.clone()],
            direct: Vec::new(),
        });
        o.rt.block_on(listed).expect("listed");
        o.shell(|s, _, cx| {
            s.reload_workspaces();
            cx.notify();
        });
    };
    // Only read again, it's the same row still.
    press(&mut o, at, 1);
    list(&mut o, &home);
    press(&mut o, at, 2);
    assert_eq!(asked(&mut o), [(home.channels[1].id, false)]);

    let mut without = home.clone();
    without.channels.pop();
    press(&mut o, at, 1);
    list(&mut o, &without);
    list(&mut o, &home);
    client.pretend_online();
    seated(&mut o, vec![seat(home.channels[1].id, None)]);
    let at = on_row(&mut o, "lounge");
    press(&mut o, at, 2);
    assert_eq!(asked(&mut o), [], "it went and came back");
    twice(&mut o, at);
    assert_eq!(
        asked(&mut o),
        [(home.channels[1].id, false)],
        "it can be joined"
    );
}

/// Rows a member can't carry hear a press that slips as a click.
#[gpui::test]
fn a_slip_on_a_row_that_stays_is_no_click_of_a_double_click(cx: &mut TestAppContext) {
    let (mut o, room) = lounge(cx, vec![None]);
    assert!(!o.shell(|s, _, _| s.may_arrange_here()));
    let at = on_row(&mut o, "lounge");
    let off = at + point(px(12.0), px(0.0));
    press(&mut o, at, 1);
    slip(&mut o, at, off, 2);
    assert_eq!(asked(&mut o), [], "the second slipped");
    slip(&mut o, at, off, 1);
    assert_eq!(shown(&mut o), Some(room), "it opens all the same");
    press(&mut o, at, 2);
    assert_eq!(asked(&mut o), [], "the first slipped");
    // A hand is never quite still.
    slip(&mut o, at, at + point(px(1.0), px(1.0)), 1);
    slip(&mut o, at, at + point(px(1.0), px(0.0)), 2);
    assert_eq!(asked(&mut o), [(room, false)]);
}

/// The first click opens the room and the sidebar goes: the second is still the row's.
#[gpui::test]
fn from_over_the_page_it_joins_too(cx: &mut TestAppContext) {
    let (mut o, room) = lounge(cx, vec![None]);
    o.cx.simulate_resize(gpui::size(gpui::px(600.0), gpui::px(700.0)));
    o.lay_sidebar_over();
    let at = on_row(&mut o, "lounge");
    twice(&mut o, at);
    assert_eq!(shown(&mut o), Some(room));
    assert!(
        o.cx.debug_bounds("channels").is_none(),
        "gone with the first"
    );
    assert_eq!(asked(&mut o), [(room, false)]);
    press(&mut o, at, 3);
    assert!(asked(&mut o).is_empty(), "a third does nothing more");
}

/// What's under the row on the page isn't pressed by it, whatever the row was of.
#[gpui::test]
fn from_over_the_page_its_second_press_isnt_the_pages(cx: &mut TestAppContext) {
    let (mut o, _) = lounge(cx, vec![None]);
    o.cx.simulate_resize(gpui::size(gpui::px(600.0), gpui::px(700.0)));
    // Where the button is on the page, the sidebar has the workspace's name.
    let button = o.cx.debug_bounds("sidebar-button").expect("away").center();
    o.lay_sidebar_over();
    let row = o.cx.debug_bounds("row-general").expect("a row").center();
    let away = |o: &mut Opened<'_>| o.cx.debug_bounds("channels").is_none();
    press(&mut o, row, 1);
    assert!(away(&mut o));
    press(&mut o, button, 2);
    assert!(away(&mut o), "not pressed");
    press(&mut o, button, 1);
    assert!(!away(&mut o), "a new press is the page's");
}
