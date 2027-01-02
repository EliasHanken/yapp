//! `:)` becomes its emoji as it's typed, with the keys.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    ClipboardItem, Entity, EntityInputHandler as _, Focusable as _, TestAppContext,
    VisualTestContext,
};
use yapp_client_core::emoji::SHORT;

use super::TextInput;
use super::tests::{colors, rich, show};

/// A message field that does it while what's returned says so.
fn field(cx: &mut TestAppContext) -> (Entity<TextInput>, &mut VisualTestContext, Rc<Cell<bool>>) {
    cx.update(crate::keys::bind_keys);
    let wanted = Rc::new(Cell::new(true));
    let asked = wanted.clone();
    let (input, cx) = show(cx, |cx| {
        TextInput::new("Message", colors(), cx)
            .multiline(5)
            .formatted(rich())
            .short_emoji(move || asked.get())
    });
    cx.update(|window, cx| window.focus(&input.focus_handle(cx), cx));
    (input, cx, wanted)
}

fn text(input: &Entity<TextInput>, cx: &VisualTestContext) -> String {
    input.read_with(cx, |i, _| i.text().to_owned())
}

/// The text once `typed` is typed in the empty field.
fn typed(input: &Entity<TextInput>, cx: &mut VisualTestContext, typed: &str) -> String {
    input.update(cx, |i, cx| i.set_text("", cx));
    cx.simulate_input(typed);
    text(input, cx)
}

/// The text as it's sent after `written` is typed in the empty field.
fn sent(input: &Entity<TextInput>, cx: &mut VisualTestContext, written: &str) -> String {
    typed(input, cx, written);
    input.update(cx, |i, cx| i.ends_word(cx));
    text(input, cx)
}

#[gpui::test]
fn each_becomes_its_emoji_after_space_and_as_its_sent(cx: &mut TestAppContext) {
    let (input, cx, _) = field(cx);
    for (short, emoji) in SHORT {
        assert_eq!(
            typed(&input, cx, &format!("hi {short}")),
            format!("hi {short}")
        );
        assert_eq!(
            typed(&input, cx, &format!("hi {short} ")),
            format!("hi {emoji} ")
        );
        assert_eq!(
            sent(&input, cx, &format!("hi {short}")),
            format!("hi {emoji}")
        );
    }
    assert_eq!(
        typed(&input, cx, "<3 :) you"),
        "❤️ 🙂 you",
        "one after the other"
    );
    input.update(cx, |i, cx| i.set_text("", cx));
    cx.simulate_input(":)");
    cx.simulate_keystrokes("shift-enter");
    assert_eq!(text(&input, cx), "🙂\n", "a line break ends the word too");
}

#[gpui::test]
fn what_only_looks_like_one_stays(cx: &mut TestAppContext) {
    let (input, cx, _) = field(cx);
    for other in [
        ":Done",
        "(see page 8)",
        "http://",
        "List<3>",
        "a:D",
        "8)",
        ":/",
        "`:)",
        "`a :)",
        "`a :)`",
    ] {
        assert_eq!(typed(&input, cx, &format!("{other} ")), format!("{other} "));
        assert_eq!(sent(&input, cx, other), other);
    }
    input.update(cx, |i, cx| i.set_text("```\n", cx));
    cx.simulate_input("x :) ");
    assert_eq!(text(&input, cx), "```\nx :) ", "in a code block");
}

#[gpui::test]
fn backspace_right_after_gives_back_what_was_typed_and_it_stays(cx: &mut TestAppContext) {
    let (input, cx, _) = field(cx);
    typed(&input, cx, "ok <3 ");
    cx.simulate_keystrokes("backspace");
    assert_eq!(text(&input, cx), "ok <3 ");
    input.read_with(cx, |i, _| assert_eq!(i.cursor(), 6));
    // Once only: from there it's an ordinary ⌫, and the word is left alone.
    cx.simulate_keystrokes("backspace");
    assert_eq!(text(&input, cx), "ok <3");
    cx.simulate_input(" ");
    assert_eq!(text(&input, cx), "ok <3 ");
    cx.simulate_keystrokes("backspace");
    input.update(cx, |i, cx| i.ends_word(cx));
    assert_eq!(text(&input, cx), "ok <3");

    // After anything else it's the emoji that goes.
    typed(&input, cx, "<3 x");
    cx.simulate_keystrokes("backspace backspace backspace");
    assert_eq!(text(&input, cx), "");
    typed(&input, cx, "<3 ");
    cx.simulate_keystrokes("left right backspace");
    assert_eq!(text(&input, cx), "❤️");
}

#[gpui::test]
fn undo_takes_back_only_the_emoji(cx: &mut TestAppContext) {
    let (input, cx, _) = field(cx);
    cx.simulate_input("ok <3 ");
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(text(&input, cx), "ok <3 ");
    cx.simulate_keystrokes("secondary-shift-z");
    assert_eq!(text(&input, cx), "ok ❤️ ");
}

#[gpui::test]
fn what_was_pasted_or_was_there_stays(cx: &mut TestAppContext) {
    let (input, cx, _) = field(cx);
    for pasted in ["a :)", ":)", ":) "] {
        input.update(cx, |i, cx| i.set_text("", cx));
        cx.write_to_clipboard(ClipboardItem::new_string(pasted.into()));
        cx.simulate_keystrokes("secondary-v");
        input.update(cx, |i, cx| i.ends_word(cx));
        assert_eq!(text(&input, cx), pasted);
        cx.simulate_input(" ");
        assert_eq!(text(&input, cx), format!("{pasted} "));
    }
    // Half of it was there.
    input.update(cx, |i, cx| i.set_text("a :", cx));
    cx.simulate_input(") ");
    assert_eq!(text(&input, cx), "a :) ");
}

#[gpui::test]
fn a_slip_on_the_way_changes_nothing(cx: &mut TestAppContext) {
    let (input, cx, _) = field(cx);
    cx.simulate_input("a <4");
    cx.simulate_keystrokes("backspace");
    cx.simulate_input("3 ");
    assert_eq!(text(&input, cx), "a ❤️ ");
}

#[gpui::test]
fn an_input_method_types_it_too_but_not_before_its_done(cx: &mut TestAppContext) {
    let (input, cx, _) = field(cx);
    cx.update(|window, cx| {
        input.update(cx, |i, cx| {
            i.replace_and_mark_text_in_range(None, ":", None, window, cx);
            i.replace_and_mark_text_in_range(None, ":)", None, window, cx);
            i.ends_word(cx);
            assert_eq!(i.text(), ":)", "still composing");
            i.replace_and_mark_text_in_range(None, ":)", None, window, cx);
            i.replace_text_in_range(None, ":)", window, cx);
            i.replace_text_in_range(None, " ", window, cx);
            assert_eq!(i.text(), "🙂 ");
        })
    });
}

#[gpui::test]
fn turned_off_or_in_another_field_nothing_changes(cx: &mut TestAppContext) {
    let (input, cx, wanted) = field(cx);
    wanted.set(false);
    assert_eq!(typed(&input, cx, ":) "), ":) ");
    assert_eq!(sent(&input, cx, ":)"), ":)");
    wanted.set(true);
    assert_eq!(
        typed(&input, cx, ":) "),
        "🙂 ",
        "at once, without a restart"
    );
    input.update(cx, |i, _| i.short = Default::default());
    assert_eq!(typed(&input, cx, ":) "), ":) ");
}
