//! A share made large, with the chat beside it.

use gpui::{
    Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, TestAppContext, px, size,
};
use yapp_client_core::HeldBack;
use yapp_client_core::call::{CallState, ScreenShare};
use yapp_domain::{ChannelId, ChannelMedium, Role, UserId};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::{ShareDto, ShareKind};
use yapp_protocol::voice_host::HeldBackBy;

use super::*;
use crate::a11y_tree;
use crate::shell_fixture::{Opened, message, open, person, seq, workspace};

pub(crate) fn seat(room: ChannelId, user: UserId, shares: bool) -> VoiceStateDto {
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

/// You in lounge's call, Ada's screen large, in a window this big.
pub(crate) fn watching(cx: &mut TestAppContext, width: f32) -> Opened<'_> {
    let mut home = workspace("Home", Role::Member, &["lounge", "general"]);
    home.channels[0].medium = ChannelMedium::Voice;
    home.channels[0].latest_seq = seq(1);
    let lounge = home.channels[0].id;
    let said = message(lounge, 1, &person("Ann"), "Try the other branch");
    let mut o = open(cx, vec![home], vec![said]);
    o.cx.simulate_resize(size(px(width), px(800.0)));
    o.shell(|s, window, cx| {
        let (ada, me) = (UserId::new(), s.client.user_id());
        let seats = vec![seat(lounge, ada, true), seat(lounge, me, false)];
        s.client.pretend_in_voice(lounge, seats);
        s.client.watch_share(ada);
        s.select_channel(lounge, cx);
        s.enlarged_share = Some(ada.into());
        s.focus_composer(window, cx);
        cx.notify();
    });
    o.cx.run_until_parked();
    o
}

pub(crate) fn shows(o: &mut Opened<'_>, what: &'static str) -> bool {
    o.cx.debug_bounds(what).is_some()
}

#[gpui::test]
fn you_can_write_while_you_watch(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let tree = a11y_tree::tree(o.cx);
    assert!(tree.nodes.iter().any(|n| {
        let label = n.label.as_deref().unwrap_or_default();
        label.starts_with("Ann") && label.contains("other branch")
    }));
    assert!(tree.has("Region", "The call"), "faces and buttons under it");
    o.cx.simulate_input("On it");
    let typed = o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
    assert_eq!(typed, "On it");
    assert!(o.shell(|s, _, _| s.watching_large()), "still large");
}

/// Escape is for what has the keys: on the picture it makes that small, and what you write to
/// an agent beside it stays so.
#[gpui::test]
fn escape_on_the_picture_leaves_the_field_with_its_agent(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.bring_to_front();
    o.shell(|s, window, cx| {
        let me = s.client.user_id();
        let atlas = crate::ai_field::made_up::agent("Atlas", me, true);
        s.pretend_agents(vec![atlas], cx);
        s.turn_to_ai(true, window, cx);
        window.focus(&s.focus, cx);
    });
    let now =
        |o: &mut Opened<'_>| o.shell(|s, _, _| (s.watching_large(), s.asks_agent().is_some()));
    assert_eq!(now(&mut o), (true, true));
    o.press("escape");
    assert_eq!(now(&mut o), (false, true));
    o.shell(|s, window, cx| s.focus_composer(window, cx));
    o.press("escape");
    assert_eq!(now(&mut o), (false, false));
}

#[gpui::test]
fn blocking_whose_share_you_watch_closes_it_and_offers_no_other_look(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let block = |s: &mut Shell, cx: &mut Context<Shell>| {
        let seats = s.client.voice_in(s.channel.expect("lounge"));
        let ada = seats.iter().find(|seat| seat.sharing.is_some());
        s.client.pretend_blocked(ada.expect("shares").user_id);
        s.on_event(Some(yapp_client_core::ClientEvent::BlocksChanged), cx);
        cx.notify();
    };
    o.shell(|s, _, cx| block(s, cx));
    o.cx.run_until_parked();
    assert!(!o.shell(|s, _, _| s.watching_large()));
    let tree = a11y_tree::tree(o.cx);
    let of_the_share = |n: &&a11y_tree::A11yNode| {
        let label = n.label.as_deref().unwrap_or_default();
        label.contains("'s screen, ")
    };
    let shares: Vec<_> = tree.nodes.iter().filter(of_the_share).collect();
    assert_eq!(shares.len(), 1, "{shares:?}");
    assert_eq!(shares[0].role, "Group", "nothing to press");
    assert!(
        shares[0]
            .label
            .as_deref()
            .unwrap_or_default()
            .ends_with("blocked")
    );
}

