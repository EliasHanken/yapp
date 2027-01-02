//! The stage in the shell: how high it is, that everyone in the call is seen whole however
//! small it is, and that the tiles take the room there is.

use gpui::{Bounds, Pixels, TestAppContext, px, size};
use time::OffsetDateTime;
use yapp_client_core::cache::DirectView;
use yapp_client_core::call::YourCamera;
use yapp_domain::{ChannelId, ChannelMedium, Role, Seq, TerminalId, UserId};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::share::{ShareDto, ShareKind};
use yapp_protocol::terminal::TerminalShareDto;

use super::RING_FOR;
use super::tile_size::{Grid, STAGE_MIN};
use crate::a11y_tree::tree;
use crate::motion::frames::a_second;
use crate::shell_fixture::{Opened, open, person, workspace};

/// Narrow and wide windows, low and high ones.
fn windows() -> impl Iterator<Item = [f32; 2]> {
    let widths = [crate::NARROWEST_WINDOW, 720.0, 1012.0, 1200.0, 1920.0];
    let heights = [400.0, 600.0, 833.0, 1080.0];
    widths
        .into_iter()
        .flat_map(move |wide| heights.map(|high| [wide, high]))
}

/// One seat in `lounge`.
pub(super) fn seat(lounge: ChannelId, user: UserId) -> VoiceStateDto {
    VoiceStateDto {
        user_id: user,
        channel_id: lounge,
        self_mute: false,
        self_deaf: false,
        sharing: None,
        camera: false,
        muted_by_staff: false,
        aside: None,
        terminal: None,
        second_share: None,
        asking: None,
    }
}

/// You in the lounge's call with `others` and nothing shared. The people come first, then
/// you.
pub(crate) fn in_a_call_of(
    cx: &mut TestAppContext,
    people: usize,
) -> (Opened<'_>, Vec<UserId>, ChannelId) {
    let mut home = workspace("Home", Role::Member, &["lounge"]);
    home.channels[0].medium = ChannelMedium::Voice;
    let lounge = home.channels[0].id;
    let mut o = open(cx, vec![home], vec![]);
    let people = o.shell(|s, _, cx| {
        let mut people: Vec<UserId> = (1..people).map(|_| UserId::new()).collect();
        people.push(s.client.user_id());
        let seats = people.iter().map(|user| seat(lounge, *user)).collect();
        s.client.pretend_in_call(lounge, seats, YourCamera::Off);
        s.select_channel(lounge, cx);
        cx.notify();
        people
    });
    // The stage has opened.
    a_second(o.cx);
    (o, people, lounge)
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
                sound: false,
            }),
            camera: false,
            muted_by_staff: false,
            aside: None,
            terminal: (terminal && i + 1 == others).then(|| TerminalShareDto {
                id: TerminalId::new(),
                since,
            }),
            second_share: None,
            asking: None,
        };
        let mut people: Vec<UserId> = (0..others).map(|_| UserId::new()).collect();
        people.push(s.client.user_id());
        let seats = people.iter().copied().enumerate().map(seat).collect();
        s.client.pretend_in_call(lounge, seats, YourCamera::Off);
        s.select_channel(lounge, cx);
        cx.notify();
        people
    });
    a_second(o.cx);
    (o, people)
}

pub(super) fn resize(o: &mut Opened<'_>, [wide, high]: [f32; 2]) {
    o.cx.simulate_resize(size(px(wide), px(high)));
    o.cx.run_until_parked();
}

