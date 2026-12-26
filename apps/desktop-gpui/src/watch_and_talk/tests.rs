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
    }
}

/// You in lounge's call, Ada's screen large, in a window this big.
fn watching(cx: &mut TestAppContext, width: f32) -> Opened<'_> {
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
        s.enlarged_share = Some(ada);
        s.focus_composer(window, cx);
        cx.notify();
    });
    o.cx.run_until_parked();
    o
}

fn shows(o: &mut Opened<'_>, what: &'static str) -> bool {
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
    assert!(tree.has("Button", "Show everything (Esc)"));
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
            let others = back.iter().map(|who| seat(lounge, *who, true));
            s.client
                .pretend_server_restarted(others.chain([you]).collect());
            cx.notify();
        });
        let alone = a11y_tree::tree(o.cx).has("Button", "Show everything (Esc)");
        assert_eq!(alone, !back.is_empty());
    }
}

#[test]
fn the_picture_is_always_larger_than_the_chat() {
    for room in (200..2400).map(|w| w as f32) {
        if let Chat::Beside(chat) = chat(room, false) {
            assert!((CHAT_MIN..=PANEL_WIDTH).contains(&chat));
            assert!(room - chat > chat, "{room}");
        }
    }
    assert_eq!(chat(428.0, false), Chat::LastMessage, "a 720 point window");
    assert!(matches!(chat(908.0, false), Chat::Beside(_)));
    assert_eq!(chat(908.0, true), Chat::Away);
}

/// The buttons at the top of the window: of what you share and what ended, and of a picture
/// that is large with the rest around it.
const BARS: [&str; 4] = [
    "sharing-sound",
    "sharing-stop",
    "terminal-stop",
    "camera-note-close",
];
const LARGE: [&str; 3] = ["only-picture", "share-shrink", "share-close"];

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
            s.client.pretend_rings(vec![IncomingCall {
                channel: ChannelId::new(),
                from: ada.expect("whose it is"),
                since: time::OffsetDateTime::now_utc(),
            }]);
            let wide = "Something happened that takes a good many words to tell all about";
            s.show_toast(wide, None, cx);
            cx.notify();
        });
        for (width, height) in [(1440.0, 900.0), (900.0, 600.0), (560.0, 400.0)] {
            o.cx.simulate_resize(size(px(width), px(height)));
            o.cx.run_until_parked();
            assert_eq!(o.shell(|s, _, _| s.picture_alone()), alone, "{width} wide");
            let mut at = |name| Some((name, o.cx.debug_bounds(name)?));
            let way_back = alone.then_some("everything-back");
            let floating: Vec<_> = (way_back.into_iter().chain(["ring-card", "toast"]))
                .filter_map(&mut at)
                .collect();
            assert_eq!(floating.len(), 2 + usize::from(alone), "{floating:?}");
            let bars = BARS.iter().filter(|_| yours);
            let large = LARGE.iter().filter(|_| !alone);
            let expected: Vec<_> = bars.chain(large).copied().collect();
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
                assert!(!covered, "the way back stays in sight, {width} wide");
            }
        }
    }
}

/// The `nth` press of the left button at `at`, and up again.
fn press(o: &mut Opened<'_>, at: Point<Pixels>, nth: usize) {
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
