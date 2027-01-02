//! The strip opens into the stage when you join, and the stage goes back into it.

use gpui::{Bounds, Pixels, TestAppContext, px};
use yapp_client_core::call::YourCamera;
use yapp_domain::{ChannelId, ChannelMedium, Role, UserId};

use crate::motion::frames::{a_second, frame};
use crate::shell_fixture::{Opened, open, workspace};
use crate::stage::shell_tests::{bounds, seat};

/// You before an empty voice room.
fn before_the_lounge(cx: &mut TestAppContext) -> (Opened<'_>, [ChannelId; 2], UserId) {
    let mut home = workspace("Home", Role::Member, &["lounge", "hall"]);
    for channel in &mut home.channels {
        channel.medium = ChannelMedium::Voice;
    }
    let [lounge, hall] = [home.channels[0].id, home.channels[1].id];
    let mut o = open(cx, vec![home], vec![]);
    let you = o.shell(|s, _, cx| {
        s.client.pretend_in_voice(lounge, Vec::new());
        s.client.pretend_left_call();
        s.select_channel(lounge, cx);
        cx.notify();
        s.client.user_id()
    });
    a_second(o.cx);
    (o, [lounge, hall], you)
}

fn join(o: &mut Opened<'_>, lounge: ChannelId, you: UserId) {
    o.shell(|s, _, cx| {
        let seats = vec![seat(lounge, you)];
        s.client.pretend_in_call(lounge, seats, YourCamera::Off);
        cx.notify();
    });
}

fn leave(o: &mut Opened<'_>) {
    o.shell(|s, _, cx| {
        s.client.pretend_left_call();
        cx.notify();
    });
}

fn high(o: &mut Opened<'_>) -> f32 {
    bounds(o, "stage").size.height.into()
}

fn moves(o: &mut Opened<'_>) -> bool {
    o.shell(|s, _, _| s.stage_look.opening.moves())
}

/// What `of` is in each frame until the stage rests. The shell's tests ask for frames all the
/// time (`motion::frames::a_second`), so it's the way itself that's asked.
fn until_rest(o: &mut Opened<'_>, of: impl Fn(&mut Opened<'_>) -> f32) -> Vec<f32> {
    let mut seen = vec![of(o)];
    while moves(o) {
        frame(o.cx);
        seen.push(of(o));
        assert!(seen.len() < 120, "it never comes to rest");
    }
    seen
}

/// How high the stage is in each frame until it rests.
fn heights(o: &mut Opened<'_>) -> Vec<f32> {
    until_rest(o, high)
}

fn near(a: Bounds<Pixels>, b: Bounds<Pixels>, by: f32) -> bool {
    let off = [
        a.left() - b.left(),
        a.top() - b.top(),
        a.right() - b.right(),
        a.bottom() - b.bottom(),
    ];
    off.iter().all(|off| off.abs() <= px(by))
}

#[gpui::test]
fn joining_opens_the_strip_and_your_tile_comes_out_of_join(cx: &mut TestAppContext) {
    let (mut o, [lounge, _], you) = before_the_lounge(cx);
    let (strip, button) = (high(&mut o), bounds(&mut o, "stage-join"));
    let tile = format!("tile-{you}");
    join(&mut o, lounge, you);
    assert!((high(&mut o) - strip).abs() < 1.0, "it begins as the strip");
    let first = bounds(&mut o, &tile);
    assert!(near(first, button, 2.0), "{first:?} out of {button:?}");
    let seen = heights(&mut o);
    assert!(seen.is_sorted(), "only ever further: {seen:?}");
    let widest = seen
        .windows(2)
        .map(|two| two[1] - two[0])
        .fold(0.0, f32::max);
    assert!(widest < 60.0, "no jump, not at its end either: {seen:?}");
    // It rests where a stage that never moved stands.
    let (stage, rests) = (high(&mut o), bounds(&mut o, &tile));
    assert!(stage > 4.0 * strip);
    o.cx.update(|_, cx| cx.set_reduce_motion(true));
    o.shell(|_, _, cx| cx.notify());
    assert!(near(bounds(&mut o, &tile), rests, 0.5));
    assert_eq!(high(&mut o), stage);
    assert!(!moves(&mut o));
}

