//! Your call while you look at something else.

use gpui::{Modifiers, TestAppContext, px, size};
use yapp_client_core::call::{CallState, Picture, ShareFrame};
use yapp_domain::{ChannelId, ChannelMedium, Role, UserId};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::{ShareDto, ShareKind};

use super::*;
use crate::a11y_tree;
use crate::shell_fixture::{Opened, open, workspace};

fn seat(room: ChannelId, user: UserId, shares: bool) -> VoiceStateDto {
    VoiceStateDto {
        user_id: user,
        channel_id: room,
        self_mute: false,
        self_deaf: false,
        sharing: shares.then_some(ShareDto {
            kind: Some(ShareKind::Screen),
            since: time::OffsetDateTime::UNIX_EPOCH,
        }),
        camera: false,
        muted_by_staff: false,
        terminal: None,
        aside: None,
        second_share: None,
    }
}

struct InCall<'a> {
    o: Opened<'a>,
    lounge: ChannelId,
    /// Shares their screen, which you watch.
    ada: UserId,
}

/// You in the call in Home's lounge with Ada, looking at Work's #plans.
fn in_call(cx: &mut TestAppContext) -> InCall<'_> {
    let mut home = workspace("Home", Role::Member, &["general", "lounge"]);
    home.channels[1].medium = ChannelMedium::Voice;
    let work = workspace("Work", Role::Member, &["plans"]);
    let (lounge, plans) = (home.channels[1].id, work.channels[0].id);
    let mut o = open(cx, vec![home, work], Vec::new());
    let ada = UserId::new();
    o.shell(|s, _, cx| {
        let me = s.client.user_id();
        let seats = vec![seat(lounge, ada, true), seat(lounge, me, false)];
        s.client.pretend_in_voice(lounge, seats);
        s.client.watch_share(ada);
        s.select_channel(plans, cx);
        cx.notify();
    });
    o.cx.simulate_resize(size(px(1200.0), px(900.0)));
    o.cx.run_until_parked();
    InCall { o, lounge, ada }
}

impl InCall<'_> {
    fn shows(&mut self, what: &'static str) -> bool {
        self.o.cx.debug_bounds(what).is_some()
    }

    /// A new picture of Ada's screen arrives; whether it was taken to be drawn.
    fn picture(&mut self) -> bool {
        let ada = self.ada;
        self.o.shell(|s, _, cx| {
            s.client.pretend_share_frame(ada, frame());
            s.share_frame_came(ada.into(), cx);
            s.client.share_frame(ada).is_none()
        })
    }
}

fn frame() -> ShareFrame {
    ShareFrame {
        width: 32,
        height: 18,
        picture: Picture::Bgra(std::sync::Arc::new(vec![128; 32 * 18 * 4])),
    }
}

#[gpui::test]
fn the_call_comes_with_you_and_a_press_goes_back(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    let lounge = call.lounge;
    let at = call.o.cx.debug_bounds("live-call").expect("a card");
    let tree = a11y_tree::tree(call.o.cx);
    assert!(tree.has("Button", "Back to the call in lounge, 2 in it"));
    // On the faces and the picture too.
    let edge = at.origin + gpui::point(px(3.0), at.size.height / 2.0);
    call.o.cx.simulate_click(edge, Modifiers::default());
    assert_eq!(
        call.o.shell(|s, _, _| s.channel),
        Some(lounge),
        "back, from another workspace"
    );
    assert!(!call.shows("live-call"), "the call itself is on screen");
}

/// The call goes on without the server: the card doesn't say it's empty.
#[gpui::test]
fn the_card_counts_nobody_while_they_arent_known(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    call.o.shell(|s, _, cx| {
        s.client.pretend_server_away();
        cx.notify();
    });
    let tree = a11y_tree::tree(call.o.cx);
    assert!(tree.has("Button", "Back to the call in lounge"));
    assert!(call.shows("live-call-nobody-shown"));
    // Back, with Ada still on their way.
    let lounge = call.lounge;
    call.o.shell(|s, _, cx| {
        let you = seat(lounge, s.client.user_id(), false);
        s.client.pretend_server_restarted(vec![you]);
        cx.notify();
    });
    let tree = a11y_tree::tree(call.o.cx);
    assert!(tree.has("Button", "Back to the call in lounge"));
    assert!(!call.shows("live-call-nobody-shown"));
}

#[gpui::test]
fn the_keyboard_goes_back_to_the_call(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    let lounge = call.lounge;
    call.o.tab_to("Back to the call in lounge, 2 in it");
    call.o.press("enter");
    assert_eq!(call.o.shell(|s, _, _| s.channel), Some(lounge));
}

