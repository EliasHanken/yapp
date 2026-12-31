//! Your bar as your time alone in a call runs out, and after it did.

use std::time::Duration;

use gpui::{Bounds, Pixels, TestAppContext, px, size};
use yapp_client_core::cache::DirectView;
use yapp_client_core::call::YourCamera;
use yapp_client_core::{AloneBecause, ClientEvent, LeftAlone};
use yapp_domain::{ChannelId, ChannelMedium, ChannelUse, Role, Seq};
use yapp_protocol::http::VoiceStateDto;

use super::{LEAVING, leaving_line, left_line};
use crate::a11y_tree::tree;
use crate::lifecycle::PutAway;
use crate::shell_fixture::{Opened, not_for_you, open, person, workspace};

const STAY: &str = "Stay in the call";
const LEFT: &str = "You left lounge, as everyone else had left.";

/// The general channel, open while you're alone in the lounge's call.
fn in_the_lounge(cx: &mut TestAppContext) -> (Opened<'_>, ChannelId) {
    let mut home = workspace("Home", Role::Owner, &["general", "lounge"]);
    home.channels[1].medium = ChannelMedium::Voice;
    let (general, lounge) = (home.channels[0].id, home.channels[1].id);
    let mut o = open(cx, vec![home], Vec::new());
    o.cx.simulate_resize(size(px(1200.0), px(900.0)));
    o.shell(|s, _, cx| s.select_channel(general, cx));
    in_call(&mut o, lounge);
    (o, lounge)
}

fn in_call(o: &mut Opened<'_>, room: ChannelId) {
    o.shell(|s, _, cx| {
        let seat = VoiceStateDto {
            user_id: s.client.user_id(),
            channel_id: room,
            self_mute: false,
            self_deaf: false,
            sharing: None,
            camera: false,
            muted_by_staff: false,
            terminal: None,
            aside: None,
            second_share: None,
            asking: None,
        };
        s.client.pretend_online();
        s.client.pretend_in_call(room, vec![seat], YourCamera::Off);
        s.on_event(Some(ClientEvent::VoiceChanged), cx);
    });
}

fn leaving(o: &mut Opened<'_>, within: Option<Duration>) {
    o.shell(|s, _, cx| {
        s.client.pretend_leaving_alone(within);
        s.on_event(Some(ClientEvent::VoiceChanged), cx);
    });
}

const SOON: Option<Duration> = Some(Duration::from_secs(25));

fn left(o: &mut Opened<'_>, channel: ChannelId) {
    o.shell(|s, _, cx| {
        s.client.pretend_left_alone(LeftAlone {
            channel,
            because: AloneBecause::OthersLeft,
        });
        s.on_event(Some(ClientEvent::VoiceChanged), cx);
    });
}

fn said(o: &mut Opened<'_>, line: &str) -> bool {
    tree(o.cx).has("Status", line)
}

#[test]
fn the_lines_say_how_long_and_why() {
    let line = |ms| leaving_line(Duration::from_millis(ms));
    assert_eq!(
        line(30_000),
        "Nobody else is here. You leave in 30 seconds."
    );
    assert_eq!(line(1_001), "Nobody else is here. You leave in 2 seconds.");
    assert_eq!(line(1_000), "Nobody else is here. You leave in 1 second.");
    assert_eq!(left_line(AloneBecause::OthersLeft, "lounge"), LEFT);
    assert_eq!(
        left_line(AloneBecause::NobodyCame, "Mira"),
        "You left Mira, as nobody else came."
    );
}