#[gpui::test]
fn a_narrow_window_has_the_last_message_which_opens_the_chat(cx: &mut TestAppContext) {
    let mut o = watching(cx, 720.0);
    assert!(shows(&mut o, "last-message") && shows(&mut o, "call-strip"));
    let strip = o.cx.debug_bounds("call-strip").expect("shown");
    assert!(strip.right() <= px(720.0), "all of it in the window");
    o.tab_to("Last message, Ann: Try the other branch. Back to the chat");
    o.press("enter");
    assert!(!o.shell(|s, _, _| s.watching_large()));
}

#[gpui::test]
fn one_key_leaves_the_picture_alone_and_escape_brings_the_rest_back(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.cx.simulate_keystrokes("cmd-shift-f");
    let tree = a11y_tree::tree(o.cx);
    assert!(!tree.has("Region", "The call"));
    assert!(!tree.has("List", "Channels"), "nor the sidebar");
    assert!(tree.has("Button", "Show everything"));
    o.cx.simulate_keystrokes("escape");
    assert!(a11y_tree::tree(o.cx).has("List", "Channels"));
    assert!(o.shell(|s, _, _| s.watching_large()), "still large");
    o.cx.simulate_keystrokes("escape");
    assert!(!o.shell(|s, _, _| s.watching_large()));
}

#[gpui::test]
fn the_message_box_has_the_keys_again_when_the_chat_is_back(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.cx.simulate_keystrokes("cmd-shift-f");
    o.cx.run_until_parked();
    o.cx.simulate_keystrokes("escape");
    o.cx.run_until_parked();
    o.cx.simulate_input("Back");
    let typed = o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
    assert_eq!(typed, "Back");
}

/// Ada's screen alone in the window, while you share a window of Films and a terminal; and
/// what hears whether your share is told to stop.
fn alone_and_sharing(
    cx: &mut TestAppContext,
) -> (Opened<'_>, yapp_client_core::call::PretendShareSound) {
    use yapp_client_core::call::{ShareStarted, ShareTarget, SoundOf, YourTerminal};
    let mut o = watching(cx, 1200.0);
    let asked = o.shell(|s, _, cx| {
        let started = ShareStarted {
            sound: Some(SoundOf::App(Some("Films".into()))),
            ..ShareStarted::default()
        };
        s.client.pretend_sharing(ShareTarget::SystemPicker, started);
        s.client
            .pretend_your_terminal(YourTerminal::On { watchers: vec![] });
        s.on_event(Some(yapp_client_core::ClientEvent::ShareChanged), cx);
        s.client.pretend_share_sound()
    });
    o.cx.simulate_keystrokes("cmd-shift-f");
    o.cx.run_until_parked();
    (o, asked)
}

fn rests(o: &mut Opened<'_>, seconds: u64) {
    for _ in 0..seconds {
        o.cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        o.cx.run_until_parked();
    }
}

fn points_at(o: &mut Opened<'_>, at: Point<Pixels>) {
    o.cx.simulate_mouse_move(at, None, Modifiers::none());
    o.cx.run_until_parked();
}

const BAR: &str = "full-screen-bar";

#[gpui::test]
fn the_bar_of_a_picture_alone_goes_and_comes_and_the_sign_stays(cx: &mut TestAppContext) {
    let (mut o, mut asked) = alone_and_sharing(cx);
    assert!(shows(&mut o, BAR), "at first");
    assert!(!shows(&mut o, "sharing-bar"), "the picture fills it all");
    let middle = o.cx.debug_bounds("large-picture").expect("large");
    assert_eq!(middle.size, size(px(1200.0), px(800.0)));
    rests(&mut o, 5);
    assert!(!shows(&mut o, BAR), "gone, so nothing unseen is pressed");
    assert!(shows(&mut o, "small-sign") && shows(&mut o, "your-microphone"));

    points_at(&mut o, middle.center());
    assert!(shows(&mut o, BAR), "the mouse brings it");
    rests(&mut o, 2);
    points_at(&mut o, middle.origin);
    rests(&mut o, 2);
    assert!(shows(&mut o, BAR), "while it moves");
    let bar = o.cx.debug_bounds(BAR).expect("the bar");
    points_at(&mut o, bar.center());
    rests(&mut o, 9);
    assert!(shows(&mut o, BAR), "with the pointer on it");

    let stop = o.cx.debug_bounds("full-screen-stop").expect("one press");
    o.cx.simulate_click(stop.center(), Modifiers::none());
    assert!(asked.was_stopped());
    points_at(&mut o, middle.origin);
    rests(&mut o, 5);
    assert!(!shows(&mut o, BAR));

    o.cx.simulate_keystrokes("escape");
    o.cx.run_until_parked();
    assert!(shows(&mut o, "sharing-bar"), "the line again");
}

