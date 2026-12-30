//! The message you were brought to is marked where it stands, however you came to it.

use gpui::{Bounds, Modifiers, Pixels, TestAppContext};
use yapp_domain::Role;
use yapp_protocol::http::{MessageDto, ReplyRef};

use super::SHOWN;
use crate::shell_fixture::{Opened, message, open, person, seq, workspace};

fn answering(to: &MessageDto, reply: MessageDto) -> MessageDto {
    MessageDto {
        reply_to: Some(ReplyRef {
            id: to.id,
            seq: to.seq,
            thread_seq: to.thread_seq,
        }),
        ..reply
    }
}

/// A channel with `n` messages, whose newest answers the first.
fn answered(cx: &mut TestAppContext, n: i64) -> Opened<'_> {
    let home = workspace("Home", Role::Member, &["general"]);
    let general = home.channels[0].id;
    let said = |n: i64| message(general, n, &person("Ann"), &format!("Message {n}"));
    let mut all: Vec<_> = (1..n).map(said).collect();
    all.push(answering(&all[0], said(n)));
    open(cx, vec![home], all)
}

fn press_quote(o: &mut Opened<'_>) {
    let quote = o.cx.debug_bounds("quote").expect("a quote on screen");
    o.cx.simulate_click(quote.center(), Modifiers::none());
    o.cx.run_until_parked();
}

fn marked(o: &mut Opened<'_>) -> Option<Bounds<Pixels>> {
    o.shell(|_, _, cx| cx.notify());
    o.cx.debug_bounds("found-message")
}

fn goes_by(o: &mut Opened<'_>, time: std::time::Duration) {
    o.cx.executor().advance_clock(time);
    o.cx.run_until_parked();
}

#[gpui::test]
fn pressing_a_quote_marks_the_message_it_answers(cx: &mut TestAppContext) {
    let mut o = answered(cx, 3);
    assert!(marked(&mut o).is_none());
    press_quote(&mut o);
    let marks = marked(&mut o).expect("it's marked, though it was on screen");
    let bounds = |o: &mut Opened<'_>, what| o.cx.debug_bounds(what).expect("drawn");
    assert!(marks.contains(&bounds(&mut o, "text-0").center()));
    assert!(!marks.contains(&bounds(&mut o, "text-1").center()));
    let edge = bounds(&mut o, "found-mark");
    assert_eq!(edge.left(), marks.left(), "at its left edge");
    assert_eq!(edge.size.height, marks.size.height);
}

#[gpui::test]
fn the_mark_goes_by_itself_and_comes_again(cx: &mut TestAppContext) {
    let mut o = answered(cx, 3);
    press_quote(&mut o);
    goes_by(&mut o, SHOWN / 2);
    assert!(marked(&mut o).is_some());
    // Again: from the beginning.
    press_quote(&mut o);
    goes_by(&mut o, SHOWN / 2 + SHOWN / 4);
    assert!(marked(&mut o).is_some());
    goes_by(&mut o, SHOWN / 2);
    assert!(marked(&mut o).is_none());
    press_quote(&mut o);
    assert!(marked(&mut o).is_some());
}

#[gpui::test]
fn a_message_far_up_is_marked_where_the_list_goes(cx: &mut TestAppContext) {
    let mut o = answered(cx, 120);
    assert!(o.cx.debug_bounds("text-0").is_none(), "out of sight");
    press_quote(&mut o);
    let marks = marked(&mut o).expect("marked");
    let text = o.cx.debug_bounds("text-0").expect("in sight");
    assert!(marks.contains(&text.center()));
}

#[gpui::test]
fn with_less_motion_the_mark_stands_still_and_goes(cx: &mut TestAppContext) {
    let mut o = answered(cx, 3);
    o.cx.update(|_, cx| cx.set_reduce_motion(true));
    press_quote(&mut o);
    assert!(marked(&mut o).is_some());
    let width = o.cx.debug_bounds("found-mark").expect("drawn").size.width;
    goes_by(&mut o, SHOWN / 4);
    marked(&mut o);
    let later = o.cx.debug_bounds("found-mark").expect("drawn").size.width;
    assert_eq!(width, later);
    goes_by(&mut o, SHOWN);
    assert!(marked(&mut o).is_none());
}

#[gpui::test]
fn in_a_thread_the_reply_there_is_marked(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Member, &["general"]);
    let general = home.channels[0].id;
    let root = message(general, 1, &person("Ann"), "Lunch?");
    let in_thread = |n: i64, body: &str| MessageDto {
        seq: None,
        thread_root: Some(root.id),
        thread_seq: Some(seq(n)),
        ..message(general, 1 + n, &person("Ben"), body)
    };
    let first = in_thread(1, "Where?");
    let second = answering(&first, in_thread(2, "The usual place"));
    let mut o = open(cx, vec![home], vec![root.clone(), first.clone(), second]);
    o.shell(|s, window, cx| {
        let root = s.client.message(root.id).expect("read").expect("held");
        s.open_thread(&root, window, cx);
    });
    o.cx.run_until_parked();
    press_quote(&mut o);
    assert!(marked(&mut o).is_some());
    let (found, held) = o.shell(|s, _, _| {
        let held = s.client.message(first.id).expect("read").expect("held");
        (s.found_row(), held.local_id)
    });
    assert_eq!(found, Some(held));
}
