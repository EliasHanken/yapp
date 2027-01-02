//! The faces in the box of your call, and the time beside its name.

use std::time::Duration;

use gpui::{Modifiers, Pixels, Point, TestAppContext, WindowVisibility, px, size};
use yapp_client_core::ClientEvent;
use yapp_client_core::call::Speaker;
use yapp_domain::{ChannelMedium, Role as WorkspaceRole};
use yapp_protocol::share::{ShareDto, ShareKind};

use super::lasted::clock;
use super::*;
use crate::a11y_tree;
use crate::shell_fixture::{Opened, open, workspace};

fn seat(room: ChannelId, user: UserId) -> VoiceStateDto {
    VoiceStateDto {
        user_id: user,
        channel_id: room,
        self_mute: false,
        self_deaf: false,
        sharing: None,
        camera: false,
        muted_by_staff: false,
        terminal: None,
        aside: None,
        asking: None,
        second_share: None,
    }
}

fn sharing(seat: VoiceStateDto) -> VoiceStateDto {
    VoiceStateDto {
        sharing: Some(ShareDto {
            kind: Some(ShareKind::Screen),
            since: time::OffsetDateTime::UNIX_EPOCH,
            sound: false,
        }),
        ..seat
    }
}

struct InCall<'a> {
    o: Opened<'a>,
    room: ChannelId,
    /// The others, in the order they're listed.
    others: Vec<UserId>,
}

/// You in Home's lounge with so many others, looking at #general. Work is beside it.
fn in_call(cx: &mut TestAppContext, others: usize, role: WorkspaceRole) -> InCall<'_> {
    let mut call = in_none(cx, others, role);
    call.are_seated();
    call
}

/// The same before you or they are in it.
fn in_none(cx: &mut TestAppContext, others: usize, role: WorkspaceRole) -> InCall<'_> {
    let mut home = workspace("Home", role, &["general", "lounge"]);
    home.channels[1].medium = ChannelMedium::Voice;
    let work = workspace("Work", WorkspaceRole::Member, &["plans"]);
    let room = home.channels[1].id;
    let o = open(cx, vec![home, work], Vec::new());
    let mut others: Vec<UserId> = (0..others).map(|_| UserId::new()).collect();
    others.sort();
    o.cx.simulate_resize(size(px(1200.0), px(900.0)));
    InCall { o, room, others }
}

impl InCall<'_> {
    /// The others are in it, and you.
    fn are_seated(&mut self) {
        let room = self.room;
        let seats = self.others.iter().map(|user| seat(room, *user));
        let seats = seats.collect();
        self.seated(seats);
    }

    /// The middle of the `nth` face in the row, from the left.
    fn face(&mut self, nth: usize) -> Point<Pixels> {
        let row = self.o.cx.debug_bounds("call-faces").expect("drawn");
        let along = 5.0 + PLACE * (nth as f32 + 0.5);
        row.origin + gpui::point(px(along), row.size.height / 2.0)
    }

    /// Where the open menu of a person is.
    fn menu(&mut self) -> Option<MenuPlace> {
        (self.o).shell(|s, _, _| s.person_menu.target().map(|target| target.place))
    }

    fn second(&mut self) {
        self.o.cx.executor().advance_clock(Duration::from_secs(1));
        self.o.cx.run_until_parked();
    }

    /// As if you came to it `ago`.
    fn joined_since(&mut self, ago: Duration) {
        self.o.shell(|s, _, cx| s.pretend_in_call_since(ago, cx));
    }

    fn light_drawn(&mut self) -> usize {
        (self.o).shell(|s, _, cx| s.lit_faces.light.read(cx).drawn)
    }

    /// These are in it now, and you.
    fn seated(&mut self, mut seats: Vec<VoiceStateDto>) {
        let room = self.room;
        self.o.shell(|s, _, cx| {
            seats.push(seat(room, s.client.user_id()));
            s.client.pretend_in_voice(room, seats);
            cx.notify();
        });
        self.o.cx.run_until_parked();
    }

    fn shows(&mut self, what: &'static str) -> bool {
        self.o.cx.debug_bounds(what).is_some()
    }

    /// Who has a place in the row, from the left.
    fn placed(&mut self) -> Vec<UserId> {
        let (people, _) = self.o.shell(|s, _, _| s.faces_in_call());
        people.iter().map(|p| p.user_id).collect()
    }

    fn speak(&mut self, speakers: &[UserId]) {
        let speakers = speakers.iter();
        let speakers = speakers.map(|&user| Speaker { user, level: 0.6 }).collect();
        self.o.shell(|s, _, cx| {
            s.client.pretend_speakers(speakers);
            s.on_event(Some(ClientEvent::SpeakingChanged), cx);
        });
        self.o.cx.run_until_parked();
    }

    fn sidebar_drawn(&mut self) -> usize {
        (self.o).shell(|s, _, cx| s.sections.sidebar.read(cx).drawn)
    }

    fn on(&mut self) -> Option<Spot> {
        self.o.shell(|s, window, _| s.call_faces.keys.on(window))
    }
}