/// The first line is about the trouble then, so another has the room's name.
#[gpui::test]
fn a_call_in_trouble_still_says_which_room(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    call.o.shell(|s, _, cx| {
        s.client.pretend_call_state(CallState::NoDevices);
        cx.notify();
    });
    assert!(call.shows("voice-bar-room"));
    call.o.shell(|s, _, cx| {
        s.client.pretend_call_state(CallState::Connected);
        cx.notify();
    });
    assert!(!call.shows("voice-bar-room"), "the first line is its name");
}

/// Its people are listed at the room, so the box doesn't have them again.
#[gpui::test]
fn in_the_calls_own_community_the_box_has_no_faces(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    assert!(call.shows("live-call"));
    call.o.shell(|s, _, cx| s.switch_workspace(0, cx));
    let general = call.o.shell(|s, _, _| s.workspaces[0].channels[0].id);
    call.o.shell(|s, _, cx| s.select_channel(general, cx));
    assert!(!call.shows("live-call"));
    let tree = a11y_tree::tree(call.o.cx);
    assert!(tree.has("Button", "Back to the call in lounge, 2 in it"));
    // But the screen you watch.
    assert!(call.picture());
    call.o.cx.run_until_parked();
    assert!(call.shows("live-call-picture"));
}

#[gpui::test]
fn no_card_without_a_call_on_this_device(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Member, &["general", "plans"]);
    let o = open(cx, vec![home], Vec::new());
    assert!(o.cx.debug_bounds("live-call").is_none());
}

/// Friends covers the call's room, so the call is somewhere else then too.
#[gpui::test]
fn a_page_over_the_calls_room_leaves_the_way_back(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    let lounge = call.lounge;
    call.o.shell(|s, _, cx| s.select_channel(lounge, cx));
    let back = "Back to the call in lounge, 2 in it";
    assert!(!a11y_tree::tree(call.o.cx).has("Button", back));
    call.o.shell(|s, window, cx| {
        s.client.pretend_server_has(true, true);
        s.friends_shown = true;
        s.open_friends(window, cx);
    });
    assert!(a11y_tree::tree(call.o.cx).has("Button", back));
}

#[gpui::test]
fn the_screen_you_watched_is_a_small_picture_that_costs_little(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    assert!(!call.shows("live-call-picture"), "nothing came yet");
    assert!(call.picture(), "the first at once");
    call.o.cx.run_until_parked();
    assert!(call.shows("live-call-picture"));
    let taken = (0..10).filter(|_| call.picture()).count();
    assert_eq!(taken, 0, "not thirty times a second");
}

#[gpui::test]
fn a_short_window_folds_the_card_to_its_faces(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    call.picture();
    call.o.cx.simulate_resize(size(px(760.0), px(520.0)));
    call.o.cx.run_until_parked();
    assert!(call.shows("live-call") && !call.shows("live-call-picture"));
    call.o.shell(|s, _, _| s.call_card_pictured = None);
    assert!(!call.picture(), "nor are pictures taken for it");
}

#[gpui::test]
fn faces_light_on_the_card_without_drawing_the_sidebar(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    let ada = call.ada;
    let drawn =
        |call: &mut InCall<'_>| (call.o).shell(|s, _, cx| s.sections.sidebar.read(cx).drawn);
    let before = drawn(&mut call);
    call.o.shell(|s, _, cx| {
        let speaker = yapp_client_core::call::Speaker {
            user: ada,
            level: 0.6,
        };
        s.client.pretend_speakers(vec![speaker]);
        s.on_event(Some(yapp_client_core::ClientEvent::SpeakingChanged), cx);
    });
    call.o.cx.run_until_parked();
    assert!(call.shows("lit-on-card"));
    assert_eq!(drawn(&mut call), before);
}

#[test]
fn many_people_are_some_faces_and_a_number() {
    assert_eq!(faces(3, Card::Open), (3, 0));
    assert_eq!(faces(6, Card::Open), (6, 0));
    assert_eq!(faces(7, Card::Open), (5, 2));
    assert_eq!(faces(7, Card::Folded), (3, 4));
}

#[test]
fn less_motion_makes_the_picture_a_still() {
    let last = Instant::now();
    let soon = last + Duration::from_secs(1);
    assert!(picture_due(None, last, true));
    assert!(picture_due(Some(last), soon, false));
    assert!(!picture_due(Some(last), soon, true));
}
