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
/// Only the light round a field that asks an agent may breathe in them, once.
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
    let breath = u64::from(o.shell(|s, _, _| s.asks_agent().is_some()));
    for (now, before) in drawn(o).into_iter().zip(before) {
        assert!(now - before <= breath as _, "nothing is drawn at rest");
    }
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

/// You write a reply with a GIF, have the page open, and the keys are on it.
fn writes_a_reply(o: &mut Opened<'_>) {
    o.shell(|s, window, cx| {
        let row = s.list.as_mut().and_then(|l| l.row(0)).expect("a row");
        s.start_reply(ComposeTarget::Channel, &row, window, cx);
        let gif = crate::edit_gif::tests::gif("wave");
        s.put_gif_in_draft(ComposeTarget::Channel, gif, None, cx);
    });
    o.cx.run_until_parked();
    press_card(o);
    until_still(o);
    assert!(page_is_open(o));
    assert!(o.shell(|s, window, _| s.panels.page.is_focused(window)));
}

/// The chat is in sight beside the page, so what's written for it goes there. Under a page that covers
/// it the keys stay on that.
#[gpui::test]
fn a_reply_begun_beside_the_page_has_the_keys(cx: &mut TestAppContext) {
    let mut o = with_a_result(cx);
    press_card(&mut o);
    until_still(&mut o);
    let replies = |o: &mut Opened<'_>| {
        o.shell(|s, window, cx| {
            let row = s.list.as_mut().and_then(|l| l.row(0)).expect("a row");
            s.start_reply(ComposeTarget::Channel, &row, window, cx);
            s.composer.input.focus_handle(cx).is_focused(window)
        })
    };
    assert!(page_is_open(&mut o) && replies(&mut o));
    resize(&mut o, NARROW);
    while o.shell(|s, _, _| s.beside.moves()) {
        frame(o.cx);
    }
    assert!(page_is_open(&mut o) && !replies(&mut o));
}

/// Whether the reply and the GIF are still there.
fn holds(o: &mut Opened<'_>) -> (bool, bool) {
    o.shell(|s, _, _| {
        let gif = s.draft_gif(ComposeTarget::Channel).is_some();
        (s.composer.replying_to().is_some(), gif)
    })
}

#[gpui::test]
fn escape_on_the_page_closes_it_and_leaves_what_you_write_be(cx: &mut TestAppContext) {
    let mut o = with_a_result(cx);
    writes_a_reply(&mut o);
    o.press("escape");
    assert!(!page_is_open(&mut o));
    assert_eq!(holds(&mut o), (true, true));
}

#[gpui::test]
fn escape_on_the_page_leaves_the_field_with_its_agent(cx: &mut TestAppContext) {
    let mut o = with_a_result(cx);
    o.shell(|s, window, cx| {
        let me = s.client.user_id();
        s.pretend_agents(vec![crate::ai_field::made_up::agent("Atlas", me, true)], cx);
        s.turn_to_ai(true, window, cx);
    });
    press_card(&mut o);
    until_still(&mut o);
    let asks = |o: &mut Opened<'_>| o.shell(|s, _, _| s.asks_agent().is_some());
    assert!(page_is_open(&mut o) && asks(&mut o));
    o.press("escape");
    assert!(!page_is_open(&mut o));
    assert!(asks(&mut o));
}

/// Words alone aren't Escape's: it closes the page, with the keys there, in the text or on the
/// arrow, and for people as for an agent.
#[gpui::test]
fn escape_closes_the_page_and_leaves_your_words_be(cx: &mut TestAppContext) {
    let mut o = with_a_result(cx);
    let words = "Shall we show it?\nTomorrow would do";
    let written =
        |o: &mut Opened<'_>| o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
    o.shell(|s, _, cx| {
        let input = s.composer.input.clone();
        input.update(cx, |input, cx| input.set_text(words, cx));
    });
    for keys in ["page", "text", "arrow"] {
        press_card(&mut o);
        until_still(&mut o);
        assert!(page_is_open(&mut o), "{keys}");
        match keys {
            "text" => o.shell(|s, window, cx| s.focus_composer(window, cx)),
            "arrow" => o.tab_to("Send"),
            _ => {}
        }
        o.press("escape");
        until_still(&mut o);
        assert!(!page_is_open(&mut o), "{keys}");
        assert_eq!(written(&mut o), words, "{keys}");
    }
}

#[gpui::test]
fn escape_on_the_page_leaves_an_edit_be(cx: &mut TestAppContext) {
    let mut o = with_a_result(cx);
    o.shell(|s, window, cx| {
        let row = s.list.as_mut().and_then(|l| l.row(0)).expect("a row");
        s.start_edit(ComposeTarget::Channel, &row, window, cx);
    });
    o.cx.run_until_parked();
    press_card(&mut o);
    until_still(&mut o);
    let edits = |o: &mut Opened<'_>| o.shell(|s, _, _| s.editing.is_some());
    assert!(page_is_open(&mut o) && edits(&mut o));
    o.press("escape");
    assert!(!page_is_open(&mut o));
    assert!(edits(&mut o));
}

