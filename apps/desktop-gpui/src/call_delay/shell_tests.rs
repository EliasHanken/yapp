//! Each person's delay in the shell, over an offline client pretending a call: on the
//! stage's tiles and in Call details, in words for screen readers, live as figures come,
//! nothing without the feature, a figure or room, and no redraw for a change nobody sees.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{Modifiers, TestAppContext, px, size};
use yapp_client_core::ClientEvent;
use yapp_client_core::call::{CallPath, CallState, CallStats, PersonStats, Reception, YourCamera};
use yapp_domain::{ChannelId, ChannelMedium, Role, UserId};
use yapp_protocol::http::{UserDto, VoiceStateDto};
use yapp_protocol::ping::VoicePingDto;

use crate::a11y_tree;
use crate::shell_fixture::{Opened, message, open, person, workspace};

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

    /// In the narrowest and a low window.
    fn in_a_low_window(&mut self) {
        let low = size(px(crate::NARROWEST_WINDOW), px(400.0));
        self.app.cx.simulate_resize(low);
        self.app.cx.run_until_parked();
    }

    /// Whether `user`'s figure is drawn, and how much of the window it takes.
    fn drawn(&mut self, user: UserId) -> Option<gpui::Bounds<gpui::Pixels>> {
        // Its name is wanted for as long as the program runs.
        self.app.cx.debug_bounds(format!("delay-{user}").leak())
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
fn tiles_show_your_round_trip_and_each_persons_delay(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    call.pings(100, 40);
    // Mira: 100 / 2 + 12 / 2 + 16 = 72 ms. Tom hasn't been heard yet.
    assert_eq!(
        call.tiles(),
        ["Mira, delay good", "Offline, round trip good", "Tom",]
    );
    let (me, mira, tom) = (call.me, call.mira.id, call.tom.id);
    let there = [me, mira, tom].map(|user| call.drawn(user).is_some());
    assert_eq!(there, [true, true, false]);
}

#[gpui::test]
fn nothing_shows_on_a_server_without_round_trips(cx: &mut TestAppContext) {
    let mut call = in_call(cx, false);
    call.pings(100, 40);
    assert_eq!(call.tiles(), ["Mira", "Offline", "Tom"]);
    call.open_call_details();
    assert!(call.said_in("Call details").is_some(), "they're open");
    assert_eq!(call.delay_rows(), None, "no Delay to you");
}

/// Small tiles, and a figure that comes, change nothing else on the stage.
#[gpui::test]
fn a_figure_moves_nothing_and_small_tiles_go_without(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    let mira = call.mira.id;
    let tile: &'static str = format!("tile-{mira}").leak();
    let bounds = |call: &mut Call<'_>| call.app.cx.debug_bounds(tile).expect("a tile");
    let before = bounds(&mut call);
    assert!(call.drawn(mira).is_none());
    call.pings(100, 40);
    assert!(call.drawn(mira).is_some());
    assert_eq!(bounds(&mut call), before);
    // The narrowest and lowest window.
    let smallest = size(px(crate::NARROWEST_WINDOW), px(400.0));
    call.app.cx.simulate_resize(smallest);
    call.app.cx.run_until_parked();
    assert!(call.drawn(mira).is_none());
    let small = bounds(&mut call);
    assert!(call.tiles()[0].contains("delay good"), "still said");
    // As small as they'd be on a server that has no figures at all.
    call.app.shell(|s, _, cx| {
        s.client.pretend_server_has_voice_pings(false);
        cx.notify();
    });
    assert_eq!(bounds(&mut call), small);
}

#[gpui::test]
fn on_a_camera_the_figure_stands_after_the_name(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    let mira = call.mira.id;
    call.with(&[], &[mira]);
    let name: &'static str = format!("camera-name-{mira}").leak();
    let tile: &'static str = format!("tile-{mira}").leak();
    let bare = call.app.cx.debug_bounds(name).expect("the name");
    call.pings(100, 40);
    let whole = call.app.cx.debug_bounds(name).expect("the name");
    let figure = call.drawn(mira).expect("room for both");
    assert_eq!(whole.size, bare.size);
    assert!(figure.left() >= whole.right() && figure.top() < whole.bottom());
    assert!(figure.right() <= call.app.cx.debug_bounds(tile).expect("a tile").right());
}

#[gpui::test]
fn on_a_camera_a_long_name_keeps_all_the_room(cx: &mut TestAppContext) {
    let long = "Mira with a name that goes on for longer than a tile is wide";
    let mut call = in_call_with(long, cx, true);
    let mira = call.mira.id;
    call.with(&[], &[mira]);
    let name: &'static str = format!("camera-name-{mira}").leak();
    let before = call.app.cx.debug_bounds(name).expect("the name");
    call.pings(100, 40);
    assert_eq!(call.app.cx.debug_bounds(name), Some(before));
    // In the row under it, which isn't shown.
    let figure = call.drawn(mira).expect("laid out");
    assert!(figure.top() >= before.bottom(), "{figure:?}, {before:?}");
}

#[gpui::test]
fn a_new_figure_is_drawn_and_one_that_looks_the_same_isnt(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    call.pings(100, 40);
    let redraws = call.count_redraws();
    // Mira's network gets slow: 900 / 2 + 6 + 16 = 472 ms, past G.114's 400 ms line.
    call.pings(900, 40);
    assert!(redraws.get() > 0, "drawn again for it");
    assert_eq!(call.tiles()[0], "Mira, delay poor", "it may be a hiccup");
    call.pings(910, 40);
    assert_eq!(call.tiles()[0], "Mira, delay poor, mostly their connection");
    call.pings(100, 40);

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
    call.pings(400, 40);
    assert_eq!(redraws.get(), 0, "no figures on screen");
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
fn a_stage_you_only_look_at_shows_no_figures(cx: &mut TestAppContext) {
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

/// While it reconnects the numbers are from before: none shows, and the tiles stay put.
#[gpui::test]
fn no_figures_while_the_call_isnt_connected(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    call.pings(100, 40);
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

/// Where no figure is drawn, a new one draws nothing; a screen reader still says each.
#[gpui::test]
fn figures_too_small_to_draw_draw_nothing_again(cx: &mut TestAppContext) {
    let mut call = in_call(cx, true);
    call.pings(100, 40);
    let smallest = size(px(crate::NARROWEST_WINDOW), px(400.0));
    call.app.cx.simulate_resize(smallest);
    call.app.cx.run_until_parked();
    let redraws = call.count_redraws();
    call.pings(900, 40);
    assert_eq!(redraws.get(), 0, "nothing on screen says it");
    assert_eq!(call.tiles()[0], "Mira, delay poor");
    let redraws = call.count_redraws();
    call.pings(100, 40);
    assert!(redraws.get() > 0, "for the screen reader");
    assert_eq!(call.tiles()[0], "Mira, delay good");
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