#[gpui::test]
fn everyone_but_you_has_a_face_and_what_doesnt_fit_is_a_number(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 6, WorkspaceRole::Member);
    assert_eq!(call.placed(), call.others);
    assert!(call.shows("call-faces") && !call.shows("more-in-call"));
    let me = call.o.shell(|s, _, _| s.client.user_id());
    let mut more = call.others.clone();
    more.extend([UserId::new(), UserId::new()]);
    let room = call.room;
    call.seated(more.iter().map(|user| seat(room, *user)).collect());
    let placed = call.placed();
    assert_eq!(placed.len(), PLACES - 1);
    assert!(!placed.contains(&me));
    let tree = a11y_tree::tree(call.o.cx);
    let labels = tree.with_role("Button").into_iter();
    let mut labels = labels.filter_map(|b| b.label.clone());
    assert!(labels.any(|l| l.starts_with("3 more: ")));
    // All of it within the box.
    let number = call.o.cx.debug_bounds("more-in-call").expect("drawn");
    let bar = call.o.cx.debug_bounds("your-call").expect("drawn");
    assert!(number.right() <= bar.right());
}

#[gpui::test]
fn who_shares_has_a_place_however_many_there_are(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 9, WorkspaceRole::Member);
    let (room, last) = (call.room, call.others[8]);
    assert!(!call.placed().contains(&last));
    let seats = (call.others.iter()).map(|user| match *user == last {
        true => sharing(seat(room, *user)),
        false => seat(room, *user),
    });
    let seats = seats.collect();
    call.seated(seats);
    assert_eq!(call.placed()[0], last);
}

/// And the others stay where they are.
#[gpui::test]
fn a_speaker_who_didnt_fit_gets_the_last_place(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 9, WorkspaceRole::Member);
    let before = call.placed();
    let (seventh, ninth) = (call.others[6], call.others[8]);
    let drawn = call.sidebar_drawn();
    call.speak(&[ninth]);
    let after = call.placed();
    assert_eq!(after[..4], before[..4]);
    assert_eq!(after[4], ninth);
    assert!(call.shows("lit-in-box"));
    assert_eq!(call.sidebar_drawn(), drawn + 1, "once, for the new face");
    // Two at once don't take it from each other, and a pause doesn't give it back.
    call.speak(&[ninth, seventh]);
    call.speak(&[]);
    assert_eq!(call.placed()[4], ninth);
    assert_eq!(call.sidebar_drawn(), drawn + 1);
    call.speak(&[seventh]);
    assert_eq!(call.placed()[4], seventh);
}

/// What you're about to press, or have open, isn't taken away under you.
#[gpui::test]
fn the_last_place_isnt_taken_while_youre_on_it(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 9, WorkspaceRole::Member);
    let (fifth, ninth) = (call.others[4], call.others[8]);
    let (face, away) = (call.face(4), gpui::point(px(700.0), px(300.0)));
    // The pointer.
    call.o.cx.simulate_mouse_move(face, None, Modifiers::none());
    call.speak(&[ninth]);
    assert_eq!(call.placed()[4], fifth);
    // The menu, with the pointer gone from the face.
    call.o.cx.simulate_click(face, Modifiers::none());
    call.o.cx.simulate_mouse_move(away, None, Modifiers::none());
    call.speak(&[]);
    call.speak(&[ninth]);
    assert_eq!(call.menu(), Some(MenuPlace::CallBox(fifth)));
    assert_eq!(call.placed()[4], fifth);
    call.o.press("escape");
    // The keys.
    let keys = Spot::Person(fifth);
    call.o
        .shell(|s, window, cx| s.call_faces.keys.focus(keys, window, cx));
    call.o.cx.run_until_parked();
    call.speak(&[ninth]);
    assert_eq!((call.placed()[4], call.on()), (fifth, Some(keys)));
    // On the face before it they're not in the way.
    call.o.press("left");
    call.o.cx.run_until_parked();
    call.speak(&[ninth]);
    assert_eq!(call.placed()[4], ninth);
}

