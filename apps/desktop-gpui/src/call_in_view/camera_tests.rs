//! Whose camera is in the corner, and which one is asked for. The cameras are made up.

use std::collections::HashMap;

use gpui::{Modifiers, TestAppContext, WindowVisibility, size};
use yapp_client_core::call::{Speaker, YourCamera};
use yapp_domain::{ChannelMedium, Role as Standing};
use yapp_protocol::http::{UserDto, VoiceStateDto};

use super::tests::{frame, seat};
use super::*;
use crate::a11y_tree;
use crate::shell_fixture::{Opened, message, open, person, workspace};

const PICTURE: &str = "call-in-view";

struct InCall<'a> {
    o: Opened<'a>,
    lounge: ChannelId,
    general: ChannelId,
    ada: UserDto,
    bo: UserDto,
    /// Whose camera is on now, and who shares.
    on: Vec<UserId>,
    shares: Option<UserId>,
}

/// You're in the lounge with Ada and Bo, both with their camera on, and so is yours. You read
/// #general, on a display with two pixels a point.
fn reading(cx: &mut TestAppContext) -> InCall<'_> {
    let mut home = workspace("Home", Standing::Member, &["general", "lounge"]);
    home.channels[1].medium = ChannelMedium::Voice;
    let (general, lounge) = (home.channels[0].id, home.channels[1].id);
    let (ada, bo) = (person("Ada"), person("Bo"));
    let said = message(general, 1, &bo, "The list is in Docs.");
    let mut o = open(cx, vec![home], vec![said]);
    let cache = o.shell(|s, _, _| s.client.cache_for_tests());
    for person in [&ada, &bo] {
        o.rt.block_on(cache.store_user(person.clone())).unwrap();
    }
    o.cx.simulate_resize(size(px(1300.0), px(900.0)));
    let on = vec![ada.id, bo.id];
    let mut call = InCall {
        o,
        lounge,
        general,
        ada,
        bo,
        on,
        shares: None,
    };
    call.seats();
    call.reads(general);
    call.passes(EVERY);
    call
}

impl InCall<'_> {
    /// The room as it is now, all of its cameras received that are asked for.
    fn seats(&mut self) {
        let (lounge, on, shares) = (self.lounge, self.on.clone(), self.shares);
        let others = [self.ada.id, self.bo.id];
        self.o.shell(|s, _, cx| {
            let me = s.client.user_id();
            let seats = others.into_iter().chain([me]).map(|user| VoiceStateDto {
                camera: user == me || on.contains(&user),
                ..seat(lounge, user, usize::from(shares == Some(user)))
            });
            let seats = seats.collect();
            (s.client).pretend_in_call(lounge, seats, YourCamera::On);
            s.client.pretend_cameras_received([]);
            cx.notify();
        });
        self.o.cx.run_until_parked();
    }

    fn reads(&mut self, channel: ChannelId) {
        self.o.shell(|s, _, cx| s.select_channel(channel, cx));
        self.o.cx.run_until_parked();
    }

    fn passes(&mut self, time: Duration) {
        self.o.cx.executor().advance_clock(time);
        self.o.cx.run_until_parked();
    }

    /// These speak from now on, and nobody else.
    fn speak(&mut self, who: &[UserId]) {
        let speakers = who.iter().map(|user| Speaker {
            user: *user,
            level: 0.6,
        });
        let speakers: Vec<Speaker> = speakers.collect();
        self.o.shell(|s, _, cx| {
            s.client.pretend_speakers(speakers);
            s.speaking_changed(cx);
        });
        self.o.cx.run_until_parked();
    }

    /// A new picture of `user`'s camera arrives.
    fn sends(&mut self, user: UserId) {
        self.o.shell(|s, _, cx| {
            s.client.pretend_camera_frame(user, frame());
            s.camera_frame_came(user, cx);
        });
        self.o.cx.run_until_parked();
    }

    /// What's asked of the media server.
    fn asked(&mut self) -> HashMap<UserId, TileSize> {
        self.o.shell(|s, _, _| s.client.pretend_cameras_asked())
    }

    fn asked_for(&mut self) -> Vec<UserId> {
        self.asked().into_keys().collect()
    }

    fn shown(&mut self) -> Option<Of> {
        let there = self.o.cx.debug_bounds(PICTURE).is_some();
        let now = self.o.cx.executor().now();
        let of = self.o.shell(|s, _, _| s.in_corner(now));
        assert_eq!(of.is_some(), there);
        of
    }

    fn has(&mut self, what: &'static str) -> bool {
        self.o.cx.debug_bounds(what).is_some()
    }

    fn click(&mut self, what: &'static str) {
        let at = self.o.cx.debug_bounds(what).expect(what).center();
        self.o.cx.simulate_mouse_move(at, None, Modifiers::none());
        self.o.cx.simulate_click(at, Modifiers::none());
        self.o.cx.run_until_parked();
    }

    /// Its camera is in the corner, with a picture.
    fn with_ada(&mut self) -> UserId {
        let ada = self.ada.id;
        self.sends(ada);
        assert_eq!(self.shown(), Some(Of::Camera(ada)));
        self.passes(NOT_YET);
        ada
    }
}

