//! What you send leaves the field and lands as its row.

use gpui::{Bounds, Pixels, TestAppContext, px, size};
use yapp_client_core::ClientEvent;
use yapp_client_core::cache::DeliveryState;
use yapp_domain::{ChannelId, Role};
use yapp_protocol::http::UserDto;

use crate::at_rest;
use crate::composer::ComposeTarget;
use crate::message_list::{now_ms, shows_pending};
use crate::motion::frames::frame;
use crate::shell_fixture::{Opened, message, open, person, workspace};

mod ends;
mod threads;

/// #general with `n` messages of Ann in it, and the keys in its field.
fn chat(cx: &mut TestAppContext, n: i64) -> (Opened<'_>, ChannelId, UserDto) {
    let home = workspace("Home", Role::Member, &["general"]);
    let channel = home.channels[0].id;
    let ann = person("Ann");
    let said = (1..=n).map(|nth| message(channel, nth, &ann, "One of many lines"));
    let mut o = open(cx, vec![home], said.collect());
    o.cx.simulate_resize(size(px(1200.0), px(800.0)));
    o.bring_to_front();
    o.shell(|s, window, cx| s.focus_composer(window, cx));
    rests(&mut o);
    (o, channel, ann)
}

fn rests(o: &mut Opened<'_>) {
    for _ in 0..80 {
        frame(o.cx);
    }
}

fn rows(o: &mut Opened<'_>) -> usize {
    o.shell(|s, _, _| s.list.as_ref().expect("open").len())
}

fn words(o: &mut Opened<'_>, row: usize) -> Bounds<Pixels> {
    let name: &'static str = Box::leak(format!("text-{row}").into_boxed_str());
    o.cx.debug_bounds(name).expect("drawn")
}

fn field(o: &mut Opened<'_>) -> Bounds<Pixels> {
    o.shell(|s, _, cx| s.composer.input.read(cx).drawn_at())
        .expect("drawn")
}

fn says(o: &mut Opened<'_>, channel: ChannelId, n: i64, who: &UserDto, body: &str) {
    let said = message(channel, n, who, body);
    let kept = o.cache.apply_messages(vec![said]);
    o.rt.block_on(kept).expect("kept");
    o.shell(|s, _, cx| {
        let came = ClientEvent::MessagesChanged {
            channel_id: channel,
        };
        s.on_event(Some(came), cx);
    });
    o.run_jobs();
}

/// Goes on until `row`, which nobody takes here, says "Sending…" under its words. It does so half
/// a second after it was sent by the computer's clock, not by the test's, and is a line higher
/// from then on. Before places are compared that has to be over, or it comes in between.
fn says_its_sending(o: &mut Opened<'_>, pane: ComposeTarget, row: usize) {
    let says = o.until(|s| {
        let row = s.list_of(pane).and_then(|list| list.row(row));
        row.is_some_and(|row| {
            row.state == DeliveryState::Pending && shows_pending(row.created_at_ms, now_ms())
        })
    });
    assert!(says, "it waits to be sent");
    o.shell(|_, _, cx| cx.notify());
}

/// Follows the words of `row` to where they come to rest: without a jump, and hardly past it.
fn lands(o: &mut Opened<'_>, row: usize) -> Bounds<Pixels> {
    let mut before = words(o, row);
    for nth in 0..80 {
        frame(o.cx);
        let now = words(o, row);
        assert!(
            now.top() <= before.top() + px(0.5),
            "frame {nth}: back down"
        );
        let far = f32::from(before.top() - now.top());
        assert!(far < 60.0, "frame {nth}: {far} at once");
        before = now;
    }
    before
}

#[gpui::test]
fn it_goes_from_the_field_to_its_row(cx: &mut TestAppContext) {
    let (mut o, ..) = chat(cx, 40);
    o.cx.simulate_input("On my way");
    frame(o.cx);
    let from = field(&mut o);
    o.press("enter");
    o.run_jobs();
    let row = rows(&mut o) - 1;
    assert_eq!(row, 40, "the row is there");
    let sets_out = words(&mut o, row);
    assert!(
        (sets_out.top() - from.top()).abs() < px(3.0),
        "{sets_out:?} {from:?}"
    );
    assert!((sets_out.left() - from.left()).abs() < px(3.0));
    // Nobody waits for it.
    let now = o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
    assert_eq!(now, "");
    o.cx.simulate_input("And");
    let now = o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
    assert_eq!(now, "And");
    let lies = lands(&mut o, row);
    assert!(lies.bottom() < from.top(), "over the field");
    assert!(lies.top() < from.top() - px(20.0));
}

#[gpui::test]
fn two_at_once_land_each_in_its_own_row(cx: &mut TestAppContext) {
    let (mut o, channel, ann) = chat(cx, 40);
    for _ in 0..2 {
        o.cx.simulate_input("ok");
        frame(o.cx);
        o.press("enter");
        o.run_jobs();
        frame(o.cx);
    }
    says(&mut o, channel, 41, &ann, "Me too");
    assert_eq!(rows(&mut o), 43);
    rests(&mut o);
    let tops: Vec<Pixels> = (40..43).map(|row| words(&mut o, row).top()).collect();
    assert!(
        tops.is_sorted() && tops[0] < tops[1] && tops[1] < tops[2],
        "{tops:?}"
    );
    let composer = o.cx.debug_bounds("composer-box").expect("drawn");
    assert!(words(&mut o, 42).bottom() <= composer.top());
}