/// The pointer goes out of the window from the bar, without another move.
#[gpui::test]
fn the_bar_goes_when_the_pointer_left_the_window_from_it(cx: &mut TestAppContext) {
    let (mut o, _asked) = alone_and_sharing(cx);
    let bar = o.cx.debug_bounds(BAR).expect("the bar").center();
    points_at(&mut o, bar);
    rests(&mut o, 5);
    assert!(shows(&mut o, BAR), "with the pointer on it");
    o.cx.simulate_event(gpui::MouseExitEvent {
        position: bar,
        ..Default::default()
    });
    // Each draw looks for the pointer where it was last.
    for _ in 0..5 {
        o.shell(|_, _, cx| cx.notify());
        rests(&mut o, 1);
    }
    assert!(!shows(&mut o, BAR));
    assert!(
        !o.shell(|s, _, _| s.over_picture.is_watched()),
        "nobody looks on"
    );
    // The first move brings it, the next is on it.
    points_at(&mut o, bar);
    points_at(&mut o, bar);
    rests(&mut o, 5);
    assert!(shows(&mut o, BAR), "back on it");
}

#[gpui::test]
fn tab_brings_the_bar_and_goes_through_it(cx: &mut TestAppContext) {
    let (mut o, mut asked) = alone_and_sharing(cx);
    rests(&mut o, 5);
    assert!(!shows(&mut o, BAR));
    o.press("tab");
    assert!(shows(&mut o, BAR));
    o.press("space");
    let muted = o.until(|s| s.client.voice_choice().self_mute);
    assert!(muted, "on your microphone first");
    // It goes with the keys on it, and they are free for the next.
    rests(&mut o, 5);
    assert!(!shows(&mut o, BAR));
    o.press("tab");
    assert!(shows(&mut o, BAR));
    o.tab_to("Stop both");
    o.press("enter");
    assert!(asked.was_stopped());
    o.tab_to("Show everything");
    o.press("enter");
    assert!(!o.shell(|s, _, _| s.picture_alone()));
    o.cx.run_until_parked();
    o.cx.simulate_input("Back");
    let typed = o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
    assert_eq!(typed, "Back", "the message box had them before");
}

/// A screen reader can't bring what it doesn't find; for the eye the bar still goes.
#[gpui::test]
fn a_screen_reader_finds_the_bar_also_while_it_isnt_seen(cx: &mut TestAppContext) {
    let (mut o, _asked) = alone_and_sharing(cx);
    let _ = a11y_tree::tree(o.cx);
    rests(&mut o, 5);
    assert!(!o.shell(|s, _, _| s.over_picture.bar_shows()));
    let tree = a11y_tree::tree(o.cx);
    for button in ["Stop both", "Show everything"] {
        assert!(tree.has("Button", button), "{button}");
    }
    let bar = o.cx.debug_bounds(BAR).expect("there, unseen");
    points_at(&mut o, bar.center());
    assert!(o.shell(|s, _, _| s.over_picture.bar_shows()), "seen first");
}

/// In one order, so each is where it was in the last call.
#[gpui::test]
fn the_bar_has_its_buttons_in_one_order(cx: &mut TestAppContext) {
    let (o, _asked) = alone_and_sharing(cx);
    let buttons = [
        "full-screen-voice-0",
        "share-volume",
        "full-screen-sound",
        "full-screen-stop",
        "everything-back",
    ];
    let at = buttons.map(|name| o.cx.debug_bounds(name).expect(name));
    assert!(at.is_sorted_by(|a, b| a.right() < b.left()), "{at:?}");

    // What the one at the bottom opens is over the bar, not on it.
    o.cx.simulate_click(at[1].center(), Modifiers::none());
    o.cx.run_until_parked();
    let menu = o.cx.debug_bounds("tile-menu").expect("the volume");
    assert!(
        menu.bottom() <= at[1].top() && menu.top() >= px(0.0),
        "{menu:?}"
    );
}

