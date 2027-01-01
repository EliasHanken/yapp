//! The page of a job beside the chat: it grows from its button there and goes back into it.

use gpui::{Bounds, Modifiers, Pixels, px};
use yapp_protocol::http::{MessageDto, ReplyRef};

use super::jobs::{arrives, job};
use super::*;
use crate::beside_chat::tests::SEEN;
use crate::motion::frames::frame;

/// #games with what an agent made, said in the chat.
fn with_a_result<'a>(cx: &'a mut TestAppContext) -> Opened<'a> {
    let (mut o, channel) = games(cx, &[]);
    let order = message(channel, 1, &person("Mira"), "@forge add a dark theme");
    let tab = job(order.id, order.author.id);
    let done = MessageDto {
        reply_to: Some(ReplyRef {
            id: order.id,
            seq: order.seq,
            thread_seq: None,
        }),
        ..message(channel, 2, &tab.bot, "Done. It's on the tab **Dark theme**")
    };
    for said in [order, done] {
        arrives(&mut o, said);
    }
    o.shell(|s, _, cx| {
        s.panels_listed(channel, vec![tab], cx);
        s.left_at.details_open = false;
        cx.notify();
    });
    resize(&mut o, WIDE);
    until_still(&mut o);
    o
}

/// Draws until nothing is on its way, and says how many frames that were. Then nothing is drawn:
/// the shell asks for frames at rest too, to know how long they take, but draws nothing for them.
fn until_still(o: &mut Opened<'_>) -> usize {
    let moves = |o: &mut Opened<'_>| o.shell(|s, _, _| s.beside.moves());
    let drawn = |o: &mut Opened<'_>| {
        o.shell(|s, _, cx| {
            let parts = [&s.sections.side, &s.sections.messages];
            parts.map(|part| part.read(cx).drawn)
        })
    };
    let mut frames = 0;
    while moves(o) {
        frame(o.cx);
        frames += 1;
        assert!(frames < 300, "it never comes to rest");
    }
    frame(o.cx);
    let before = drawn(o);
    (0..5).for_each(|_| _ = frame(o.cx));
    assert_eq!(drawn(o), before, "nothing is drawn at rest");
    frames
}

fn card(o: &mut Opened<'_>) -> Bounds<Pixels> {
    o.cx.debug_bounds("open-job-tab").expect("the card")
}

fn press_card(o: &mut Opened<'_>) {
    let card = card(o);
    o.cx.simulate_click(card.center(), Modifiers::default());
}

fn page_is_open(o: &mut Opened<'_>) -> bool {
    o.shell(|s, _, _| s.panel_beside_the_chat().is_some())
}

/// What a screen reader has that's called so.
fn heard(o: &mut Opened<'_>, label: &str) -> usize {
    let tree = a11y_tree::tree(o.cx);
    let named = tree.with_role("Button").into_iter();
    named.filter(|b| b.label.as_deref() == Some(label)).count()
}

fn is_over(a: Bounds<Pixels>, b: Bounds<Pixels>) -> bool {
    (a.origin.x - b.origin.x).abs() < px(5.0)
        && (a.origin.y - b.origin.y).abs() < px(5.0)
        && (a.size.width - b.size.width).abs() < px(5.0)
}

#[gpui::test]
fn it_grows_from_its_card_and_goes_back_into_it(cx: &mut TestAppContext) {
    let mut o = with_a_result(cx);
    let lay = card(&mut o);
    SEEN.set(None);
    press_card(&mut o);
    let first = SEEN.get().expect("it's on its way");
    // With the keys on the page the message box is lower, and the chat with it.
    let lies = card(&mut o);
    assert!(is_over(first, lies), "{first:?} isn't at {lies:?}");
    assert!(page_is_open(&mut o));

    let mut widths = vec![first.size.width];
    while o.shell(|s, _, _| s.beside.moves()) {
        frame(o.cx);
        widths.extend(SEEN.get().map(|at| at.size.width));
    }
    assert!(widths.len() > 10, "{widths:?}");
    let widest = *widths.last().unwrap();
    assert!(widest > px(400.0), "{widths:?}");
    assert_eq!(until_still(&mut o), 0);
    assert_eq!(
        card(&mut o).size.height,
        lay.size.height,
        "its place is kept"
    );

    press_card(&mut o);
    assert!(!page_is_open(&mut o), "its card closes it too");
    assert!(until_still(&mut o) > 5);
    let last = SEEN.get().unwrap();
    assert!(is_over(last, card(&mut o)), "{last:?}");
    assert_eq!(card(&mut o).size, lay.size);
}

#[gpui::test]
fn by_keyboard_the_page_has_the_keys_and_gives_them_back(cx: &mut TestAppContext) {
    let mut o = with_a_result(cx);
    o.tab_to("Open Dark theme beside the chat");
    o.press("enter");
    assert!(page_is_open(&mut o));
    until_still(&mut o);
    assert_ne!(focused(&mut o).as_deref(), Some("Close Dark theme"));
    o.press("escape");
    assert!(!page_is_open(&mut o));
    until_still(&mut o);
    assert_eq!(
        focused(&mut o).as_deref(),
        Some("Open Dark theme beside the chat")
    );
}

#[gpui::test]
fn a_screen_reader_hears_one_page_also_on_the_way(cx: &mut TestAppContext) {
    let mut o = with_a_result(cx);
    press_card(&mut o);
    for _ in 0..6 {
        assert_eq!(heard(&mut o, "Back to the chat"), 1);
        assert_eq!(heard(&mut o, "Close Dark theme"), 1);
        assert_eq!(heard(&mut o, "Open Dark theme beside the chat"), 0);
        frame(o.cx);
    }
    o.press("escape");
    for _ in 0..6 {
        assert_eq!(heard(&mut o, "Back to the chat"), 0, "it's closed");
        assert_eq!(heard(&mut o, "Open Dark theme beside the chat"), 1);
        frame(o.cx);
    }
}

#[gpui::test]
fn with_less_motion_its_simply_there(cx: &mut TestAppContext) {
    let mut o = with_a_result(cx);
    o.cx.update(|_, cx| cx.set_reduce_motion(true));
    press_card(&mut o);
    assert!(page_is_open(&mut o));
    assert_eq!(until_still(&mut o), 0);
    o.press("escape");
    assert_eq!(until_still(&mut o), 0);
}

#[gpui::test]
fn in_a_narrow_window_it_has_the_chats_place(cx: &mut TestAppContext) {
    let mut o = with_a_result(cx);
    resize(&mut o, NARROW);
    until_still(&mut o);
    SEEN.set(None);
    press_card(&mut o);
    let first = SEEN.get().expect("it's on its way");
    assert!(is_over(first, card(&mut o)));
    until_still(&mut o);
    assert!(o.cx.debug_bounds("open-job-tab").is_none(), "over the chat");
    o.press("escape");
    until_still(&mut o);
    assert!(is_over(SEEN.get().unwrap(), card(&mut o)));
}
