//! Each person's connection in the shell, over an offline client pretending a call: a sign
//! on the stage's tiles once it hasn't been good for a while, its number in the tile's menu
//! and in Call details, in words for screen readers, nothing without the feature, and no
//! redraw for a change nobody sees.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{Modifiers, TestAppContext, px, size};
use yapp_client_core::ClientEvent;
use yapp_client_core::call::{
    CallPath, CallQuality, CallState, CallStats, HeardConnection, PersonStats, Reception,
    YourCamera,
};
use yapp_domain::{ChannelId, ChannelMedium, Role, UserId};
use yapp_protocol::http::{UserDto, VoiceStateDto};
use yapp_protocol::ping::VoicePingDto;

use crate::a11y_tree;
use crate::person_menu::MenuPlace;
use crate::shell_fixture::{Opened, TIGHT, message, open, person, workspace};

struct Call<'a> {
    app: Opened<'a>,
    /// The voice room you're in, and one you aren't.
    lounge: ChannelId,
    other: ChannelId,
    me: UserId,
    mira: UserDto,
    tom: UserDto,
}

fn seat(user: UserId, channel: ChannelId, camera: bool) -> VoiceStateDto {
    VoiceStateDto {
        user_id: user,
        channel_id: channel,
        self_mute: false,
        self_deaf: false,
        sharing: None,
        camera,
        muted_by_staff: false,
        terminal: None,
        aside: None,
        second_share: None,
        asking: None,
    }
}

fn ms(v: u64) -> Duration {
    Duration::from_millis(v)
}

/// A sample of the call: your round trip, and each person's buffer while heard.
fn sample(round_trip: Option<u64>, buffers: &[(UserId, Option<u64>)]) -> CallStats {
    CallStats {
        round_trip: round_trip.map(ms),
        path: Some(CallPath::Relay),
        people: (buffers.iter())
            .map(|(user, buffer)| PersonStats {
                user: *user,
                cut_off: false,
                missed: false,
                reception: Reception {
                    jitter_buffer: buffer.map(ms),
                    ..Reception::default()
                },
            })
            .collect(),
        ..CallStats::default()
    }
}

/// You in the lounge's call with Mira and Tom, on a server that passes round trips if
/// `pings`. Your round trip is 12 ms; Mira has been heard (16 ms in your buffer), Tom not
/// yet.
fn in_call(cx: &mut TestAppContext, pings: bool) -> Call<'_> {
    in_call_with("Mira", cx, pings)
}

/// The same, with another name for Mira.
fn in_call_with<'a>(mira: &str, cx: &'a mut TestAppContext, pings: bool) -> Call<'a> {
    let (mira, tom) = (person(mira), person("Tom"));
    let mut home = workspace("Home", Role::Member, &["lounge", "other"]);
    for channel in &mut home.channels {
        channel.medium = ChannelMedium::Voice;
    }
    let [lounge, other] = [0, 1].map(|i| home.channels[i].id);
    let said = vec![
        message(lounge, 1, &mira, "hi"),
        message(lounge, 2, &tom, "hi"),
    ];
    let mut app = open(cx, vec![home], said);
    app.cx.simulate_resize(size(px(1200.0), px(1000.0)));
    let me = app.shell(|s, _, cx| {
        s.client.pretend_server_has_voice_pings(pings);
        s.select_channel(lounge, cx);
        s.client.user_id()
    });
    let mut call = Call {
        app,
        lounge,
        other,
        me,
        mira,
        tom,
    };
    call.with(&[], &[]);
    let heard = [(call.mira.id, Some(16)), (call.tom.id, None)];
    call.sampled(sample(Some(12), &heard));
    call
}

