//! Your call while you look at something else.

use gpui::{Modifiers, TestAppContext, px, size};
use yapp_client_core::call::{CallState, Picture, ShareFrame};
use yapp_domain::{ChannelId, ChannelMedium, Role, UserId};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::{ShareDto, ShareKind};

use super::*;
use crate::a11y_tree;
use crate::shell_fixture::{Opened, open, workspace};
use crate::ui::cut::testing::fits;

fn seat(room: ChannelId, user: UserId, shares: bool) -> VoiceStateDto {
    VoiceStateDto {
        user_id: user,
        channel_id: room,
        self_mute: false,
        self_deaf: false,
        sharing: shares.then_some(ShareDto {
            kind: Some(ShareKind::Screen),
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
    // The box's own picture: the corner has it otherwise (`call_in_view.rs`).
    o.shell(|s, _, _| s.client.set_keeps_call_in_view(false));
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
    assert!(call.picture());
    call.o.cx.run_until_parked();
    let at = call.o.cx.debug_bounds("live-call").expect("a card");
    let tree = a11y_tree::tree(call.o.cx);
    assert!(tree.has("Button", "Back to the call in lounge, 2 in it"));
    // On the picture too.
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
    let why = call
        .o
        .shell(|s, _, _| s.nobody_shown(s.client.voice_here().expect("in it")));
    tree.explains(&[why]);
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

/// Wherever you look: at the call, at its community's other rooms and at another's.
#[gpui::test]
fn who_is_in_it_shows_everywhere_and_the_picture_away_from_it(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    assert!(call.picture());
    call.o.cx.run_until_parked();
    assert!(call.shows("call-faces") && call.shows("live-call-picture"));
    call.o.shell(|s, _, cx| s.switch_workspace(0, cx));
    let general = call.o.shell(|s, _, _| s.workspaces[0].channels[0].id);
    call.o.shell(|s, _, cx| s.select_channel(general, cx));
    assert!(call.shows("call-faces") && call.shows("live-call-picture"));
    let lounge = call.lounge;
    call.o.shell(|s, _, cx| s.select_channel(lounge, cx));
    assert!(call.shows("call-faces") && !call.shows("live-call-picture"));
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
fn a_short_window_begins_with_the_picture_folded(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    call.picture();
    call.o.cx.simulate_resize(size(px(760.0), px(520.0)));
    call.o.cx.run_until_parked();
    assert!(call.shows("call-faces") && !call.shows("live-call-picture"));
    call.o.shell(|s, _, _| s.call_card_pictured = None);
    assert!(!call.picture(), "nor are pictures taken for it");
}

#[gpui::test]
fn a_folded_picture_stays_folded_for_that_share(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    let show = |call: &mut InCall<'_>| {
        call.o.shell(|s, _, _| s.call_card_pictured = None);
        call.picture();
        call.o.cx.run_until_parked();
    };
    let press = |call: &mut InCall<'_>, name| {
        call.o.tab_to(name);
        call.o.press("enter");
        call.o.cx.run_until_parked();
    };
    let (fold, unfold) = ("Fold the picture away", "Show the picture");
    show(&mut call);
    press(&mut call, fold);
    assert!(call.shows("share-line") && !call.shows("live-call-picture"));
    call.o.shell(|s, _, _| s.call_card_pictured = None);
    assert!(!call.picture(), "no pictures are taken for it");
    press(&mut call, unfold);
    show(&mut call);
    assert!(call.shows("live-call-picture"));
    press(&mut call, fold);
    // Another one by the same person shows again.
    let (lounge, ada) = (call.lounge, call.ada);
    call.o.shell(|s, _, cx| {
        let mut again = seat(lounge, ada, true);
        let since = time::OffsetDateTime::UNIX_EPOCH + time::Duration::hours(1);
        again.sharing = again.sharing.map(|share| ShareDto { since, ..share });
        s.client.pretend_voice_joined(again);
        cx.notify();
    });
    call.o.cx.run_until_parked();
    show(&mut call);
    assert!(call.shows("live-call-picture"));
}

/// The button goes from the picture to the line and back, and the keys go with it.
#[gpui::test]
fn the_keys_stay_on_what_folds_the_picture(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    call.picture();
    call.o.cx.run_until_parked();
    call.o.tab_to("Fold the picture away");
    for (shown, now) in [
        (false, "Show the picture"),
        (true, "Fold the picture away"),
        (false, "Show the picture"),
    ] {
        call.o.press("enter");
        call.o.cx.run_until_parked();
        if shown {
            call.o.shell(|s, _, _| s.call_card_pictured = None);
            call.picture();
            call.o.cx.run_until_parked();
        }
        assert_eq!(call.shows("live-call-picture"), shown);
        let tree = a11y_tree::tree(call.o.cx);
        let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
        assert_eq!(on.and_then(|n| n.label.as_deref()), Some(now));
    }
}

#[gpui::test]
fn what_you_dont_watch_is_a_line_with_watch(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    let (lounge, ada) = (call.lounge, call.ada);
    call.o.shell(|s, _, cx| s.close_share(ada.into(), cx));
    call.o.cx.run_until_parked();
    let line = call.o.cx.debug_bounds("share-line").expect("a line");
    assert!(line.size.height < px(30.0));
    call.o.tab_to("Watch Someone's screen");
    call.o.press("enter");
    let (at, watched) =
        (call.o).shell(|s, _, _| (s.channel, s.client.watched_shares().contains(&ada.into())));
    assert_eq!(at, Some(lounge), "it's large there");
    assert!(watched);
    assert!(!call.shows("share-line"), "the call has it");
}

#[gpui::test]
fn the_second_of_someone_you_watch_says_which_it_is(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    let (lounge, ada) = (call.lounge, call.ada);
    call.o.shell(|s, _, cx| {
        let mut both = seat(lounge, ada, true);
        both.second_share = both.sharing;
        s.client.pretend_voice_joined(both);
        cx.notify();
    });
    call.o.cx.run_until_parked();
    let tree = a11y_tree::tree(call.o.cx);
    let says = "Someone's second screen";
    assert!(tree.has("Button", &format!("{says}. Back to the call")));
    assert!(tree.has("Button", &format!("Watch {says}")));
}

/// So it's said whose each Watch is. More than two are one line, and the call has them all.
#[gpui::test]
fn each_who_shares_has_a_line_until_theyre_many(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    let (lounge, ada, ben) = (call.lounge, call.ada, UserId::new());
    let watches = |call: &mut InCall<'_>| {
        let tree = a11y_tree::tree(call.o.cx);
        let buttons = tree.with_role("Button").into_iter();
        buttons
            .filter(|b| b.label.as_deref() == Some("Watch Someone's screen"))
            .count()
    };
    let joins = |call: &mut InCall<'_>, user| {
        call.o.shell(|s, _, cx| {
            s.client.pretend_voice_joined(seat(lounge, user, true));
            cx.notify();
        });
        call.o.cx.run_until_parked();
    };
    assert_eq!(watches(&mut call), 0, "you watch the only one");
    joins(&mut call, ben);
    assert!(call.picture());
    call.o.cx.run_until_parked();
    assert!(call.shows("live-call-picture"));
    assert_eq!(watches(&mut call), 1, "the other, beside the picture");
    call.o.shell(|s, _, cx| s.close_share(ada.into(), cx));
    call.o.cx.run_until_parked();
    assert_eq!(watches(&mut call), 2);
    joins(&mut call, UserId::new());
    assert_eq!(watches(&mut call), 0);
    call.o.tab_to("Choose what to watch");
    call.o.press("enter");
    assert_eq!(call.o.shell(|s, _, _| s.channel), Some(lounge));
}

#[test]
fn less_motion_makes_the_picture_a_still() {
    let last = Instant::now();
    let soon = last + Duration::from_secs(1);
    assert!(picture_due(None, last, true));
    assert!(picture_due(Some(last), soon, false));
    assert!(!picture_due(Some(last), soon, true));
}

#[gpui::test]
fn the_picture_is_cut_round_out_of_the_bar(cx: &mut TestAppContext) {
    let mut call = in_call(cx);
    assert!(call.picture());
    call.o.cx.run_until_parked();
    fits(&mut call.o, "live-call-picture", 1);
    // And the sign on the face of who shares.
    fits(&mut call.o, "your-call", 2);
}