#[gpui::test]
fn your_bar_says_youre_leaving_and_the_keyboard_stays(cx: &mut TestAppContext) {
    let (mut o, _) = in_the_lounge(cx);
    assert!(!said(&mut o, LEAVING));
    leaving(&mut o, SOON);
    assert!(said(&mut o, LEAVING));
    o.bring_to_front();
    o.tab_to(STAY);
    o.press("enter");
    o.cx.run_until_parked();
    assert_eq!(o.shell(|s, _, _| s.client.leaving_alone()), None);
    assert!(!said(&mut o, LEAVING));
    assert!(!tree(o.cx).has("Button", STAY));
    // The countdown stops too.
    o.cx.executor().advance_clock(Duration::from_secs(2));
    o.cx.run_until_parked();
    assert!(o.shell(|s, _, _| s.alone_ticker.is_none()));
    writes_on(&mut o);
}

/// The button that had the keys is gone: they're back in the message box.
fn writes_on(o: &mut Opened<'_>) {
    o.cx.simulate_input("on we go");
    let written = o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
    assert_eq!(written, "on we go");
}

/// The bar has one line at a time, and this one can't wait.
#[gpui::test]
fn it_has_the_place_of_what_else_the_bar_says(cx: &mut TestAppContext) {
    let (mut o, _) = in_the_lounge(cx);
    assert!(o.cx.debug_bounds("voice-bar-words").is_some());
    leaving(&mut o, SOON);
    assert!(o.cx.debug_bounds("voice-bar-words").is_none());
    leaving(&mut o, None);
    assert!(o.cx.debug_bounds("voice-bar-words").is_some());
}

#[gpui::test]
fn it_takes_no_keys_from_what_you_write(cx: &mut TestAppContext) {
    let (mut o, lounge) = in_the_lounge(cx);
    o.bring_to_front();
    o.shell(|s, window, cx| s.focus_composer(window, cx));
    o.cx.simulate_input("hello ");
    leaving(&mut o, SOON);
    o.cx.simulate_input("th");
    left(&mut o, lounge);
    o.cx.simulate_input("ere");
    let written = o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
    assert_eq!(written, "hello there");
}

/// All of `name` is in the window, and it has some width to be read in.
fn readable(o: &mut Opened<'_>, name: &'static str) -> Bounds<Pixels> {
    let bounds = o.cx.debug_bounds(name).expect(name);
    let bar = o.cx.debug_bounds("your-call").expect("your bar");
    assert!(bar.top() >= px(0.0) && bar.bottom() <= px(400.0));
    assert!(bounds.left() >= bar.left() && bounds.right() <= bar.right());
    assert!(bounds.top() >= bar.top() && bounds.bottom() <= bar.bottom());
    assert!(bounds.size.width > px(100.0), "{name}: {bounds:?}");
    bounds
}

#[gpui::test]
fn both_fit_the_smallest_window(cx: &mut TestAppContext) {
    let (mut o, lounge) = in_the_lounge(cx);
    o.cx.simulate_resize(size(px(crate::NARROWEST_WINDOW), px(400.0)));
    o.lay_sidebar_over();
    leaving(&mut o, SOON);
    readable(&mut o, "leaving-alone");
    left(&mut o, lounge);
    readable(&mut o, "left-alone");
}

#[gpui::test]
fn afterwards_it_says_why_until_youve_seen_it(cx: &mut TestAppContext) {
    let (mut o, lounge) = in_the_lounge(cx);
    leaving(&mut o, SOON);
    // The screen is locked meanwhile.
    o.cx.update(|_, cx| cx.set_global(PutAway::ScreenLocked));
    left(&mut o, lounge);
    o.cx.executor().advance_clock(Duration::from_secs(3_600));
    o.cx.run_until_parked();
    assert!(said(&mut o, LEFT));
    assert!(!said(&mut o, LEAVING));

    o.bring_to_front();
    assert!(said(&mut o, LEFT), "back at it");
    o.tab_to("OK");
    o.press("enter");
    o.cx.run_until_parked();
    assert!(!said(&mut o, LEFT));
    writes_on(&mut o);
}