#[gpui::test]
fn escape_in_the_message_box_is_for_what_you_write_first(cx: &mut TestAppContext) {
    let mut o = with_a_result(cx);
    writes_a_reply(&mut o);
    o.shell(|s, window, cx| window.focus(&s.composer.input.focus_handle(cx), cx));
    for left in [(true, false), (false, false)] {
        o.press("escape");
        assert_eq!(holds(&mut o), left);
        assert!(page_is_open(&mut o));
    }
    o.press("escape");
    assert!(!page_is_open(&mut o));
}

#[gpui::test]
fn a_page_over_the_chat_closes_before_what_you_write_under_it(cx: &mut TestAppContext) {
    let mut o = with_a_result(cx);
    resize(&mut o, NARROW);
    until_still(&mut o);
    writes_a_reply(&mut o);
    // Wherever the keys are.
    o.shell(|s, window, cx| window.focus(&s.composer.input.focus_handle(cx), cx));
    o.shell(|s, window, cx| s.escape(window, cx));
    assert!(!page_is_open(&mut o));
    assert_eq!(holds(&mut o), (true, true));
}

/// Closes the page that's over the chat, after `more` messages came there. Whether the card's in
/// sight then.
fn closes_after(o: &mut Opened<'_>, more: i64) -> bool {
    resize(o, (NARROW.0, WIDE.1));
    until_still(o);
    press_card(o);
    until_still(o);
    assert!(o.cx.debug_bounds("open-job-tab").is_none(), "over the chat");
    let channel = o.shell(|s, _, _| s.channel.unwrap());
    for n in 3..3 + more {
        arrives(o, message(channel, n, &person("Mira"), "More and more"));
    }
    o.press("escape");
    until_still(o);
    assert!(!page_is_open(o));
    o.cx.debug_bounds("open-job-tab").is_some()
}

#[gpui::test]
fn the_keys_go_to_the_message_box_if_the_card_was_pushed_away_meanwhile(cx: &mut TestAppContext) {
    let mut o = with_a_result(cx);
    assert!(!closes_after(&mut o, 60));
    assert!(writing(&mut o), "not on {:?}", focused(&mut o));
}

#[gpui::test]
fn the_keys_go_to_the_card_if_what_came_meanwhile_left_it_in_sight(cx: &mut TestAppContext) {
    let mut o = with_a_result(cx);
    assert!(closes_after(&mut o, 1));
    let label = focused(&mut o);
    assert_eq!(label.as_deref(), Some("Open Dark theme beside the chat"));
    // Pushed away later, by itself, it doesn't put you into the message box.
    let channel = o.shell(|s, _, _| s.channel.unwrap());
    for n in 4..64 {
        arrives(
            &mut o,
            message(channel, n, &person("Mira"), "More and more"),
        );
    }
    until_still(&mut o);
    assert!(o.cx.debug_bounds("open-job-tab").is_none());
    assert!(!writing(&mut o));
}

#[gpui::test]
fn the_keys_go_to_the_message_box_if_the_cards_message_was_deleted(cx: &mut TestAppContext) {
    let mut o = with_a_result(cx);
    resize(&mut o, NARROW);
    until_still(&mut o);
    press_card(&mut o);
    until_still(&mut o);
    let (channel, id) = o.shell(|s, _, _| {
        let row = s.list.as_mut().and_then(|l| l.row(1)).expect("the answer");
        (s.channel.unwrap(), row.id.expect("sent"))
    });
    let gone = MessageDto {
        id,
        body: String::new(),
        deleted: true,
        rev: 2,
        ..message(channel, 2, &person("Forge"), "")
    };
    arrives(&mut o, gone);
    o.press("escape");
    until_still(&mut o);
    assert!(o.cx.debug_bounds("open-job-tab").is_none());
    assert!(writing(&mut o), "not on {:?}", focused(&mut o));
}

#[gpui::test]
fn without_its_tab_nothing_else_is_drawn_in_what_goes_back(cx: &mut TestAppContext) {
    let mut o = with_a_result(cx);
    press_card(&mut o);
    until_still(&mut o);
    assert!(o.cx.debug_bounds("section-Side").is_some());
    o.shell(|s, _, cx| s.panels_listed(s.channel.unwrap(), vec![], cx));
    o.cx.run_until_parked();
    assert!(!page_is_open(&mut o));
    let mut frames = 0;
    while o.shell(|s, _, _| s.beside.moves()) {
        let side = o.cx.debug_bounds("section-Side");
        assert!(
            side.is_none(),
            "the details after {frames} frames: {side:?}"
        );
        frame(o.cx);
        frames += 1;
    }
    assert!(frames > 5, "it goes back");
}