#[gpui::test]
fn from_further_up_you_see_it_land(cx: &mut TestAppContext) {
    let (mut o, ..) = chat(cx, 200);
    o.shell(|s, _, cx| {
        crate::list_scroll::reveal(&s.list.as_ref().expect("open").state, 20);
        cx.notify();
    });
    rests(&mut o);
    o.cx.simulate_input("Down here");
    frame(o.cx);
    o.press("enter");
    o.run_jobs();
    let row = rows(&mut o) - 1;
    lands(&mut o, row);
    assert!(o.shell(|s, _, _| s.list.as_ref().expect("open").state.is_following_tail()));
}

#[gpui::test]
fn a_long_one_keeps_its_end_where_it_was(cx: &mut TestAppContext) {
    let (mut o, ..) = chat(cx, 40);
    let long = "A line of it, which goes on for a while\n".repeat(30);
    o.shell(|s, _, cx| {
        let input = s.composer.input.clone();
        input.update(cx, |input, cx| input.set_text(&long, cx));
    });
    rests(&mut o);
    let from = field(&mut o);
    o.press("enter");
    o.run_jobs();
    let row = rows(&mut o) - 1;
    let sets_out = words(&mut o, row);
    assert!((sets_out.bottom() - from.bottom()).abs() < px(3.0));
    rests(&mut o);
    let composer = o.cx.debug_bounds("composer-box").expect("drawn");
    let lies = words(&mut o, row);
    assert!(lies.bottom() <= composer.top() && lies.bottom() > composer.top() - px(60.0));
}

/// With less motion asked for it's simply there.
#[gpui::test]
fn with_less_motion_its_there(cx: &mut TestAppContext) {
    let (mut o, ..) = chat(cx, 40);
    o.cx.update(|_, cx| cx.set_reduce_motion(true));
    rests(&mut o);
    o.cx.simulate_input("On my way");
    frame(o.cx);
    o.press("enter");
    o.run_jobs();
    let row = rows(&mut o) - 1;
    frame(o.cx);
    let there = words(&mut o, row);
    for _ in 0..10 {
        frame(o.cx);
        assert_eq!(there, words(&mut o, row));
    }
}

/// Once it has landed nothing is drawn for it any more, nor for the empty field and the note.
#[gpui::test]
fn what_you_sent_rests(cx: &mut TestAppContext) {
    let (mut o, ..) = chat(cx, 40);
    at_rest::watch(&o.shell, o.cx);
    for less in [false, true] {
        o.cx.update(|_, cx| cx.set_reduce_motion(less));
        rests(&mut o);
        let before = rows(&mut o);
        o.cx.simulate_input("On my way");
        frame(o.cx);
        o.press("enter");
        o.run_jobs();
        assert_eq!(rows(&mut o), before + 1, "the row is there");
        let place = format!("the chat after a message of yours, less motion: {less}");
        at_rest::is_still(o.cx, &place, &[]);
    }
}

/// What others write settles as it did: only what you saw leave lands.
#[gpui::test]
fn what_you_didnt_write_here_doesnt_fly(cx: &mut TestAppContext) {
    let (mut o, channel, ann) = chat(cx, 40);
    says(&mut o, channel, 41, &ann, "Hello");
    let me = o.shell(|s, _, _| s.client.user_id());
    let elsewhere = UserDto {
        id: me,
        ..person("Ida")
    };
    says(&mut o, channel, 42, &elsewhere, "From my phone");
    let composer = o.cx.debug_bounds("composer-box").expect("drawn");
    for row in [40, 41] {
        assert!(words(&mut o, row).bottom() <= composer.top());
        let id = o.shell(|s, _, _| {
            let list = s.list_of(ComposeTarget::Channel).expect("open");
            list.row(row).expect("there").local_id
        });
        assert!(!o.shell(|s, _, _| s.has_landed(ComposeTarget::Channel, id)));
    }
}

/// The words of the empty field wait until what was written has left it.
#[gpui::test]
fn the_empty_field_says_what_its_for_after_that(cx: &mut TestAppContext) {
    let (mut o, ..) = chat(cx, 40);
    let comes = |o: &mut Opened<'_>| {
        let now = o.cx.executor().now();
        o.shell(|s, _, cx| s.composer.input.read(cx).placeholder_at(now))
    };
    o.cx.simulate_input("On my way");
    frame(o.cx);
    o.press("enter");
    o.run_jobs();
    assert_eq!(comes(&mut o), 0.0);
    rests(&mut o);
    assert_eq!(comes(&mut o), 1.0);
}

#[gpui::test]
fn the_first_of_a_channel_lands_too(cx: &mut TestAppContext) {
    let (mut o, ..) = chat(cx, 0);
    o.cx.simulate_input("Anyone here?");
    frame(o.cx);
    let from = field(&mut o);
    o.press("enter");
    assert!(o.until(|s| s.list.as_ref().is_some_and(|list| list.len() == 1)));
    says_its_sending(&mut o, ComposeTarget::Channel, 0);
    assert!((words(&mut o, 0).top() - from.top()).abs() < px(3.0));
    assert!(lands(&mut o, 0).bottom() < from.top());
}

/// From the first frame on, and once.
#[gpui::test]
fn a_screen_reader_has_it_at_once_and_once(cx: &mut TestAppContext) {
    let (mut o, ..) = chat(cx, 40);
    o.cx.simulate_input("On my way");
    frame(o.cx);
    o.press("enter");
    assert!(o.until(|s| s.list.as_ref().is_some_and(|list| list.len() == 41)));
    for nth in 0..40 {
        let tree = crate::a11y_tree::tree(o.cx);
        assert_eq!(tree.times_said("On my way"), 1, "frame {nth}");
        frame(o.cx);
    }
}
