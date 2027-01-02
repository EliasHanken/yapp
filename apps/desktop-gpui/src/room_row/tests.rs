use std::time::Duration;

use gpui::{
    Bounds, Global, Modifiers, MouseButton, MouseExitEvent, Pixels, Point, TestAppContext, point,
    px, size,
};
use yapp_client_core::ClientEvent;
use yapp_domain::Role as WorkspaceRole;
use yapp_protocol::share::ShareDto;

use super::*;
use crate::a11y_tree;
use crate::shell_fixture::{Opened, not_for_you, open, workspace};

mod double_click;

fn names(n: usize) -> Vec<String> {
    let known = ["Jonas", "Ida", "Ola", "Mira", "Tom"];
    (0..n)
        .map(|i| known.get(i).map_or(format!("P{i}"), |n| (*n).to_owned()))
        .collect()
}

pub(crate) fn seat(room: ChannelId, sharing: Option<ShareKind>) -> VoiceStateDto {
    VoiceStateDto {
        user_id: UserId::new(),
        channel_id: room,
        self_mute: false,
        self_deaf: false,
        sharing: sharing.map(|kind| ShareDto {
            kind: Some(kind),
            since: time::OffsetDateTime::UNIX_EPOCH,
            sound: false,
        }),
        camera: false,
        muted_by_staff: false,
        terminal: None,
        aside: None,
        second_share: None,
        asking: None,
    }
}

#[test]
fn the_card_names_a_few_and_counts_the_rest() {
    let said = |n| who(&names(n));
    assert_eq!(said(1), "Jonas is in here.");
    assert_eq!(said(2), "Jonas and Ida are in here.");
    assert_eq!(
        said(4),
        "Jonas, Ida, Ola and Mira are in here.",
        "never 1 other"
    );
    assert_eq!(said(5), "Jonas, Ida, Ola and 2 others are in here.");
    assert_eq!(said(30), "Jonas, Ida, Ola and 27 others are in here.");
}

#[test]
fn the_card_says_who_shares_what() {
    let share = |name: &str, kind| (name.to_owned(), kind);
    assert_eq!(sharing(&[]), None);
    let said = |sharers: &[_]| sharing(sharers).expect("said");
    let screen = || share("Jonas", Some(ShareKind::Screen));
    assert_eq!(said(&[screen()]), "Jonas is sharing their screen.");
    assert_eq!(
        said(&[share("Ida", Some(ShareKind::Window))]),
        "Ida is sharing a window."
    );
    assert_eq!(said(&[share("Ida", None)]), "Ida is sharing.");
    assert_eq!(
        said(&[screen(), share("Ida", None)]),
        "Jonas and Ida are sharing."
    );
}

#[test]
fn a_big_room_lists_a_few_and_never_hides_who_shares() {
    let room = ChannelId::new();
    let people = |n: usize| -> Vec<_> { (0..n).map(|_| seat(room, None)).collect() };
    for n in [0, 1, 5, 8] {
        let all = people(n);
        assert_eq!(listed(all.clone()), (all, 0), "all {n}, as they were");
    }
    let mut all = people(30);
    all[29] = seat(room, Some(ShareKind::Screen));
    let (shown, more) = listed(all.clone());
    assert_eq!((shown.len(), more), (7, 23));
    assert_eq!(shown[0], all[29]);
    assert_eq!(shown[1..], all[..6], "the others keep their order");
}

#[test]
fn join_says_what_it_does_to_the_call_youre_in() {
    let (room, other) = (ChannelId::new(), ChannelId::new());
    assert_eq!(join_word(room, None), "Join");
    assert_eq!(join_word(room, Some(other)), "Switch");
    assert_eq!(
        join_word(room, Some(room)),
        "Join here",
        "from another device"
    );
}

/// The rooms asked to be joined, and whether muted.
#[derive(Default)]
struct Asked(Vec<(ChannelId, bool)>);

impl Global for Asked {}

pub(crate) fn asked_to_join(room: ChannelId, muted: bool, cx: &mut App) {
    cx.default_global::<Asked>().0.push((room, muted));
}