impl Call<'_> {
    /// You, Mira and Tom but without who is `gone`; those in `cameras` have theirs on.
    fn with(&mut self, gone: &[UserId], cameras: &[UserId]) {
        let people = [self.me, self.mira.id, self.tom.id].into_iter();
        let seats = people
            .filter(|user| !gone.contains(user))
            .map(|user| seat(user, self.lounge, cameras.contains(&user)))
            .collect();
        let lounge = self.lounge;
        self.app.shell(|s, _, cx| {
            s.client.pretend_in_call(lounge, seats, YourCamera::Off);
            cx.notify();
        });
    }

    fn sampled(&mut self, stats: CallStats) {
        self.app
            .shell(|s, _, _| s.client.pretend_call_sample(stats));
    }

    /// Their apps' round trips come in.
    fn pings(&mut self, mira: u32, tom: u32) {
        let of = |user_id, rtt_ms| VoicePingDto { user_id, rtt_ms };
        let pings = vec![of(self.mira.id, mira), of(self.tom.id, tom)];
        let lounge = self.lounge;
        self.app
            .shell(|s, _, _| s.client.pretend_voice_pings(lounge, pings));
    }

    /// `seconds` pass, with a sample of the call each, as in a real one: your round trip
    /// is 12 ms, and Mira is heard if `heard`.
    fn for_seconds(&mut self, seconds: u32, heard: bool) {
        for second in 0..seconds {
            let clock = self.app.cx.background_executor.clone();
            clock.advance_clock(Duration::from_secs(1));
            let buffer = heard.then_some(16);
            let mut next = sample(Some(12), &[(self.mira.id, buffer), (self.tom.id, None)]);
            next.received.bitrate = Some(30_000 + second % 2);
            self.sampled(next);
        }
    }

    /// Mira's network gets slow: 900 / 2 + 6 + 16 = 472 ms, past G.114's 400 ms line, for
    /// long enough that her tile says so.
    fn mira_gets_slow(&mut self) {
        self.pings(900, 40);
        self.for_seconds(4, true);
    }

    /// What a screen reader says for each in `list`, by name; `None` without the list.
    fn said_in(&mut self, list: &str) -> Option<Vec<String>> {
        let tree = a11y_tree::tree(self.app.cx);
        let list = (tree.nodes.iter()).find(|n| n.label.as_deref() == Some(list))?;
        let children = tree.children_of(list).into_iter();
        let mut said: Vec<String> = children.filter_map(|n| n.label.clone()).collect();
        said.sort();
        Some(said)
    }

    fn tiles(&mut self) -> Vec<String> {
        self.said_in("In the call").expect("the stage")
    }

    fn delay_rows(&mut self) -> Option<Vec<String>> {
        self.said_in("Delay to you")
    }

    /// With the mouse, on the connection bars.
    fn open_call_details(&mut self) {
        let bars = self.app.cx.debug_bounds("voice-signal").expect("the bars");
        (self.app.cx).simulate_click(bars.center(), Modifiers::none());
    }

    /// With Enter, on the connection bars.
    fn open_call_details_by_keyboard(&mut self) {
        (self.app).shell(|s, window, cx| window.focus(&s.call_details.bars, cx));
        self.app.press("enter");
        self.app.cx.run_until_parked();
    }

    fn details_are_open(&mut self) -> bool {
        self.app.shell(|s, _, _| s.call_details.is_open())
    }

    /// What has the keys, by name.
    fn keys_on(&mut self) -> Option<String> {
        let tree = a11y_tree::tree(self.app.cx);
        let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref())?;
        on.label.clone()
    }

    /// The same after pressing `key` once.
    fn keys_after(&mut self, key: &'static str) -> Option<String> {
        self.app.cx.simulate_keystrokes(key);
        self.keys_on()
    }

    /// Give the message box the keys; what has them then.
    fn in_the_message_box(&mut self) -> Option<gpui::FocusHandle> {
        self.app.shell(|s, window, cx| s.focus_composer(window, cx));
        self.focused()
    }

    fn focused(&mut self) -> Option<gpui::FocusHandle> {
        self.app.shell(|_, window, cx| window.focused(cx))
    }

    /// In the narrowest and a low window, with the sidebar over the page.
    fn in_a_low_window(&mut self) {
        let low = size(px(crate::NARROWEST_WINDOW), px(400.0));
        self.app.cx.simulate_resize(low);
        self.app.lay_sidebar_over();
    }

    /// Whether `user`'s tile has the sign of a connection that isn't good, and where.
    fn drawn(&mut self, user: UserId) -> Option<gpui::Bounds<gpui::Pixels>> {
        // Its name is wanted for as long as the program runs.
        self.app
            .cx
            .debug_bounds(format!("connection-{user}").leak())
    }

    /// What a rest of the pointer on the sign of `user`'s connection says.
    fn hover_on(&mut self, user: UserId) -> String {
        let stage = self.app.shell(|s, _, _| s.call_figures.stage.clone());
        stage.and_then(|s| s.of(user)).expect("a sign").hover()
    }

    /// Counts the shell's redraws from now on.
    fn count_redraws(&mut self) -> Rc<Cell<usize>> {
        let count = Rc::new(Cell::new(0));
        let seen = count.clone();
        let shell = self.app.shell.clone();
        self.app.cx.update(|_, cx| {
            cx.observe(&shell, move |_, _| seen.set(seen.get() + 1))
                .detach()
        });
        count
    }
}

