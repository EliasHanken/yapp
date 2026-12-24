//! The stage in the shell: how high it is, and that everyone in the call is seen whole,
//! however small it is.

use gpui::{Bounds, Pixels, TestAppContext, px, size};
use time::OffsetDateTime;
use yapp_client_core::call::YourCamera;
use yapp_domain::{ChannelMedium, Role, TerminalId, UserId};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::{ShareDto, ShareKind};
use yapp_protocol::terminal::TerminalShareDto;

use super::SMALLEST_TERMINAL;
use crate::shell_fixture::{Opened, open, workspace};

/// Narrow and wide windows, low and high ones.
fn windows() -> impl Iterator<Item = [f32; 2]> {
    let widths = [crate::NARROWEST_WINDOW, 720.0, 1012.0, 1200.0, 1920.0];
    let heights = [400.0, 600.0, 833.0, 1080.0];
    widths
        .into_iter()
        .flat_map(move |wide| heights.map(|high| [wide, high]))
}

/// You in the lounge's call with `others`: the first of them shares their screen, the last
/// a terminal if `terminal`. The people come first, then you.
fn in_the_lounge(
    cx: &mut TestAppContext,
    others: usize,
    terminal: bool,
) -> (Opened<'_>, Vec<UserId>) {
    let mut home = workspace("Home", Role::Member, &["lounge"]);
    home.channels[0].medium = ChannelMedium::Voice;
    let lounge = home.channels[0].id;
    let mut o = open(cx, vec![home], vec![]);
    let people = o.shell(|s, _, cx| {
        let since = OffsetDateTime::UNIX_EPOCH;
        let seat = |(i, user): (usize, UserId)| VoiceStateDto {
            user_id: user,
            channel_id: lounge,
            self_mute: false,
            self_deaf: false,
            sharing: (i == 0).then_some(ShareDto {
                kind: Some(ShareKind::Screen),
                since,
            }),
            camera: false,
            muted_by_staff: false,
            aside: None,
            terminal: (terminal && i + 1 == others).then(|| TerminalShareDto {
                id: TerminalId::new(),
                since,
            }),
        };
        let mut people: Vec<UserId> = (0..others).map(|_| UserId::new()).collect();
        people.push(s.client.user_id());
        let seats = people.iter().copied().enumerate().map(seat).collect();
        s.client.pretend_in_call(lounge, seats, YourCamera::Off);
        s.select_channel(lounge, cx);
        cx.notify();
        people
    });
    (o, people)
}

fn resize(o: &mut Opened<'_>, [wide, high]: [f32; 2]) {
    o.cx.simulate_resize(size(px(wide), px(high)));
    o.cx.run_until_parked();
}

fn bounds(o: &mut Opened<'_>, what: &str) -> Bounds<Pixels> {
    // Its name is wanted for as long as the program runs.
    let what: &'static str = what.to_owned().leak();
    o.cx.debug_bounds(what)
        .unwrap_or_else(|| panic!("no {what}"))
}

/// All of `tiles` are in the part of the stage that shows them.
fn assert_whole(o: &mut Opened<'_>, tiles: &[String], when: &str) {
    let room = bounds(o, "stage-tiles");
    for tile in tiles {
        let is = bounds(o, tile);
        assert!(
            is.top() >= room.top() - px(0.5)
                && is.bottom() <= room.bottom() + px(0.5)
                && is.left() >= room.left() - px(0.5)
                && is.right() <= room.right() + px(0.5),
            "{when}: {tile} is {is:?}, in {room:?}"
        );
    }
}

fn tiles_of(people: &[UserId]) -> Vec<String> {
    let people = people.iter().map(|user| format!("tile-{user}"));
    people.chain(["share-tile".to_owned()]).collect()
}

#[gpui::test]
fn a_share_and_everyone_are_whole_at_every_size(cx: &mut TestAppContext) {
    let (mut o, people) = in_the_lounge(cx, 1, false);
    let tiles = tiles_of(&people);
    for window in windows() {
        resize(&mut o, window);
        assert_whole(&mut o, &tiles, &format!("at {window:?}"));
    }
}

#[gpui::test]
fn with_a_terminal_too_all_are_whole_and_its_letters_stay_letters(cx: &mut TestAppContext) {
    // The lowest windows have room for three people beside both, the others for more.
    for (others, lowest) in [(2, 400.0), (4, 600.0)] {
        let (mut o, people) = in_the_lounge(cx, others, true);
        let terminal = format!("terminal-{}", people[others - 1]);
        let mut tiles = tiles_of(&people);
        tiles.push(terminal.clone());
        for [wide, high] in windows().filter(|[_, high]| *high >= lowest) {
            resize(&mut o, [wide, high]);
            let at = format!("{others} others at {wide} × {high}");
            assert_whole(&mut o, &tiles, &at);
            let is = bounds(&mut o, &terminal).size;
            assert!(is.width >= px(SMALLEST_TERMINAL.0), "{at}: {is:?}");
            // As large as it gets wherever there is some room.
            if wide > crate::NARROWEST_WINDOW && high > 400.0 {
                assert_eq!(is.width, px(256.0), "{at}");
            }
        }
    }
}

#[gpui::test]
fn a_terminal_makes_the_stage_higher_and_nobody_smaller(cx: &mut TestAppContext) {
    let window = [1200.0, 1000.0];
    let (mut o, people) = in_the_lounge(cx, 3, true);
    resize(&mut o, window);
    let with = bounds(&mut o, "stage-tiles").size.height;
    let share = bounds(&mut o, "share-tile").size.width;
    assert_eq!(share, px(256.0));
    assert_whole(&mut o, &tiles_of(&people), "with a terminal");
    assert!(with < px(1000.0 * 0.65), "the messages keep some room");
    drop(o);
    let (mut o, _) = in_the_lounge(cx, 3, false);
    resize(&mut o, window);
    assert!(bounds(&mut o, "stage-tiles").size.height < with);
}

#[gpui::test]
fn a_height_someone_chose_stays_and_all_are_whole_in_it(cx: &mut TestAppContext) {
    let (mut o, people) = in_the_lounge(cx, 3, true);
    o.shell(|s, _, cx| {
        s.stage_height = Some(300.0);
        cx.notify();
    });
    resize(&mut o, [1200.0, 833.0]);
    assert!(bounds(&mut o, "stage-tiles").size.height < px(300.0));
    let mut tiles = tiles_of(&people);
    tiles.push(format!("terminal-{}", people[2]));
    assert_whole(&mut o, &tiles, "300 high");
}

#[gpui::test]
fn a_crowd_that_doesnt_fit_starts_at_the_top(cx: &mut TestAppContext) {
    for terminal in [false, true] {
        let (mut o, people) = in_the_lounge(cx, 60, terminal);
        resize(&mut o, [crate::NARROWEST_WINDOW, 400.0]);
        let room = bounds(&mut o, "stage-tiles");
        let first = bounds(&mut o, "share-tile");
        assert!(
            first.top() >= room.top(),
            "{first:?} in {room:?}, {} people",
            people.len()
        );
    }
}