/// A large picture has no line of its own above it: its name and its buttons lie on it.
#[gpui::test]
fn name_and_buttons_lie_on_a_large_picture(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let picture = o.cx.debug_bounds("large-picture").expect("large");
    for what in ["large-name", "large-buttons"] {
        let on_it = o.cx.debug_bounds(what).expect(what);
        assert!(picture.contains(&on_it.origin) && picture.contains(&on_it.bottom_right()));
    }
    o.tab_to("Only the picture");
    o.press("enter");
    assert!(o.shell(|s, _, _| s.picture_alone()));
}

/// Alone with the picture, without the call's buttons: what your microphone does still
/// shows, and follows it.
#[gpui::test]
fn a_picture_alone_still_says_if_your_microphone_is_on(cx: &mut TestAppContext) {
    let mut o = watching(cx, 720.0);
    let says = |o: &mut Opened<'_>, what: &str| {
        let tree = a11y_tree::tree(o.cx);
        let heard = tree.with_role("Status");
        let heard: Vec<_> = heard.iter().filter_map(|n| n.label.clone()).collect();
        assert!(heard.iter().any(|l| l == what), "{what}: {heard:?}");
    };
    assert!(!shows(&mut o, "your-microphone"), "the bar has it");
    o.cx.simulate_keystrokes("cmd-shift-f");
    says(&mut o, "Your microphone is on");
    for (state, what) in [
        (
            CallState::Connecting,
            "Nobody hears you yet: the call is connecting",
        ),
        (CallState::Reconnecting, "The call is reconnecting"),
        (CallState::Connected, "Your microphone is on"),
    ] {
        o.shell(|s, _, cx| {
            s.client.pretend_call_state(state);
            cx.notify();
        });
        says(&mut o, what);
    }
    let sign =
        o.cx.debug_bounds("your-microphone")
            .expect("on the picture");
    assert!(sign.size.width <= px(32.0) && sign.right() <= px(720.0));

    let (lounge, me) = o.shell(|s, _, _| (s.channel.expect("lounge"), s.client.user_id()));
    let mine = |o: &mut Opened<'_>, mute, deaf| {
        o.shell(|s, _, cx| {
            let mut seats = s.client.voice_in(lounge);
            for seat in seats.iter_mut().filter(|seat| seat.user_id == me) {
                (seat.self_mute, seat.self_deaf) = (mute, deaf);
            }
            s.client.pretend_in_voice(lounge, seats);
            cx.notify();
        });
        o.cx.run_until_parked();
    };
    mine(&mut o, true, false);
    says(&mut o, "Your microphone is muted");
    mine(&mut o, true, true);
    says(&mut o, "You're deafened, and nobody hears you");
    mine(&mut o, false, false);
    o.shell(|s, _, cx| {
        s.client.pretend_held_back(HeldBack {
            by: HeldBackBy::Mute,
            until: None,
        });
        cx.notify();
    });
    o.cx.run_until_parked();
    says(&mut o, "Muted by a moderator");
}

#[gpui::test]
fn the_key_does_nothing_with_nothing_large(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Member, &["general"]);
    let o = open(cx, vec![home], Vec::new());
    o.cx.simulate_keystrokes("cmd-shift-f");
    assert!(a11y_tree::tree(o.cx).has("List", "Channels"));
}

/// Once the share ends, the next one doesn't open alone in the window.
#[gpui::test]
fn the_picture_alone_ends_with_the_picture(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.cx.simulate_keystrokes("cmd-shift-f");
    let ada = o.shell(|s, _, cx| {
        let ada = s.enlarged_share.take().expect("large");
        cx.notify();
        ada
    });
    o.cx.run_until_parked();
    o.shell(|s, _, cx| {
        s.enlarged_share = Some(ada);
        cx.notify();
    });
    assert!(a11y_tree::tree(o.cx).has("List", "Channels"));
}