pub(crate) fn asked(o: &mut Opened<'_>) -> Vec<(ChannelId, bool)> {
    o.cx.update(|_, cx| std::mem::take(&mut cx.default_global::<Asked>().0))
}

/// Lounge with those in `sharing`, sharing that or nothing, and an empty focus.
fn lounge(cx: &mut TestAppContext, sharing: Vec<Option<ShareKind>>) -> (Opened<'_>, ChannelId) {
    let (o, [room, _]) = lounge_and_focus(cx, sharing, 0);
    (o, room)
}

/// The same, with `there` people in focus, which comes under it.
fn lounge_and_focus(
    cx: &mut TestAppContext,
    sharing: Vec<Option<ShareKind>>,
    there: usize,
) -> (Opened<'_>, [ChannelId; 2]) {
    let mut home = workspace(
        "Home",
        WorkspaceRole::Member,
        &["general", "lounge", "focus"],
    );
    home.channels[1].medium = ChannelMedium::Voice;
    home.channels[2].medium = ChannelMedium::Voice;
    let rooms = [home.channels[1].id, home.channels[2].id];
    let mut o = open(cx, vec![home], Vec::new());
    let in_lounge = sharing.into_iter().map(|kind| seat(rooms[0], kind));
    let in_focus = (0..there).map(|_| seat(rooms[1], None));
    seated(&mut o, in_lounge.chain(in_focus).collect());
    (o, rooms)
}

/// Those in `seats` are in voice now, and nobody else.
fn seated(o: &mut Opened<'_>, seats: Vec<VoiceStateDto>) {
    o.shell(|s, _, cx| {
        s.client.pretend_voice(seats);
        s.on_event(Some(ClientEvent::VoiceChanged), cx);
    });
}

/// You're in `room` now.
pub(crate) fn joined(o: &mut Opened<'_>, room: ChannelId) {
    let you = VoiceStateDto {
        user_id: o.shell(|s, _, _| s.client.user_id()),
        ..seat(room, None)
    };
    o.shell(|s, _, cx| {
        s.client.pretend_in_voice(room, vec![you]);
        s.on_event(Some(ClientEvent::VoiceChanged), cx);
    });
}

fn wait(o: &mut Opened<'_>, ms: u64) {
    o.cx.executor().advance_clock(Duration::from_millis(ms));
    o.cx.run_until_parked();
}

fn point_at(o: &mut Opened<'_>, at: Point<Pixels>) {
    o.cx.simulate_mouse_move(at, None, Modifiers::none());
    o.cx.run_until_parked();
}

/// Rest the pointer at `at` until a card would show.
fn rest(o: &mut Opened<'_>, at: Point<Pixels>) {
    point_at(o, at);
    wait(o, 600);
}

fn drawn(o: &mut Opened<'_>, what: &'static str) -> Bounds<Pixels> {
    o.cx.debug_bounds(what).expect(what)
}

/// The row of the voice room called `room`.
fn row(o: &mut Opened<'_>, room: &str) -> Bounds<Pixels> {
    let id = o.shell(|s, _, _| {
        let mut channels = s.workspaces.iter().flat_map(|w| &w.channels);
        channels.find(|c| c.name == room).expect("the room").id
    });
    drawn(o, format!("voice-room-{id}").leak())
}

/// On `room`'s row, clear of its Join.
fn on_row(o: &mut Opened<'_>, room: &str) -> Point<Pixels> {
    row(o, room).origin + point(px(30.0), px(10.0))
}

fn has_card(o: &mut Opened<'_>) -> bool {
    o.cx.debug_bounds("room-card").is_some()
}

/// What the rows' Joins say; the details panel has its own.
fn joins(o: &mut Opened<'_>) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let buttons = tree.with_role("Button").into_iter();
    buttons
        .filter_map(|n| n.label.clone())
        .filter(|l| l.starts_with("Join: ") || l.starts_with("Switch: "))
        .collect()
}