#[gpui::test]
fn faces_light_in_the_box_without_drawing_the_sidebar(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 3, WorkspaceRole::Member);
    let (before, someone) = (call.sidebar_drawn(), call.others[1]);
    call.speak(&[someone]);
    assert!(call.shows("lit-in-box") && !call.shows("lit-you"));
    let face = call.o.shell(|s, _, _| s.client.user_id());
    call.speak(&[face]);
    assert!(call.shows("lit-you") && !call.shows("lit-in-box"));
    assert_eq!(call.sidebar_drawn(), before);
}

#[gpui::test]
fn a_press_on_a_face_opens_their_menu(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 1, WorkspaceRole::Member);
    let user = call.others[0];
    let face = call.face(0);
    call.o.cx.simulate_click(face, Modifiers::none());
    assert_eq!(call.menu(), Some(MenuPlace::CallBox(user)));
    // Someone who left has none.
    call.seated(Vec::new());
    assert_eq!(call.menu(), None);
}

#[gpui::test]
fn the_row_is_one_stop_and_the_arrows_go_along_it(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 9, WorkspaceRole::Member);
    let placed = call.placed();
    call.o.shell(|s, window, cx| {
        let first = s.faces_in_call().0[0].user_id;
        s.call_faces.keys.focus(Spot::Person(first), window, cx);
    });
    call.o.press("right");
    assert_eq!(call.on(), Some(Spot::Person(placed[1])));
    call.o.press("end");
    assert_eq!(call.on(), Some(Spot::More));
    call.o.press("home");
    assert_eq!(call.on(), Some(Spot::Person(placed[0])));
    call.o.press("tab");
    assert_eq!(call.on(), None, "past all of them at once");
    call.o.press("shift-tab");
    assert_eq!(call.on(), Some(Spot::Person(placed[0])));
    call.o.press("enter");
    assert_eq!(call.menu(), Some(MenuPlace::CallBox(placed[0])));
}

#[gpui::test]
fn alone_it_says_so_and_only_who_may_invite_can(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 0, WorkspaceRole::Owner);
    assert!(call.shows("only-you") && !call.shows("call-faces"));
    let invite = call.o.cx.debug_bounds("call-invite").expect("drawn");
    (call.o.cx).simulate_click(invite.center(), Modifiers::none());
    assert!(
        call.o
            .shell(|s, _, _| s.modal_is(crate::shell::ModalKind::Run))
    );
}

/// At once: nothing else would have it drawn again.
#[gpui::test]
fn when_the_last_one_leaves_it_says_so(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 1, WorkspaceRole::Owner);
    call.seated(Vec::new());
    assert!(!call.shows("call-faces"));
    assert!(call.shows("only-you") && call.shows("call-invite"));
}

#[gpui::test]
fn from_another_device_the_number_only_says_how_many(cx: &mut TestAppContext) {
    let mut call = in_none(cx, 9, WorkspaceRole::Member);
    let room = call.room;
    let mut seats: Vec<_> = call.others.iter().map(|user| seat(room, *user)).collect();
    call.o.shell(|s, _, cx| {
        seats.push(seat(room, s.client.user_id()));
        s.client.pretend_voice(seats);
        cx.notify();
    });
    call.o.cx.run_until_parked();
    assert!(call.shows("more-in-call"));
    let tree = a11y_tree::tree(call.o.cx);
    let four = |role: &str| {
        let nodes = tree.with_role(role).into_iter();
        let mut labels = nodes.filter_map(|n| n.label.clone());
        labels.any(|label| label.starts_with("4 more: "))
    };
    assert!(four("Label") && !four("Button"));
    let last = *call.placed().last().expect("placed");
    call.o
        .shell(|s, window, cx| s.call_faces.keys.focus(Spot::Person(last), window, cx));
    call.o.press("right");
    assert_eq!(call.on(), Some(Spot::Person(last)), "no stop");
}

/// The box is drawn there too, and what lights is over the sidebar's alone.
#[gpui::test]
fn the_box_in_the_settings_has_nothing_that_lights(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 2, WorkspaceRole::Member);
    call.o.press("cmd-,");
    call.o.cx.run_until_parked();
    let list = call.o.cx.debug_bounds("call-under-list").expect("drawn");
    let time = call.o.cx.debug_bounds("time-in-call");
    assert!(time.is_none_or(|time| !list.contains(&time.center())));
    let noted = |call: &mut InCall<'_>| {
        call.o.shell(|_, _, cx| cx.notify());
        call.o.cx.run_until_parked();
        call.o.shell(|s, _, _| s.lit_faces.noted())
    };
    let before = noted(&mut call);
    noted(&mut call);
    assert_eq!(noted(&mut call), before, "no more with each draw");
}