/// The server restarts: nobody is known to share, then the picture is back, alone as it was.
#[gpui::test]
fn the_picture_alone_comes_back_after_a_restart(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.cx.simulate_keystrokes("cmd-shift-f");
    let (lounge, ada) = o.shell(|s, _, cx| {
        s.client.pretend_server_away();
        cx.notify();
        (s.channel.expect("the lounge"), s.enlarged_share)
    });
    let ada = ada.expect("large");
    let tree = a11y_tree::tree(o.cx);
    assert!(
        tree.has("List", "Channels"),
        "no picture, so the rest shows"
    );
    for back in [vec![], vec![ada]] {
        o.shell(|s, _, cx| {
            let you = seat(lounge, s.client.user_id(), false);
            let others = back.iter().map(|who| seat(lounge, who.user, true));
            s.client
                .pretend_server_restarted(others.chain([you]).collect());
            cx.notify();
        });
        let alone = a11y_tree::tree(o.cx).has("Button", "Show everything");
        assert_eq!(alone, !back.is_empty());
    }
}

/// The buttons at the top of the window: of what you share and what ended, and of a picture
/// that is large with the rest around it.
const BARS: [&str; 4] = [
    "camera-note-close",
    "sharing-sound",
    "sharing-more",
    "sharing-stop",
];
const LARGE: [&str; 3] = ["only-picture", "share-shrink", "share-close"];
/// Alone, the picture has these in its bar at the bottom.
const ALONE: [&str; 3] = ["full-screen-sound", "full-screen-stop", "everything-back"];

/// Nothing that floats lies on a button at the top: with your share, your terminal and a
/// note about your camera all at once and none, the picture alone and not, in a window of
/// any size, and all of it in sight.
#[gpui::test]
fn nothing_lies_over_a_button_at_the_top(cx: &mut TestAppContext) {
    use yapp_client_core::call::{ShareStarted, ShareTarget, SoundOf, YourCamera, YourTerminal};
    use yapp_client_core::{ClientEvent, IncomingCall};

    let mut o = watching(cx, 1200.0);
    for (yours, alone) in [(false, true), (true, true), (true, false), (false, false)] {
        o.shell(|s, _, cx| {
            let (room, ada) = (s.channel.expect("lounge"), s.enlarged_share);
            let seats = s.client.voice_in(room);
            s.client.pretend_in_call(room, seats, YourCamera::Off);
            if yours {
                let started = ShareStarted {
                    sound: Some(SoundOf::App(Some("Films".into()))),
                    ..ShareStarted::default()
                };
                (s.client).pretend_sharing(ShareTarget::Window(7), started);
                let on = YourTerminal::On { watchers: vec![] };
                s.client.pretend_your_terminal(on);
                s.your_camera.note = Some("Your camera stopped".to_owned());
            } else {
                s.client.pretend_share(ScreenShare::Off);
                s.client.pretend_your_terminal(YourTerminal::Off);
                s.your_camera.note = None;
            }
            s.on_event(Some(ClientEvent::ShareChanged), cx);
            s.enlarged_share = ada;
            s.only_picture = alone;
            if alone {
                s.bring_bar(cx);
            }
            s.client.pretend_rings(vec![IncomingCall {
                channel: ChannelId::new(),
                from: ada.expect("whose it is").user,
                since: time::OffsetDateTime::now_utc(),
            }]);
            let wide = "Something happened that takes a good many words to tell all about";
            s.show_toast(wide, None, cx);
            s.tell_of_lost_call(room, cx);
            cx.notify();
        });
        for (width, height) in [(1440.0, 900.0), (900.0, 600.0), (560.0, 400.0)] {
            o.cx.simulate_resize(size(px(width), px(height)));
            o.cx.run_until_parked();
            assert_eq!(o.shell(|s, _, _| s.picture_alone()), alone, "{width} wide");
            let mut at = |name| Some((name, o.cx.debug_bounds(name)?));
            let corner = alone.then_some("picture-corner");
            let floating: Vec<_> = (corner.into_iter().chain(["ring-card", "toast", "notice"]))
                .filter_map(&mut at)
                .collect();
            assert_eq!(floating.len(), 3 + usize::from(alone), "{floating:?}");
            let bars = match (yours, alone) {
                (true, true) => &BARS[..1],
                (true, false) => &BARS[..],
                (false, _) => &[],
            };
            let on_it = match (yours, alone) {
                (_, false) => &LARGE[..],
                (true, true) => &ALONE[..],
                (false, true) => &ALONE[2..],
            };
            let expected: Vec<_> = bars.iter().chain(on_it).copied().collect();
            let under: Vec<_> = expected.iter().copied().filter_map(&mut at).collect();
            assert_eq!(under.len(), expected.len(), "{under:?} of {expected:?}");
            // Where there is no room for all of it, what must be free is what ends a share.
            let must = |name: &str| height >= 600.0 || name.ends_with("-stop");
            let under: Vec<_> = under.into_iter().filter(|(name, _)| must(name)).collect();
            let window = size(px(width), px(height));
            for (name, b) in floating.iter().chain(&under) {
                let inside = b.right() <= window.width && b.bottom() <= window.height;
                assert!(inside, "{name} is out of sight, {width} wide: {b:?}");
            }
            for (over, a) in &floating {
                for (button, b) in &under {
                    let apart = !a.intersects(b);
                    assert!(apart, "{over} on {button}, {width} wide: {a:?} {b:?}");
                }
            }
            if alone {
                let covered = floating[0].1.intersects(&floating[1].1);
                assert!(!covered, "what you send stays in sight, {width} wide");
            }
        }
    }
}