#[gpui::test]
fn your_tile_reaches_its_place_without_a_jump(cx: &mut TestAppContext) {
    let (mut o, [lounge, _], you) = before_the_lounge(cx);
    let tile = format!("tile-{you}");
    join(&mut o, lounge, you);
    let wide = until_rest(&mut o, |o| bounds(o, &tile).size.width.into());
    let last = wide.len() - 1;
    assert!((wide[last] - wide[last - 1]).abs() < 3.0, "{wide:?}");
}

#[gpui::test]
fn leaving_goes_the_same_way_back_and_quicker(cx: &mut TestAppContext) {
    let (mut o, [lounge, _], you) = before_the_lounge(cx);
    let (strip, button) = (high(&mut o), bounds(&mut o, "stage-join"));
    join(&mut o, lounge, you);
    let coming = heights(&mut o);
    leave(&mut o);
    assert!((high(&mut o) - coming[coming.len() - 1]).abs() < 1.0);
    // Join is there from the first frame, where it stays.
    assert!(near(bounds(&mut o, "stage-join"), button, 0.5));
    bounds(&mut o, &format!("tile-{you}"));
    let going = heights(&mut o);
    assert!(going.iter().rev().is_sorted(), "{going:?}");
    assert!(going.len() < coming.len());
    assert!((going[going.len() - 1] - strip).abs() < 1.0);
    let gone: &'static str = format!("tile-{you}").leak();
    assert!(o.cx.debug_bounds(gone).is_none());
}

#[gpui::test]
fn it_turns_round_where_it_is(cx: &mut TestAppContext) {
    let (mut o, [lounge, _], you) = before_the_lounge(cx);
    join(&mut o, lounge, you);
    (0..8).for_each(|_| _ = frame(o.cx));
    let half = high(&mut o);
    leave(&mut o);
    assert!((high(&mut o) - half).abs() < 1.0);
    let back = heights(&mut o);
    assert!(back[back.len() - 1] < half / 2.0);
}

#[gpui::test]
fn with_less_motion_or_in_another_channel_it_stands_at_once(cx: &mut TestAppContext) {
    let (mut o, [lounge, hall], you) = before_the_lounge(cx);
    let strip = high(&mut o);
    o.cx.update(|_, cx| cx.set_reduce_motion(true));
    join(&mut o, lounge, you);
    assert!(high(&mut o) > 4.0 * strip);
    o.cx.update(|_, cx| cx.set_reduce_motion(false));
    o.shell(|s, _, cx| s.select_channel(hall, cx));
    assert!((high(&mut o) - strip).abs() < 1.0, "the hall is a strip");
    o.shell(|s, _, cx| s.select_channel(lounge, cx));
    assert!(high(&mut o) > 4.0 * strip, "and the call stands");
}

#[gpui::test]
fn folding_goes_the_same_way(cx: &mut TestAppContext) {
    let (mut o, [lounge, _], you) = before_the_lounge(cx);
    join(&mut o, lounge, you);
    a_second(o.cx);
    let stage = high(&mut o);
    o.shell(|s, _, cx| s.fold_or_show_call(cx));
    let folding = heights(&mut o);
    assert!((folding[0] - stage).abs() < 1.0 && folding.len() > 5);
    let face = bounds(&mut o, &format!("strip-{you}"));
    o.shell(|s, _, cx| s.fold_or_show_call(cx));
    let first = bounds(&mut o, &format!("tile-{you}"));
    assert!(near(first, face, 2.0), "{first:?} out of {face:?}");
    let opened = heights(&mut o);
    assert!((opened[opened.len() - 1] - stage).abs() < 1.0);
}

#[gpui::test]
fn what_sends_your_picture_is_told_the_last_size_at_once(cx: &mut TestAppContext) {
    let (mut o, [lounge, _], you) = before_the_lounge(cx);
    join(&mut o, lounge, you);
    let told = o.shell(|s, _, _| s.stage_look.shown.told());
    a_second(o.cx);
    let tile = bounds(&mut o, &format!("tile-{you}")).size;
    let (wide, high) = told.expect("told");
    assert!(
        (wide - f32::from(tile.width)).abs() < 3.0,
        "{told:?} of {tile:?}"
    );
    assert!(
        (high - f32::from(tile.height)).abs() < 3.0,
        "{told:?} of {tile:?}"
    );
}