#[gpui::test]
fn only_a_room_with_people_offers_join(cx: &mut TestAppContext) {
    let (mut o, room) = lounge(cx, vec![None, None]);
    assert_eq!(joins(&mut o), ["Join: lounge"]);
    // Yours already: nothing to join.
    joined(&mut o, room);
    assert!(joins(&mut o).is_empty());
}

/// You see who's in it: on its row, in Details and on its card, which says why there's no
/// Join.
#[gpui::test]
fn a_room_only_others_may_join_shows_who_is_there_and_no_join(cx: &mut TestAppContext) {
    let (mut o, room) = lounge(cx, vec![None, None]);
    assert!(o.cx.debug_bounds("details-join").is_some());
    o.shell(|s, _, cx| {
        let home = s.workspaces[0].id;
        (s.client).pretend_access(home, room, not_for_you(ChannelUse::Join));
        cx.notify();
    });
    assert_eq!(joins(&mut o), Vec::<String>::new());
    assert!(o.cx.debug_bounds("details-join").is_none());
    assert!(a11y_tree::tree(o.cx).has("ListItem", "2 in lounge"));
    let on_it = on_row(&mut o, "lounge");
    rest(&mut o, on_it);
    assert!(has_card(&mut o));
    for button in ["card-join", "card-join-muted"] {
        assert!(o.cx.debug_bounds(button).is_none(), "{button}");
    }
}

#[gpui::test]
fn thirty_people_take_eight_lines_and_the_last_opens_the_room(cx: &mut TestAppContext) {
    let (mut o, room) = lounge(cx, vec![None; 30]);
    let tree = a11y_tree::tree(o.cx);
    let lines = tree.children_of(tree.labelled("In voice"));
    assert_eq!(lines.len(), 8);
    let last = lines[7];
    assert_eq!(
        last.label.as_deref(),
        Some("23 more in lounge. Open the room")
    );
    let at = o.cx.debug_bounds("voice-more").expect("drawn").center();
    o.cx.simulate_click(at, Modifiers::none());
    assert_eq!(o.shell(|s, _, _| s.channel), Some(room));
}

#[gpui::test]
fn resting_on_a_room_shows_who_is_there_and_joins_muted(cx: &mut TestAppContext) {
    let (mut o, room) = lounge(cx, vec![Some(ShareKind::Screen), None]);
    let on_it = on_row(&mut o, "lounge");
    rest(&mut o, on_it);
    assert!(has_card(&mut o), "after a moment");
    let muted = drawn(&mut o, "card-join-muted").center();
    rest(&mut o, muted);
    o.cx.simulate_click(muted, Modifiers::none());
    assert_eq!(asked(&mut o), [(room, true)]);
}

#[gpui::test]
fn an_empty_room_has_no_card(cx: &mut TestAppContext) {
    let (mut o, _) = lounge(cx, vec![None]);
    let empty = row(&mut o, "focus").center();
    rest(&mut o, empty);
    assert!(!has_card(&mut o));
}

/// Level with its row, and over no room or Join: not its own, nor those below. In the
/// narrowest window too, and for a room at the bottom of a low one.
#[gpui::test]
fn the_card_opens_beside_the_sidebar(cx: &mut TestAppContext) {
    let (mut o, _) = lounge_and_focus(cx, vec![None; 3], 1);
    for (wide, high) in [(1200.0, 800.0), (crate::NARROWEST_WINDOW, 440.0)] {
        o.cx.simulate_resize(size(px(wide), px(high)));
        if wide < crate::sidebar::BESIDE_FROM {
            o.lay_sidebar_over();
        }
        for room in ["lounge", "focus"] {
            let at = format!("{room} in {wide} × {high}");
            let on_it = on_row(&mut o, room);
            rest(&mut o, on_it);
            assert!(has_card(&mut o), "{at}");
            let (card, its) = (drawn(&mut o, "room-card"), row(&mut o, room));
            let list = drawn(&mut o, "channels");
            assert!(card.left() >= list.right(), "{at}: {card:?} {list:?}");
            assert!(card.left() < list.right() + px(12.0), "{at}: right beside");
            assert!(
                card.right() <= px(wide) && card.bottom() <= px(high),
                "{at}"
            );
            let ends = px(high - 8.0) - card.size.height;
            assert_eq!(card.top(), its.top().min(ends), "{at}: level with it");
            rest(&mut o, point(px(5.0), px(5.0)));
            assert!(!has_card(&mut o), "{at}: gone with the pointer");
        }
    }
}

