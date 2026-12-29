//! Undo and redo in a field, with its keys.

use gpui::{
    ClipboardItem, Entity, EntityInputHandler as _, Focusable as _, TestAppContext,
    VisualTestContext,
};

use super::TextInput;
use super::tests::{colors, message_input, show};

const REDO: &str = if cfg!(target_os = "windows") {
    "ctrl-y"
} else {
    "secondary-shift-z"
};

fn text(input: &Entity<TextInput>, cx: &VisualTestContext) -> String {
    input.read_with(cx, |i, _| i.text().to_owned())
}

/// Press `keys`, and the text then.
fn after(input: &Entity<TextInput>, cx: &mut VisualTestContext, keys: &str) -> String {
    cx.simulate_keystrokes(keys);
    text(input, cx)
}

#[gpui::test]
fn typing_is_undone_and_redone_with_the_usual_keys(cx: &mut TestAppContext) {
    let (input, cx) = message_input(cx, "");
    cx.simulate_input("hello there");
    assert_eq!(after(&input, cx, "secondary-z"), "hello ");
    assert_eq!(after(&input, cx, "cmd-z"), "");
    assert_eq!(after(&input, cx, REDO), "hello ");
    assert_eq!(after(&input, cx, "secondary-shift-z"), "hello there");
    assert_eq!(input.read_with(cx, |i, _| i.cursor()), 11);
}

#[gpui::test]
fn a_field_of_one_line_undoes_too_and_a_hidden_one(cx: &mut TestAppContext) {
    cx.update(crate::keys::bind_keys);
    let (input, cx) = show(cx, |cx| TextInput::new("Password", colors(), cx).masked());
    cx.update(|window, cx| window.focus(&input.focus_handle(cx), cx));
    cx.simulate_input("abé");
    assert_eq!(after(&input, cx, "backspace"), "ab");
    assert_eq!(after(&input, cx, "secondary-z"), "abé");
    assert_eq!(after(&input, cx, "secondary-z"), "");
}

#[gpui::test]
fn undo_selects_again_what_was_typed_over(cx: &mut TestAppContext) {
    let (input, cx) = message_input(cx, "make it big");
    cx.simulate_keystrokes("shift-left shift-left shift-left");
    cx.simulate_input("small");
    assert_eq!(text(&input, cx), "make it small");
    assert_eq!(after(&input, cx, "secondary-z"), "make it big");
    input.read_with(cx, |i, _| {
        assert_eq!(i.selection(), 8..11);
        assert_eq!(i.cursor(), 8, "backwards, as it was");
    });
}

#[gpui::test]
fn deleting_leaves_the_caret_where_it_was_when_undone(cx: &mut TestAppContext) {
    let (input, cx) = message_input(cx, "abc");
    assert_eq!(after(&input, cx, "backspace backspace"), "a");
    assert_eq!(after(&input, cx, "secondary-z"), "abc");
    assert_eq!(input.read_with(cx, |i, _| i.selection()), 3..3);
    assert_eq!(after(&input, cx, "home delete"), "bc");
    assert_eq!(after(&input, cx, "secondary-z"), "abc");
    assert_eq!(input.read_with(cx, |i, _| i.selection()), 0..0);
}

#[gpui::test]
fn a_paste_a_cut_and_formatting_are_undone_one_by_one(cx: &mut TestAppContext) {
    let (input, cx) = message_input(cx, "");
    cx.simulate_input("so ");
    cx.write_to_clipboard(ClipboardItem::new_string("one\r\ntwo".into()));
    cx.simulate_keystrokes("secondary-v");
    cx.simulate_input("!");
    cx.simulate_keystrokes("shift-left secondary-x");
    assert_eq!(text(&input, cx), "so one\ntwo");
    cx.simulate_keystrokes("shift-left shift-left shift-left secondary-b");
    assert_eq!(text(&input, cx), "so one\n**two**");
    assert_eq!(after(&input, cx, "secondary-z"), "so one\ntwo");
    assert_eq!(input.read_with(cx, |i, _| i.selection()), 7..10);
    assert_eq!(after(&input, cx, "secondary-z"), "so one\ntwo!");
    assert_eq!(after(&input, cx, "secondary-z"), "so one\ntwo");
    assert_eq!(after(&input, cx, "secondary-z"), "so ");
    assert_eq!(after(&input, cx, "secondary-z"), "");
}

#[gpui::test]
fn an_input_methods_phrase_is_one_step_and_undo_waits_for_it(cx: &mut TestAppContext) {
    let (input, cx) = message_input(cx, "");
    cx.simulate_input("a ");
    input.update_in(cx, |i, window, cx| {
        i.replace_and_mark_text_in_range(None, "k", Some(1..1), window, cx);
        i.replace_and_mark_text_in_range(None, "か", Some(1..1), window, cx);
    });
    assert_eq!(after(&input, cx, "secondary-z"), "a か", "still composing");
    input.update_in(cx, |i, window, cx| {
        i.replace_text_in_range(None, "漢字", window, cx)
    });
    assert_eq!(text(&input, cx), "a 漢字");
    assert_eq!(after(&input, cx, "secondary-z"), "a ");
    assert_eq!(after(&input, cx, "secondary-shift-z"), "a 漢字");
}

#[gpui::test]
fn a_phrase_kept_as_it_was_shown_can_be_undone(cx: &mut TestAppContext) {
    let (input, cx) = message_input(cx, "");
    input.update_in(cx, |i, window, cx| {
        i.replace_and_mark_text_in_range(None, "ni", None, window, cx);
        i.replace_and_mark_text_in_range(None, "nihao", None, window, cx);
        i.unmark_text(window, cx);
    });
    assert_eq!(text(&input, cx), "nihao");
    assert_eq!(after(&input, cx, "secondary-z"), "");
}

#[gpui::test]
fn another_text_in_the_field_has_nothing_to_undo(cx: &mut TestAppContext) {
    let (input, cx) = message_input(cx, "");
    cx.simulate_input("for Ada");
    // As when another channel's draft comes into the composer.
    input.update(cx, |i, cx| i.set_text("for Jonas", cx));
    assert_eq!(after(&input, cx, "secondary-z"), "for Jonas");
    cx.simulate_input("!");
    // As when a message is sent.
    input.update_in(cx, |i, window, cx| i.clear(window, cx));
    assert_eq!(after(&input, cx, "secondary-z"), "");
}

/// So ⌘Z still takes back what a toast offers to, once there's nothing typed.
#[gpui::test]
fn with_nothing_to_undo_the_key_is_the_windows(cx: &mut TestAppContext) {
    let (input, cx) = message_input(cx, "kept");
    let context = |cx: &mut VisualTestContext| {
        input.read_with(cx, |i, _| {
            let context = i.key_context();
            (context.contains("can_undo"), context.contains("can_redo"))
        })
    };
    assert_eq!(context(cx), (false, false));
    cx.simulate_input("!");
    assert_eq!(context(cx), (true, false));
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(context(cx), (false, true));
}