#[gpui::test]
fn a_tile_says_a_connection_that_stays_bad_and_nothing_of_a_good_one(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    call.pings(100, 40);
    call.for_seconds(4, true);
    let mira = call.mira.id;
    assert_eq!(call.tiles(), ["Mira", "Offline", "Tom"], "all good");
    assert!(call.drawn(mira).is_none());
    // It may be a hiccup.
    call.pings(900, 40);
    call.for_seconds(2, true);
    assert_eq!(call.tiles()[0], "Mira");
    call.for_seconds(2, true);
    assert_eq!(call.tiles(), ["Mira, poor connection", "Offline", "Tom"]);
    assert!(call.drawn(mira).is_some());
    // Good again: once it has been for longer.
    call.pings(100, 40);
    call.for_seconds(8, true);
    assert_eq!(call.tiles()[0], "Mira, poor connection");
    call.for_seconds(4, true);
    assert_eq!(call.tiles()[0], "Mira");
    assert!(call.drawn(mira).is_none());
}

/// She is heard with no delay to speak of, and the media server says that much gets lost.
#[gpui::test]
fn a_tile_says_what_the_media_server_says_of_a_connection(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    call.pings(100, 40);
    let mira = call.mira.id;
    let says = |call: &mut Call<'_>, quality| {
        let identity = mira.to_string();
        let theirs = vec![HeardConnection { identity, quality }];
        call.app
            .shell(|s, _, _| s.client.pretend_connections(theirs));
    };
    says(&mut call, CallQuality::Fair);
    call.for_seconds(2, true);
    assert_eq!(call.tiles()[0], "Mira", "it may be a hiccup");
    call.for_seconds(2, true);
    assert_eq!(call.tiles()[0], "Mira, weak connection");
    assert_eq!(
        call.hover_on(mira),
        "Much of what they send or get is lost on the way"
    );
    says(&mut call, CallQuality::Good);
    call.for_seconds(12, true);
    assert_eq!(call.tiles()[0], "Mira");
}

/// It was three seconds before that was said at all, so it's shown at once, and goes at once.
/// Tom was never measured: he has the sign all the same.
#[gpui::test]
fn a_tile_says_that_nothing_comes_of_someone_until_it_does(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    call.pings(100, 40);
    let (mira, tom) = (call.mira.id, call.tom.id);
    let mut gone = sample(Some(12), &[(mira, None), (tom, None)]);
    for person in &mut gone.people {
        person.cut_off = true;
    }
    let redraws = call.count_redraws();
    call.sampled(gone.clone());
    assert!(redraws.get() > 0);
    let lost = ["Mira, connection lost", "Offline", "Tom, connection lost"];
    assert_eq!(call.tiles(), lost);
    for user in [mira, tom] {
        assert!(call.drawn(user).is_some());
        assert_eq!(call.hover_on(user), "Nothing comes from them just now");
    }
    gone.people[1].cut_off = false;
    call.sampled(gone);
    assert_eq!(call.tiles(), ["Mira, connection lost", "Offline", "Tom"]);
    assert!(call.drawn(tom).is_none());
}

#[gpui::test]
fn what_the_delay_leaves_out_is_said_under_it(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    call.pings(100, 40);
    call.for_seconds(4, true);
    call.open_call_details();
    let tree = a11y_tree::tree(call.app.cx);
    tree.explains(&["Network and buffer. Microphones and speakers add more."]);
}