/// Whoever is on Join has found it: the card is for those who want to know more.
#[gpui::test]
fn no_card_opens_from_join_and_an_open_one_goes(cx: &mut TestAppContext) {
    let (mut o, _) = lounge(cx, vec![None]);
    let (join, on_it) = (
        drawn(&mut o, "join-lounge").center(),
        on_row(&mut o, "lounge"),
    );
    rest(&mut o, join);
    wait(&mut o, 2000);
    assert!(!has_card(&mut o), "none opens");
    rest(&mut o, on_it);
    assert!(has_card(&mut o), "off it, one does");
    rest(&mut o, join);
    assert!(!has_card(&mut o), "and goes again");
}

/// Its way there leads over Join and out of the list.
#[gpui::test]
fn the_card_stays_while_the_pointer_goes_to_it(cx: &mut TestAppContext) {
    let (mut o, room) = lounge(cx, vec![None; 3]);
    let from = on_row(&mut o, "lounge");
    rest(&mut o, from);
    let to = drawn(&mut o, "card-join-muted").center();
    for step in 1..=20 {
        point_at(&mut o, from + (to - from) * (step as f32 / 20.0));
        wait(&mut o, 60);
        assert!(has_card(&mut o), "step {step}");
    }
    wait(&mut o, 900);
    o.cx.simulate_click(to, Modifiers::none());
    assert_eq!(asked(&mut o), [(room, true)]);
}

/// Running down the list isn't the way to it: it's gone before the next one could open.
#[gpui::test]
fn the_card_goes_as_the_pointer_goes_down_the_list(cx: &mut TestAppContext) {
    let (mut o, _) = lounge_and_focus(cx, vec![None], 1);
    let (from, next) = (on_row(&mut o, "lounge"), on_row(&mut o, "focus"));
    rest(&mut o, from);
    assert!(has_card(&mut o));
    point_at(&mut o, next);
    wait(&mut o, 200);
    assert!(!has_card(&mut o));
    wait(&mut o, 400);
    assert_eq!(drawn(&mut o, "room-card").top(), row(&mut o, "focus").top());
}

/// GPUI says only that it left: the pointer's last place stays on the room.
#[gpui::test]
fn the_card_goes_as_the_pointer_flicks_out_of_the_window(cx: &mut TestAppContext) {
    let (mut o, _) = lounge(cx, vec![None]);
    let at = on_row(&mut o, "lounge");
    rest(&mut o, at);
    assert!(has_card(&mut o));
    o.cx.simulate_event(MouseExitEvent {
        position: at,
        ..Default::default()
    });
    wait(&mut o, 200);
    assert!(!has_card(&mut o));
    // Nor does the next draw bring it back, before the pointer does.
    o.shell(|_, _, cx| cx.notify());
    wait(&mut o, 600);
    assert!(!has_card(&mut o));
    rest(&mut o, at + point(px(1.0), px(0.0)));
    assert!(has_card(&mut o));
}

/// Whoever pressed the room has done what they came for.
#[gpui::test]
fn a_press_on_the_room_is_the_end_of_its_card(cx: &mut TestAppContext) {
    let (mut o, _) = lounge(cx, vec![None]);
    let at = on_row(&mut o, "lounge");
    let near = at + point(px(3.0), px(0.0));
    for waits in [100, 600] {
        point_at(&mut o, at);
        wait(&mut o, waits);
        assert_eq!(has_card(&mut o), waits == 600, "due after 500 ms");
        o.cx.simulate_click(at, Modifiers::none());
        assert!(!has_card(&mut o), "pressed after {waits} ms");
        rest(&mut o, near);
        assert!(!has_card(&mut o), "still there, after {waits} ms");
        rest(&mut o, point(px(600.0), px(5.0)));
    }
    rest(&mut o, at);
    assert!(has_card(&mut o), "back again, it opens as before");
}