#[gpui::test]
fn a_folded_call_says_so_all_the_same(cx: &mut TestAppContext) {
    let (mut o, lounge) = in_the_lounge(cx);
    o.shell(|s, _, cx| {
        s.select_channel(lounge, cx);
        s.fold_or_show_call(cx);
    });
    leaving(&mut o, SOON);
    assert!(said(&mut o, LEAVING));
    assert!(tree(o.cx).has("Button", STAY));
    left(&mut o, lounge);
    assert!(said(&mut o, LEFT));
}

#[gpui::test]
fn a_conversations_call_goes_by_its_people(cx: &mut TestAppContext) {
    let (mut o, _) = in_the_lounge(cx);
    let dm = ChannelId::new();
    o.shell(|s, _, _| {
        s.directs = vec![DirectView {
            id: dm,
            others: vec![person("Mira")],
            latest_seq: Seq::ZERO,
            unread: 0,
            waiting: 0,
            muted: false,
            muted_until: None,
        }]
    });
    in_call(&mut o, dm);
    leaving(&mut o, SOON);
    assert!(said(&mut o, LEAVING));
    left(&mut o, dm);
    assert!(said(&mut o, "You left Mira, as everyone else had left."));
}

/// Nobody took you out of it, even if you couldn't join it again.
#[gpui::test]
fn leaving_by_yourself_is_not_being_taken_out(cx: &mut TestAppContext) {
    let (mut o, lounge) = in_the_lounge(cx);
    o.shell(|s, _, _| {
        let home = s.workspaces[0].id;
        (s.client).pretend_access(home, lounge, not_for_you(ChannelUse::Join));
    });
    left(&mut o, lounge);
    assert!(o.shell(|s, _, _| s.toasts.showing().is_none()));
}

/// Your bar went with it, so the page has the same line, once, and it moves nothing as the
/// sidebar is laid over it.
#[gpui::test]
fn with_the_sidebar_away_the_page_says_it_and_has_stay(cx: &mut TestAppContext) {
    let (mut o, lounge) = in_the_lounge(cx);
    leaving(&mut o, SOON);
    assert!(o.cx.debug_bounds("alone-bar").is_none(), "your bar has it");
    o.press("cmd-shift-b");
    assert!(said(&mut o, LEAVING));
    let title = o.cx.debug_bounds("channel-title").expect("the header");
    let stays = |o: &mut Opened<'_>| {
        let tree = tree(o.cx);
        let stays = tree.with_role("Button").into_iter();
        stays.filter(|b| b.label.as_deref() == Some(STAY)).count()
    };
    let at = o.cx.debug_bounds("sidebar-button").expect("the button");
    o.cx.simulate_click(at.center(), gpui::Modifiers::none());
    o.cx.run_until_parked();
    assert_eq!(stays(&mut o), 1, "only your bar's");
    assert_eq!(o.cx.debug_bounds("channel-title"), Some(title));
    o.press("escape");
    assert_eq!(stays(&mut o), 1, "only the page's");
    o.tab_to(STAY);
    o.press("enter");
    o.cx.run_until_parked();
    assert!(!said(&mut o, LEAVING), "you stay");

    left(&mut o, lounge);
    assert!(said(&mut o, LEFT), "and that you left, and why");
    o.tab_to("OK");
    o.press("enter");
    o.cx.run_until_parked();
    assert!(!said(&mut o, LEFT));
}

/// What the rail says of the end hides nothing else it says.
#[gpui::test]
fn in_the_rail_the_end_is_said_beside_the_rest(cx: &mut TestAppContext) {
    let (mut o, _) = in_the_lounge(cx);
    leaving(&mut o, SOON);
    o.shell(|s, _, cx| {
        s.client.pretend_mute_not_told();
        cx.notify();
    });
    o.press("cmd-shift-b");
    let tree = tree(o.cx);
    let room = tree.labelled("Show the call in the sidebar");
    let hint = room.description.clone().expect("why");
    assert!(hint.starts_with(LEAVING), "{hint}");
    assert!(hint.contains("they may see you unmuted"), "{hint}");
}