pub(crate) fn bounds(o: &mut Opened<'_>, what: &str) -> Bounds<Pixels> {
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

/// The tiles of `people`, as they stand: row by row, each from the left.
pub(super) fn standing(o: &mut Opened<'_>, people: &[UserId]) -> Vec<UserId> {
    let mut placed: Vec<(UserId, Bounds<Pixels>)> = (people.iter())
        .map(|user| (*user, bounds(o, &format!("tile-{user}"))))
        .collect();
    placed.sort_by(|(_, a), (_, b)| {
        (a.top(), a.left())
            .partial_cmp(&(b.top(), b.left()))
            .expect("places")
    });
    placed.into_iter().map(|(user, _)| user).collect()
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
fn with_a_terminal_too_all_are_whole(cx: &mut TestAppContext) {
    for others in [2, 4] {
        let (mut o, people) = in_the_lounge(cx, others, true);
        let mut tiles = tiles_of(&people);
        tiles.push(format!("terminal-{}", people[others - 1]));
        for [wide, high] in windows() {
            resize(&mut o, [wide, high]);
            assert_whole(
                &mut o,
                &tiles,
                &format!("{others} others at {wide} × {high}"),
            );
        }
    }
}

/// The smallest window, a laptop's and a big screen's.
const WINDOWS: [[f32; 2]; 3] = [[560.0, 400.0], [1200.0, 760.0], [2560.0, 1440.0]];

#[gpui::test]
fn tiles_are_one_shape_and_take_the_room_there_is(cx: &mut TestAppContext) {
    for count in [1, 2, 4, 9, 25] {
        let (mut o, people, _) = in_a_call_of(cx, count);
        let tiles: Vec<String> = people.iter().map(|user| format!("tile-{user}")).collect();
        let mut before = None;
        for window in WINDOWS {
            resize(&mut o, window);
            let at = format!("{count} at {window:?}");
            assert_whole(&mut o, &tiles, &at);
            let room = bounds(&mut o, "stage-tiles");
            let placed: Vec<Bounds<Pixels>> = tiles.iter().map(|t| bounds(&mut o, t)).collect();
            let one = placed[0].size;
            for (nth, tile) in placed.iter().enumerate() {
                assert_eq!(tile.size, one, "{at}: all one size");
                for other in &placed[nth + 1..] {
                    assert!(!tile.intersects(other), "{at}: {tile:?} on {other:?}");
                }
            }
            // Between 4:3 and 16:9, as the rule gives it for this room.
            // (Drawn on whole pixels, so a small one is a little off.)
            assert!(
                one.width <= one.height * (16.0 / 9.0) + px(1.0)
                    && one.width >= one.height * (4.0 / 3.0) - px(1.0),
                "{at}: {one:?}"
            );
            let grid = Grid::fitting(room.size, &vec![false; count], None);
            let close = |is: Pixels, wanted: f32| (f32::from(is) - wanted).abs() < 0.6;
            let cell = grid.cell();
            assert!(
                close(one.width, cell.width) && close(one.height, cell.height),
                "{at}: {one:?}, not {cell:?} in {room:?}"
            );
            // Nothing is left over both ways: they reach the room's sides, or its top and
            // bottom, unless one tile alone has all the room it can take.
            let across = placed.iter().map(|t| t.right()).fold(px(0.0), Pixels::max)
                - placed
                    .iter()
                    .map(|t| t.left())
                    .fold(px(f32::MAX), Pixels::min);
            let down = placed.iter().map(|t| t.bottom()).fold(px(0.0), Pixels::max)
                - placed
                    .iter()
                    .map(|t| t.top())
                    .fold(px(f32::MAX), Pixels::min);
            assert!(
                across > room.size.width - px(1.0) || down > room.size.height - px(1.0),
                "{at}: {across:?} × {down:?} of {room:?}"
            );
            // And a bigger window is a bigger tile.
            if let Some(before) = before {
                assert!(one.width > before, "{at}: {one:?}, was {before:?} wide");
            }
            before = Some(one.width);
        }
    }
}

#[gpui::test]
fn the_stage_takes_its_share_of_the_window_and_the_chat_keeps_its_floor(cx: &mut TestAppContext) {
    let (mut o, _, _) = in_a_call_of(cx, 4);
    // Where there's room: 62 % of the window.
    resize(&mut o, [1200.0, 1000.0]);
    let stage = bounds(&mut o, "stage").size.height;
    assert!((stage - px(620.0)).abs() < px(1.0), "{stage:?}");
    // The smallest window: the stage gives way to the chat, down to its own least.
    resize(&mut o, [560.0, 400.0]);
    let stage = bounds(&mut o, "stage");
    assert!(stage.size.height >= px(STAGE_MIN), "{stage:?}");
    assert!(stage.size.height < px(400.0 * 0.62), "{stage:?}");
    let send = bounds(&mut o, "send");
    assert!(
        send.bottom() <= px(400.0),
        "the composer is whole: {send:?}"
    );
    assert!(
        send.top() >= stage.bottom(),
        "and under the stage: {send:?}"
    );
}

/// In a call the room under the stage is low, and new rooms have nothing written in them.
#[gpui::test]
fn an_empty_chat_under_the_stage_keeps_clear_of_the_composer(cx: &mut TestAppContext) {
    let (mut o, _, _) = in_a_call_of(cx, 4);
    resize(&mut o, [1200.0, 760.0]);
    let hello = bounds(&mut o, "move-Say hello");
    let chat = bounds(&mut o, "no-messages");
    assert!(hello.bottom() <= chat.bottom(), "{hello:?} in {chat:?}");
    // The smallest window: what doesn't fit is scrolled to, not under the composer.
    resize(&mut o, [560.0, 400.0]);
    let (chat, send) = (bounds(&mut o, "no-messages"), bounds(&mut o, "send"));
    assert!(chat.bottom() <= send.top(), "{chat:?}, {send:?}");
    assert!(chat.top() >= bounds(&mut o, "stage").bottom());
}

#[gpui::test]
fn a_height_someone_chose_stays_as_a_share_of_the_window(cx: &mut TestAppContext) {
    let (mut o, people) = in_the_lounge(cx, 3, true);
    o.shell(|s, _, cx| {
        s.stage_look.share = Some(0.4);
        cx.notify();
    });
    for high in [833.0, 1200.0] {
        resize(&mut o, [1200.0, high]);
        let stage = bounds(&mut o, "stage").size.height;
        assert!(
            (stage - px(high * 0.4)).abs() < px(1.0),
            "{stage:?} of {high}"
        );
        let mut tiles = tiles_of(&people);
        tiles.push(format!("terminal-{}", people[2]));
        assert_whole(&mut o, &tiles, &format!("{high} high"));
    }
}

#[gpui::test]
fn what_comes_stands_last_and_the_gap_of_who_went_closes(cx: &mut TestAppContext) {
    let (mut o, people, lounge) = in_a_call_of(cx, 4);
    resize(&mut o, [1200.0, 760.0]);
    let people = standing(&mut o, &people);
    // Someone starts to share. The call lists shares first, but nobody moves for one.
    let mut seats: Vec<VoiceStateDto> = people.iter().map(|user| seat(lounge, *user)).collect();
    seats[1].sharing = Some(ShareDto {
        kind: Some(ShareKind::Screen),
        since: OffsetDateTime::UNIX_EPOCH,
        sound: false,
    });
    o.shell(|s, _, cx| {
        s.client.pretend_in_voice(lounge, seats.clone());
        cx.notify();
    });
    assert_eq!(standing(&mut o, &people), people, "nobody moved");
    let last = bounds(&mut o, &format!("tile-{}", people[3]));
    let share = bounds(&mut o, "share-tile");
    assert!(
        (share.top(), share.left()) > (last.top(), last.left()),
        "the share stands last: {share:?} after {last:?}"
    );
    // The first goes: the others close the gap, in the order they had.
    seats.remove(0);
    o.shell(|s, _, cx| {
        s.client.pretend_in_voice(lounge, seats.clone());
        cx.notify();
    });
    // Once they've glided there.
    let glide = std::time::Duration::from_millis(900);
    o.cx.executor().advance_clock(glide);
    o.cx.run_until_parked();
    assert_eq!(standing(&mut o, &people[1..]), people[1..]);
    let first = bounds(&mut o, &format!("tile-{}", people[1]));
    let share = bounds(&mut o, "share-tile");
    assert!((share.top(), share.left()) > (first.top(), first.left()));
}

#[gpui::test]
fn a_crowd_starts_at_the_top_also_when_it_doesnt_fit(cx: &mut TestAppContext) {
    for (others, terminal) in [(60, false), (60, true), (400, false)] {
        let (mut o, people) = in_the_lounge(cx, others, terminal);
        resize(&mut o, [crate::NARROWEST_WINDOW, 400.0]);
        let room = bounds(&mut o, "stage-tiles");
        let first = bounds(&mut o, "share-tile");
        assert!(
            first.top() >= room.top() && first.left() >= room.left(),
            "{first:?} in {room:?}, {} people",
            people.len()
        );
    }
}

/// Whoever isn't in the call you started says why: in words where there's room, else as a
/// sign, down to the smallest window.
#[gpui::test]
fn who_isnt_in_your_call_says_why_where_the_words_dont_fit_too(cx: &mut TestAppContext) {
    let (mut o, _, _) = in_a_call_of(cx, 1);
    let dm = ChannelId::new();
    let mira = person("Mira");
    let id = mira.id;
    o.shell(|s, _, cx| {
        s.directs = vec![DirectView {
            id: dm,
            others: vec![mira],
            latest_seq: Seq::ZERO,
            unread: 0,
            waiting: 0,
            muted: false,
            muted_until: None,
        }];
        let yours = seat(dm, s.client.user_id());
        s.client.pretend_in_call(dm, vec![yours], YourCamera::Off);
        s.select_channel(dm, cx);
    });
    let now = std::time::Instant::now();
    let long_ago = now.checked_sub(RING_FOR).expect("up for longer than that");
    let signs = ["coming-in", "declined", "no-answer"];
    for (since, declines, words, wanted) in [
        (now, false, "Mira, Ringing…", "coming-in"),
        (long_ago, false, "Mira, No answer", "no-answer"),
        (now, true, "Mira, Declined", "declined"),
    ] {
        o.shell(|s, _, cx| {
            s.ring_clock.started(dm, since);
            if declines {
                s.client.pretend_declined(dm, id);
            }
            cx.notify();
        });
        resize(&mut o, [1200.0, 1000.0]);
        let said = tree(o.cx);
        assert!(
            said.nodes.iter().any(|n| n.label.as_deref() == Some(words)),
            "{words}"
        );
        for sign in signs {
            assert_eq!(o.cx.debug_bounds(sign), None, "it says so in words");
        }
        resize(&mut o, [crate::shell_fixture::TIGHT, 400.0]);
        let (sign, tiles) = (bounds(&mut o, wanted), bounds(&mut o, "stage-tiles"));
        assert!(tiles.contains(&sign.center()), "{sign:?} in {tiles:?}");
        for other in signs.into_iter().filter(|sign| *sign != wanted) {
            assert_eq!(o.cx.debug_bounds(other), None, "{words}: only its own");
        }
    }
}