#[gpui::test]
fn nothing_shows_on_a_server_without_round_trips(cx: &mut TestAppContext) {
    let mut call = in_call(cx, false);
    call.mira_gets_slow();
    assert_eq!(call.tiles(), ["Mira", "Offline", "Tom"]);
    call.open_call_details();
    assert!(call.said_in("Call details").is_some(), "they're open");
    assert_eq!(call.delay_rows(), None, "no Delay to you");
}

/// The sign comes after the name, which doesn't move, and no tile does. The smallest tiles
/// have no name, and the sign still.
#[gpui::test]
fn a_sign_moves_nothing_and_small_tiles_have_it_too(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    let mira = call.mira.id;
    let tile: &'static str = format!("tile-{mira}").leak();
    let name: &'static str = format!("tile-name-{mira}").leak();
    let bounds = |call: &mut Call<'_>, what| call.app.cx.debug_bounds(what);
    call.pings(100, 40);
    call.for_seconds(4, true);
    let before = (bounds(&mut call, tile), bounds(&mut call, name));
    assert!(before.1.is_some());
    call.mira_gets_slow();
    let sign = call.drawn(mira).expect("a sign");
    assert_eq!((bounds(&mut call, tile), bounds(&mut call, name)), before);
    assert!(sign.left() >= before.1.expect("a name").right());
    call.app.cx.simulate_resize(size(px(TIGHT), px(400.0)));
    call.app.cx.run_until_parked();
    assert!(bounds(&mut call, name).is_none(), "too small for a name");
    let (small, sign) = (bounds(&mut call, tile), call.drawn(mira));
    let (small, sign) = (small.expect("a tile"), sign.expect("a sign"));
    assert!(small.contains(&sign.center()), "{sign:?} in {small:?}");
}

#[gpui::test]
fn on_a_camera_the_sign_stands_after_the_name(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    let mira = call.mira.id;
    call.with(&[], &[mira]);
    let name: &'static str = format!("camera-name-{mira}").leak();
    call.pings(100, 40);
    call.for_seconds(4, true);
    let bare = call.app.cx.debug_bounds(name).expect("the name");
    call.mira_gets_slow();
    let whole = call.app.cx.debug_bounds(name).expect("the name");
    assert_eq!(whole, bare);
    assert!(call.drawn(mira).expect("a sign").left() >= whole.right());
}

/// The name gives way, cut at its end, and the sign stays on the tile.
#[gpui::test]
fn beside_a_long_name_the_sign_stays(cx: &mut TestAppContext) {
    let long = "Mira with a name that goes on and on, for longer than any tile there is is wide, \
                whichever window it's in and however few there are in the call with her";
    let mut call = in_call_with(long, cx, true);
    let mira = call.mira.id;
    call.with(&[], &[mira]);
    call.mira_gets_slow();
    let tile: &'static str = format!("tile-{mira}").leak();
    let tile = call.app.cx.debug_bounds(tile).expect("a tile");
    let sign = call.drawn(mira).expect("a sign");
    assert!(sign.right() <= tile.right(), "{sign:?} in {tile:?}");
}

/// By the Menu key on her tile, and by a right-click on it.
#[gpui::test]
fn the_tiles_menu_ends_with_the_number(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    call.pings(100, 40);
    let mira = call.mira.clone();
    let line = "70 ms, a good connection";
    for place in [MenuPlace::Stage(mira.id), MenuPlace::Window] {
        let user = mira.clone();
        (call.app).shell(|s, window, cx| s.person_keyed(user, place, window, cx));
        let tree = a11y_tree::tree(call.app.cx);
        let said = |n: &a11y_tree::A11yNode| n.label.as_deref() == Some(line);
        assert!(tree.nodes.iter().any(said), "{place:?}");
        call.app.press("escape");
    }
}