/// One camera is asked for, as large as it's drawn, and it comes with its first picture.
#[gpui::test]
fn one_camera_comes_with_its_first_picture(cx: &mut TestAppContext) {
    let mut call = reading(cx);
    let (ada, bo) = (call.ada.id, call.bo.id);
    assert_eq!(call.shown(), None, "no empty box");
    let scale = call.o.cx.update(|window, _| window.scale_factor());
    let asked = TileSize {
        width: (WIDE * scale) as u32,
        height: (HIGH * scale) as u32,
    };
    assert_eq!(call.asked(), HashMap::from([(ada, asked)]));
    call.sends(bo);
    assert_eq!(call.shown(), None, "his isn't asked for");
    call.with_ada();
    let named = "The call in lounge, Ada's camera. Back to the call";
    let tree = a11y_tree::tree(call.o.cx);
    assert!(tree.has("Button", named));
    // A click goes back to the call.
    call.click(PICTURE);
    let lounge = call.lounge;
    assert_eq!(call.o.shell(|s, _, _| s.channel), Some(lounge));
    assert_eq!(call.shown(), None);
    let (general, ada) = (call.general, call.ada.id);
    call.reads(general);
    assert_eq!(call.asked_for(), [ada], "and away again");
}

/// Your own is on in every test here. With nobody else's there's no picture.
#[gpui::test]
fn your_own_camera_is_never_there(cx: &mut TestAppContext) {
    let mut call = reading(cx);
    call.on.clear();
    call.seats();
    call.passes(FACE_IS_GONE);
    let me = call.o.shell(|s, _, _| s.client.user_id());
    call.speak(&[me]);
    call.passes(FACE_IS_GONE);
    assert_eq!(call.shown(), None);
    assert!(call.asked().is_empty());
}

const FACE_IS_GONE: Duration = Duration::from_secs(4);

/// Bo talks: his alone is asked for, and Ada's last picture stays until his first.
#[gpui::test]
fn the_last_one_stays_until_the_next_ones_picture(cx: &mut TestAppContext) {
    let mut call = reading(cx);
    let (ada, bo) = (call.with_ada(), call.bo.id);
    call.passes(Duration::from_secs(5));
    call.speak(&[bo]);
    assert!(call.has("call-in-view-talker"));
    assert_eq!(call.asked_for(), [ada], "not at once");
    call.passes(Duration::from_millis(1600));
    assert_eq!(call.asked_for(), [bo], "one, never two");
    assert_eq!(call.shown(), Some(Of::Camera(ada)));
    // Bo's takes long: a face, and no box without anything.
    call.passes(PICTURE_BY);
    assert_eq!(call.shown(), Some(Of::Face(bo)));
    assert!(call.has("call-in-view-face"));
    call.sends(bo);
    assert_eq!(call.shown(), Some(Of::Camera(bo)));
    // Nobody talks any more: he stays.
    call.speak(&[]);
    call.passes(Duration::from_secs(60));
    assert_eq!(call.shown(), Some(Of::Camera(bo)));
}

#[gpui::test]
fn a_camera_that_goes_off_leaves_a_face_for_a_moment(cx: &mut TestAppContext) {
    let mut call = reading(cx);
    let (ada, bo) = (call.with_ada(), call.bo.id);
    call.on = vec![bo];
    call.seats();
    assert_eq!(call.shown(), Some(Of::Face(ada)));
    assert!(call.asked().is_empty());
    call.passes(Duration::from_secs(3));
    assert_eq!(call.asked_for(), [bo]);
    call.sends(bo);
    assert_eq!(call.shown(), Some(Of::Camera(bo)));
    call.on.clear();
    call.seats();
    call.passes(FACE_IS_GONE);
    assert_eq!(call.shown(), None);
    assert!(call.asked().is_empty());
}