#[gpui::test]
fn a_member_alone_has_nothing_to_press(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 0, WorkspaceRole::Member);
    let may = (call.o).shell(|s, _, _| s.workspaces[0].standing.may(Power::ManageInvites));
    assert!(call.shows("only-you"));
    assert_eq!(call.shows("call-invite"), may);
}

/// Not as a line of its own: it's read out, and in the tooltip of the room's name.
#[gpui::test]
fn the_community_is_read_out_with_the_room(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 2, WorkspaceRole::Member);
    call.o.shell(|s, _, cx| s.switch_workspace(1, cx));
    call.o.cx.run_until_parked();
    let words = call.o.cx.debug_bounds("voice-bar-words").expect("drawn");
    assert_eq!(f32::from(words.size.height), 0.0);
    assert!(call.shows("call-faces"));
    let tree = a11y_tree::tree(call.o.cx);
    let bar = tree.labelled("In voice: lounge");
    assert_eq!(bar.description.as_deref(), Some("Home"));
}

#[test]
fn the_time_is_short() {
    let clock = |seconds| clock(Duration::from_secs(seconds));
    assert_eq!(clock(0), "0:00");
    assert_eq!(clock(127), "2:07");
    assert_eq!(clock(24 * 60 + 10), "24:10");
    assert_eq!(clock(3600 + 12 * 60 + 40), "1:12:40");
}

#[gpui::test]
fn the_seconds_go_by_without_drawing_the_sidebar(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 2, WorkspaceRole::Member);
    assert!(call.shows("time-in-call") && call.shows("lit-time"));
    // What else waits for a moment as the app opens is over then.
    call.second();
    let before = call.sidebar_drawn();
    let lit = call.light_drawn();
    for _ in 0..3 {
        call.second();
    }
    assert!(call.light_drawn() >= lit + 3);
    assert_eq!(call.sidebar_drawn(), before);
    // A new minute may be wider, and is read out.
    call.joined_since(Duration::from_secs(600));
    call.second();
    assert!(call.sidebar_drawn() > before);
    let tree = a11y_tree::tree(call.o.cx);
    assert!(tree.has("Label", "You've been in it for 10 minutes"));
}

/// GPUI keeps nothing of the sidebar for a screen reader, so each draw is a whole one.
#[gpui::test]
fn with_a_screen_reader_the_time_goes_by_the_minute(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 2, WorkspaceRole::Member);
    a11y_tree::tree(call.o.cx);
    call.second();
    let (sidebar, light) = (call.sidebar_drawn(), call.light_drawn());
    for _ in 0..5 {
        call.second();
    }
    assert_eq!((call.sidebar_drawn(), call.light_drawn()), (sidebar, light));
    call.joined_since(Duration::from_secs(70));
    call.second();
    let tree = a11y_tree::last(call.o.cx);
    assert!(tree.has("Label", "You've been in it for 1 minute"));
}

#[gpui::test]
fn the_time_waits_while_the_window_cant_be_seen(cx: &mut TestAppContext) {
    let mut call = in_call(cx, 2, WorkspaceRole::Member);
    call.second();
    (call.o.cx).simulate_visibility_change(WindowVisibility::Hidden);
    call.o.cx.run_until_parked();
    let (sidebar, light) = (call.sidebar_drawn(), call.light_drawn());
    call.second();
    // Nor for a new minute.
    call.joined_since(Duration::from_secs(70));
    call.second();
    assert_eq!((call.sidebar_drawn(), call.light_drawn()), (sidebar, light));
    (call.o.cx).simulate_visibility_change(WindowVisibility::Visible);
    call.o.cx.run_until_parked();
    assert!(call.sidebar_drawn() > sidebar && call.light_drawn() > light);
}

#[test]
fn a_sign_says_what_someone_shows_a_screen_first() {
    let plain = seat(ChannelId::new(), UserId::new());
    assert!(shows_sign(&plain).is_none());
    let camera = VoiceStateDto {
        camera: true,
        ..plain
    };
    assert!(matches!(shows_sign(&camera), Some(Icon::Camera)));
    assert!(matches!(shows_sign(&sharing(camera)), Some(Icon::Share)));
}