#[gpui::test]
fn a_new_sign_is_drawn_and_a_number_nobody_sees_isnt(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    call.pings(100, 40);
    let redraws = call.count_redraws();
    // Another number, as good: only the menu and Call details have it.
    call.pings(200, 40);
    assert_eq!(redraws.get(), 0, "a tile says nothing of it");
    call.mira_gets_slow();
    assert!(redraws.get() > 0, "drawn again for the sign");
    call.pings(910, 40);

    // As in a real call each second: a new sample, then the delays, wavering a little.
    let (mira, tom) = (call.mira.id, call.tom.id);
    let redraws = call.count_redraws();
    let mut next = sample(Some(12), &[(mira, Some(16)), (tom, None)]);
    for (round_trip, buffer, bitrate) in [(13, 17, 31_000), (10, 19, 32_000), (14, 14, 30_000)] {
        next.round_trip = Some(ms(round_trip));
        next.received.bitrate = Some(bitrate);
        next.people[0].reception.jitter_buffer = Some(ms(buffer));
        call.sampled(next.clone());
    }
    assert_eq!(redraws.get(), 0, "a steady network");
    // Folded, the stage shows faces only.
    let lounge = call.lounge;
    call.app.shell(|s, _, cx| {
        s.stage_folded = Some(lounge);
        cx.notify();
    });
    let redraws = call.count_redraws();
    call.pings(1400, 40);
    assert_eq!(redraws.get(), 0, "no signs on screen");
    // Call details shows the raw numbers: each sample is drawn while it's open.
    call.open_call_details();
    let redraws = call.count_redraws();
    next.received.bitrate = Some(33_000);
    call.sampled(next);
    assert!(redraws.get() > 0);
}

#[gpui::test]
fn call_details_show_what_each_delay_is_made_of(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    call.pings(100, 40);
    call.open_call_details();
    let miras = "Mira, 72 ms: half their round trip 50 ms, half your round trip 6 ms, buffer 16 ms";
    assert_eq!(
        call.delay_rows().expect("open"),
        [miras, "Tom, not measured: not heard just now"]
    );
    // Tom is heard: his figure comes, live.
    let (mira, tom) = (call.mira.id, call.tom.id);
    call.sampled(sample(Some(12), &[(mira, Some(16)), (tom, Some(24))]));
    assert_eq!(
        call.delay_rows().expect("still open")[1],
        "Tom, 50 ms: half their round trip 20 ms, half your round trip 6 ms, buffer 24 ms"
    );
    // He leaves, and takes his tile and his row along.
    call.with(&[tom], &[]);
    call.sampled(sample(Some(12), &[(mira, Some(16))]));
    assert_eq!(call.tiles().len(), 2);
    assert_eq!(call.delay_rows().expect("open"), [miras]);
    // Straight to her device, her figure to the media server doesn't count.
    let mut direct = sample(Some(12), &[(mira, Some(16))]);
    direct.path = Some(CallPath::Direct { same_network: true });
    call.sampled(direct);
    assert_eq!(
        call.delay_rows().expect("open"),
        ["Mira, 22 ms, direct: half the round trip 6 ms, buffer 16 ms"]
    );
}

#[gpui::test]
fn a_stage_you_only_look_at_shows_no_signs(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    call.pings(100, 40);
    let other = call.other;
    call.app.shell(|s, _, cx| s.select_channel(other, cx));
    assert!(call.app.shell(|s, _, _| s.client.voice_delays().is_some()));
    let mira = call.mira.id;
    assert!(call.drawn(mira).is_none());
    let worked_out = call.app.shell(|s, _, _| s.call_figures.stage.clone());
    assert_eq!(worked_out, None);
}

/// While it reconnects the numbers are from before: no sign shows, and the tiles stay put.
#[gpui::test]
fn no_signs_while_the_call_isnt_connected(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    call.mira_gets_slow();
    let mira = call.mira.id;
    let tile: &'static str = format!("tile-{mira}").leak();
    let before = call.app.cx.debug_bounds(tile).expect("a tile");
    assert!(call.drawn(mira).is_some());
    call.app.shell(|s, _, cx| {
        s.client.pretend_call_state(CallState::Reconnecting);
        cx.notify();
    });
    assert!(call.app.shell(|s, _, _| s.client.voice_delays().is_some()));
    assert!(call.drawn(mira).is_none());
    assert_eq!(call.app.cx.debug_bounds(tile), Some(before));
    assert_eq!(call.tiles(), ["Mira", "Offline", "Tom"]);
}