/// The `nth` press of the left button at `at`, and up again.
pub(crate) fn press(o: &mut Opened<'_>, at: Point<Pixels>, nth: usize) {
    o.cx.simulate_event(MouseDownEvent {
        position: at,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: nth,
        first_mouse: false,
    });
    o.cx.simulate_event(MouseUpEvent {
        position: at,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: nth,
    });
    o.cx.run_until_parked();
}

/// As Escape does: first the rest of the window comes back, then the picture shrinks.
#[gpui::test]
fn a_double_click_on_a_large_picture_goes_back(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.cx.simulate_keystrokes("cmd-shift-f");
    let twice = |o: &mut Opened<'_>| {
        let at = o.cx.debug_bounds("large-picture").expect("large").center();
        press(o, at, 1);
        press(o, at, 2);
    };
    let at = o.cx.debug_bounds("large-picture").expect("large").center();
    press(&mut o, at, 1);
    assert!(o.shell(|s, _, _| s.picture_alone()), "once is nothing");
    twice(&mut o);
    assert!(!o.shell(|s, _, _| s.picture_alone()));
    assert!(o.shell(|s, _, _| s.watching_large()), "still large");
    twice(&mut o);
    assert!(!o.shell(|s, _, _| s.watching_large()));
}

/// The first press makes it large, and the second lands on the large picture: that isn't a
/// double-click on it.
#[gpui::test]
fn a_double_click_on_a_tile_makes_it_large_and_leaves_it_so(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    o.shell(|s, _, cx| s.close_large(cx));
    o.cx.run_until_parked();
    let at = o.cx.debug_bounds("share-tile").expect("a tile").center();
    press(&mut o, at, 1);
    assert!(o.shell(|s, _, _| s.watching_large()));
    press(&mut o, at, 2);
    assert!(o.shell(|s, _, _| s.watching_large()), "it stays");
}

/// A press on the picture some time before has nothing to do with a double-click on a button
/// that leaves it alone in the window, where the second lands on the picture.
#[gpui::test]
fn a_double_click_on_only_the_picture_leaves_it_alone(cx: &mut TestAppContext) {
    let mut o = watching(cx, 1200.0);
    let picture = o.cx.debug_bounds("large-picture").expect("large").center();
    press(&mut o, picture, 1);
    let button = o.cx.debug_bounds("only-picture").expect("its button");
    press(&mut o, button.center(), 1);
    assert!(o.shell(|s, _, _| s.picture_alone()));
    press(&mut o, picture, 2);
    assert!(o.shell(|s, _, _| s.picture_alone()), "it stays");

    // And the way back, which lies on the picture.
    let back = o.cx.debug_bounds("everything-back").expect("the way back");
    press(&mut o, back.center(), 1);
    assert!(!o.shell(|s, _, _| s.picture_alone()));
    press(&mut o, picture, 2);
    assert!(o.shell(|s, _, _| s.watching_large()), "still large");
}