/// A share you watch goes before a camera: with its first picture, and none is received then.
#[gpui::test]
fn a_share_goes_before_a_camera(cx: &mut TestAppContext) {
    let mut call = reading(cx);
    let (ada, bo) = (call.with_ada(), call.bo.id);
    call.shares = Some(bo);
    call.seats();
    call.o.shell(|s, _, cx| {
        s.client.watch_share(bo);
        cx.notify();
    });
    call.o.cx.run_until_parked();
    assert_eq!(call.shown(), Some(Of::Camera(ada)), "no picture of it yet");
    call.o.shell(|s, _, cx| {
        s.client.pretend_share_frame(bo, frame());
        s.share_frame_came(bo.into(), cx);
    });
    call.o.cx.run_until_parked();
    assert_eq!(call.shown(), Some(Of::Share(bo.into(), 0, 1)));
    assert!(call.asked().is_empty());

    call.shares = None;
    call.seats();
    assert_eq!(call.asked_for(), [ada]);
    assert!(call.shown().is_some(), "it doesn't go in between");
    call.sends(ada);
    assert_eq!(call.shown(), Some(Of::Camera(ada)));
}

/// Nothing is received that nobody sees: put away, turned off, under a dialog, in a window
/// that's hidden or too small, and on the call's own page only what that shows.
#[gpui::test]
fn no_camera_is_received_that_isnt_seen(cx: &mut TestAppContext) {
    let mut call = reading(cx);
    let ada = call.with_ada();
    let set = |call: &mut InCall<'_>, on| {
        call.o.shell(|s, _, cx| {
            s.client.set_keeps_call_in_view(on);
            cx.notify();
        });
        call.o.cx.run_until_parked();
    };
    set(&mut call, false);
    assert!(call.asked().is_empty(), "turned off");
    set(&mut call, true);
    assert_eq!(call.asked_for(), [ada]);

    call.o.cx.simulate_resize(size(px(1300.0), px(400.0)));
    call.o.cx.run_until_parked();
    assert!(call.asked().is_empty(), "no room");
    call.o.cx.simulate_resize(size(px(1300.0), px(900.0)));
    call.o.cx.run_until_parked();
    assert_eq!(call.asked_for(), [ada]);
    call.sends(ada);

    call.o.shell(|s, window, cx| s.toggle_settings(window, cx));
    call.o.cx.run_until_parked();
    assert!(call.asked().is_empty(), "under the settings");
    assert_eq!(
        call.shown(),
        Some(Of::Camera(ada)),
        "its last picture rests"
    );
    call.o.shell(|s, window, cx| s.toggle_settings(window, cx));
    call.o.cx.run_until_parked();
    assert_eq!(call.asked_for(), [ada]);

    call.o
        .cx
        .simulate_visibility_change(WindowVisibility::Hidden);
    call.o.cx.run_until_parked();
    assert!(call.asked().is_empty(), "hidden");
    call.o
        .cx
        .simulate_visibility_change(WindowVisibility::Visible);
    call.o.cx.run_until_parked();
    assert_eq!(call.asked_for(), [ada]);
    call.sends(ada);
    call.passes(NOT_YET);

    // X shows with the pointer on the picture.
    let at = call.o.cx.debug_bounds(PICTURE).expect("there").center();
    call.o.cx.simulate_mouse_move(at, None, Modifiers::none());
    call.o.cx.run_until_parked();
    call.click("call-in-view-close");
    assert_eq!(call.shown(), None);
    assert!(call.asked().is_empty(), "put away");
    assert!(call.o.shell(|s, _, cx| s.here(&[], cx).call_put_away));
}

/// It costs as many pictures as a share does, and draws nothing beside itself.
#[gpui::test]
fn its_pictures_are_as_many_as_a_shares(cx: &mut TestAppContext) {
    let mut call = reading(cx);
    let ada = call.with_ada();
    call.passes(EVERY);
    let drawn = |call: &mut InCall<'_>| {
        call.o.shell(|s, _, cx| {
            let all = &s.sections;
            [&all.rail, &all.sidebar, &all.messages].map(|section| section.read(cx).drawn)
        })
    };
    // What a call just begun still draws is over.
    call.passes(Duration::from_secs(5));
    let before = drawn(&mut call);
    let mut taken = 0;
    let mut last = call.o.shell(|s, _, _| s.call_in_view.pictured);
    // Thirty a second, for two seconds.
    for _ in 0..60 {
        call.sends(ada);
        call.passes(Duration::from_millis(33));
        let now = call.o.shell(|s, _, _| s.call_in_view.pictured);
        taken += usize::from(now != last);
        last = now;
    }
    assert!((20..=30).contains(&taken), "{taken}");
    assert_eq!(drawn(&mut call), before);
}