const ROWS: Option<&str> = Some("The call's numbers");
const COPY: Option<&str> = Some("Copy report");

/// In a low window the rows scroll, by the keys and the wheel, and Copy report stays.
#[gpui::test]
fn call_details_fit_a_low_window(cx: &mut TestAppContext) {
    let long = "Mira with a name that goes on for longer than its column";
    let mut call = in_call_with(long, cx, true);
    call.pings(100, 40);
    call.in_a_low_window();
    call.open_call_details_by_keyboard();
    let rows = call.app.cx.debug_bounds("call-details-rows").expect("open");
    let inside = rows.top() > px(0.0) && rows.bottom() < px(400.0);
    assert!(inside, "{rows:?}");
    let scroll = call.app.shell(|s, _, _| s.call_details.scroll.clone());
    assert!(scroll.max_offset().y > px(0.0), "more than fits");
    assert_eq!(call.keys_on().as_deref(), ROWS, "at once");

    call.app.cx.simulate_keystrokes("down");
    assert_eq!(scroll.offset().y, px(-crate::ui::scroll_keys::A_LINE));
    for _ in 0..9 {
        call.app.cx.simulate_keystrokes("pagedown");
    }
    assert_eq!(scroll.offset().y, -scroll.max_offset().y);
    call.app.cx.simulate_event(gpui::ScrollEvent {
        position: rows.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(30.0))),
        ..Default::default()
    });
    assert_eq!(scroll.offset().y, px(30.0) - scroll.max_offset().y);
}

/// Tab stays in the panel while it has the keys, and Escape gives them back to the bars.
#[gpui::test]
fn opened_by_the_keyboard_the_details_have_the_keys(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    call.pings(100, 40);
    call.open_call_details_by_keyboard();
    assert_eq!(call.keys_on().as_deref(), COPY, "everything fits");
    for key in ["tab", "shift-tab"] {
        assert_eq!(call.keys_after(key).as_deref(), ROWS, "{key}");
        assert_eq!(call.keys_after(key).as_deref(), COPY, "{key}");
    }
    call.app.cx.simulate_keystrokes("escape");
    assert!(!call.details_are_open());
    let bars = call.app.shell(|s, _, _| s.call_details.bars.clone());
    assert_eq!(call.focused(), Some(bars));

    call.in_a_low_window();
    call.open_call_details_by_keyboard();
    assert_eq!(call.keys_on().as_deref(), ROWS, "they scroll");
    assert_eq!(call.keys_after("tab").as_deref(), COPY);
}

#[gpui::test]
fn a_call_that_ends_under_the_details_gives_the_keys_where_you_were(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    let message_box = call.in_the_message_box();
    call.open_call_details_by_keyboard();
    assert_eq!(call.keys_on().as_deref(), COPY);
    call.app.shell(|s, _, cx| {
        s.client.pretend_call_state(CallState::Idle);
        s.on_event(Some(ClientEvent::CallChanged), cx);
    });
    assert!(!call.details_are_open());
    assert_eq!(call.focused(), message_box);
}

#[gpui::test]
fn opened_with_the_mouse_the_details_leave_the_keys_in_the_message_box(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    let message_box = call.in_the_message_box();
    call.open_call_details();
    assert!(call.details_are_open());
    assert_eq!(call.focused(), message_box);
    // A press on its title neither closes it nor takes them.
    let rows = call.app.cx.debug_bounds("call-details-rows").expect("open");
    let title = gpui::point(rows.left() + px(20.0), rows.top() - px(24.0));
    call.app.cx.simulate_click(title, Modifiers::none());
    assert!(call.details_are_open());
    assert_eq!(call.focused(), message_box);
    call.app.cx.simulate_keystrokes("escape");
    assert!(!call.details_are_open());
    assert_eq!(call.focused(), message_box);
}

#[gpui::test]
fn the_connection_bars_close_the_details_they_opened(cx: &mut TestAppContext) {
    let call = in_call(cx, true);
    crate::menu_button_tests::toggles(call.app.cx, "voice-signal");
}