/// The list moved on under a pointer that didn't.
#[gpui::test]
fn the_card_goes_when_its_room_isnt_under_the_pointer_any_more(cx: &mut TestAppContext) {
    let (mut o, [room, other]) = lounge_and_focus(cx, vec![None], 1);
    let at = on_row(&mut o, "focus");
    rest(&mut o, at);
    assert!(has_card(&mut o));
    let mut seats: Vec<_> = (0..6).map(|_| seat(room, None)).collect();
    seats.push(seat(other, None));
    seated(&mut o, seats);
    wait(&mut o, 200);
    assert!(!has_card(&mut o));
}

/// What can be opened with the pointer on a room, and closed again.
type Opens = (
    &'static str,
    fn(&mut Opened<'_>, Point<Pixels>),
    fn(&mut Shell, &mut Window, &mut Context<Shell>),
);

const OVER_THE_SIDEBAR: [Opens; 3] = [
    (
        "the room's menu",
        |o, at| {
            o.cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
            o.cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
        },
        |s, _, _| s.channel_menu.dismiss(),
    ),
    (
        "Settings",
        |o, _| o.shell(|s, window, cx| s.toggle_settings(window, cx)),
        |s, window, cx| s.close_modal(window, cx),
    ),
    (
        "your card",
        |o, _| o.shell(|s, window, cx| s.write_status(window, cx)),
        |s, window, cx| s.close_profile_card(window, cx),
    ),
];

#[gpui::test]
fn whats_opened_over_the_card_closes_it(cx: &mut TestAppContext) {
    let (mut o, _) = lounge(cx, vec![None]);
    let on_it = on_row(&mut o, "lounge");
    for (what, open_it, close_it) in OVER_THE_SIDEBAR {
        rest(&mut o, on_it);
        assert!(has_card(&mut o), "before {what}");
        open_it(&mut o, on_it);
        o.cx.run_until_parked();
        assert!(!has_card(&mut o), "{what} is open");
        // Closed again, the card doesn't jump back under the pointer.
        o.shell(|s, window, cx| {
            close_it(s, window, cx);
            cx.notify();
        });
        assert!(!has_card(&mut o), "{what} was closed");
        rest(&mut o, point(px(600.0), px(5.0)));
        wait(&mut o, 600);
    }
}

#[gpui::test]
fn no_card_shows_over_what_opened_while_it_was_due(cx: &mut TestAppContext) {
    let (mut o, _) = lounge(cx, vec![None]);
    let on_it = on_row(&mut o, "lounge");
    for (what, open_it, close_it) in OVER_THE_SIDEBAR {
        point_at(&mut o, on_it);
        wait(&mut o, 300);
        open_it(&mut o, on_it);
        wait(&mut o, 600);
        assert!(!has_card(&mut o), "{what} is open");
        o.shell(|s, window, cx| {
            close_it(s, window, cx);
            cx.notify();
        });
        rest(&mut o, point(px(600.0), px(5.0)));
        wait(&mut o, 600);
    }
}

#[gpui::test]
fn joining_by_keyboard_keeps_the_keys(cx: &mut TestAppContext) {
    let (mut o, room) = lounge(cx, vec![None]);
    o.tab_to("Join: lounge");
    o.press("enter");
    assert_eq!(asked(&mut o), [(room, false)]);
    joined(&mut o, room);
    assert!(joins(&mut o).is_empty(), "the button is gone");
    o.cx.simulate_keystrokes("tab");
    assert!(a11y_tree::tree(o.cx).focus.is_some(), "Tab goes on");
    joined(&mut o, room);
    o.cx.simulate_keystrokes("cmd-k");
    assert!(o.shell(|s, _, _| s.has_modal()), "⌘K opens");
}

#[gpui::test]
fn a_room_that_empties_with_the_keys_on_its_join_keeps_them(cx: &mut TestAppContext) {
    let (mut o, _) = lounge(cx, vec![None]);
    o.tab_to("Join: lounge");
    seated(&mut o, Vec::new());
    o.cx.simulate_keystrokes("cmd-k");
    assert!(o.shell(|s, _, _| s.has_modal()));
}

#[gpui::test]
fn joining_from_the_row_takes_a_press_on_what_was_seen(cx: &mut TestAppContext) {
    let (mut o, room) = lounge(cx, vec![None]);
    let join = drawn(&mut o, "join-lounge").center();
    // Meant for the row, whose end the button turns up on as the pointer lands.
    point_at(&mut o, join);
    wait(&mut o, 100);
    o.cx.simulate_click(join, Modifiers::none());
    assert_eq!(asked(&mut o), []);
    assert_eq!(
        o.shell(|s, _, _| s.channel),
        Some(room),
        "it opens the room"
    );
    // Held down until the button has been there for long: still not meant for it.
    point_at(&mut o, point(px(600.0), px(5.0)));
    point_at(&mut o, join);
    o.cx.simulate_mouse_down(join, MouseButton::Left, Modifiers::none());
    wait(&mut o, 900);
    o.cx.simulate_mouse_up(join, MouseButton::Left, Modifiers::none());
    assert_eq!(asked(&mut o), []);
    // Seen, then pressed.
    wait(&mut o, 900);
    o.cx.simulate_click(join, Modifiers::none());
    assert_eq!(asked(&mut o), [(room, false)]);
}

#[gpui::test]
fn a_row_that_moved_under_the_pointer_isnt_joined(cx: &mut TestAppContext) {
    let (mut o, [room, other]) = lounge_and_focus(cx, vec![None], 1);
    let join = drawn(&mut o, "join-focus").center();
    point_at(&mut o, join);
    wait(&mut o, 900);
    // Someone leaves the room above, and this one moves up by a line.
    seated(&mut o, vec![seat(other, None), seat(other, None)]);
    seated(&mut o, vec![seat(room, None), seat(other, None)]);
    o.cx.simulate_click(join, Modifiers::none());
    assert_eq!(asked(&mut o), []);
}

#[gpui::test]
fn a_card_that_just_showed_isnt_pressed(cx: &mut TestAppContext) {
    let (mut o, _) = lounge(cx, vec![None]);
    let at = on_row(&mut o, "lounge");
    rest(&mut o, at);
    let button = drawn(&mut o, "card-join").center();
    point_at(&mut o, button);
    o.cx.simulate_click(button, Modifiers::none());
    assert_eq!(asked(&mut o), []);
    wait(&mut o, 400);
    o.cx.simulate_click(button, Modifiers::none());
    assert_eq!(asked(&mut o).len(), 1);
}

#[gpui::test]
fn the_card_says_switch_while_youre_in_another_call(cx: &mut TestAppContext) {
    let (mut o, [room, other]) = lounge_and_focus(cx, vec![None], 0);
    let you = VoiceStateDto {
        user_id: o.shell(|s, _, _| s.client.user_id()),
        ..seat(other, None)
    };
    seated(&mut o, vec![you, seat(room, None)]);
    let at = on_row(&mut o, "lounge");
    rest(&mut o, at);
    let card = a11y_tree::tree(o.cx).buttons_in("lounge");
    assert_eq!(card, ["Switch", "Switch muted"]);
}

/// Its icon says "voice" either way, so the row says "private" too: before the name, as "private,
/// open" would sound as if everybody could come in.
#[gpui::test]
fn a_private_voice_room_is_told_from_an_open_one(cx: &mut TestAppContext) {
    let mut home = workspace("Home", WorkspaceRole::Member, &["lounge", "office"]);
    for channel in &mut home.channels {
        channel.medium = ChannelMedium::Voice;
    }
    home.channels[1].kind = yapp_domain::ChannelKind::Private;
    let office = home.channels[1].id;
    let mut o = open(cx, vec![home], Vec::new());
    let tree = a11y_tree::tree(o.cx);
    tree.labelled("Voice channel lounge, open");
    tree.labelled("Private voice channel office");
    o.shell(|s, _, cx| s.select_channel(office, cx));
    a11y_tree::tree(o.cx).labelled("Private voice channel office, open");
}
