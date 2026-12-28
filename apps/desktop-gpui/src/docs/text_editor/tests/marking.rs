//! Formatting in the editor: one step to undo, one edit to the others, and nobody's cursor or
//! comment moved.

use super::*;
use crate::docs::marks::Markup;

impl Opened<'_> {
    fn mark(&mut self, what: Markup) {
        self.editor.update(self.cx, |e, cx| e.mark(what, cx));
        self.settle();
    }

    fn select_from(&mut self, from: (usize, usize), to: (usize, usize)) {
        self.editor.update(self.cx, |e, cx| {
            e.select(Place::new(from.0, from.1), false, cx);
            e.select(Place::new(to.0, to.1), true, cx);
        });
        self.settle();
    }

    fn right(&mut self, paragraph: usize, byte: usize) {
        let at = self.point_of(paragraph, byte);
        self.editor.update_in(self.cx, |e, window, cx| {
            e.pressed_right(at, window, cx).expect("on the text");
        });
        self.settle();
    }
}

#[gpui::test]
fn several_lines_are_formatted_in_one_step_and_nobody_moves(cx: &mut TestAppContext) {
    let was = "one two\n\n- three";
    let mut o = open(cx, was);
    let mira = Other {
        id: 1,
        name: "Mira".into(),
        color: gpui::red(),
        fill: gpui::red(),
        anchor: 12,
        cursor: 14,
    };
    let noted = Noted {
        id: DocCommentId::new(),
        words: 4..7,
        is_chosen: false,
    };
    o.editor.update(o.cx, |e, cx| {
        e.set_others(vec![mira], cx);
        e.set_noted(vec![noted], cx);
    });
    o.select_from((0, 0), (2, 7));
    o.mark(Markup::Bold);
    assert_eq!(o.text(), "**one two**\n\n- **three**");
    let edits = o.edits.borrow().clone();
    assert_eq!(edits.len(), 1, "one edit");
    assert_eq!(edits[0].apply(was).unwrap(), o.text());
    let (theirs, words) = o.editor.read_with(o.cx, |e, _| {
        let mira = &e.others[0];
        (mira.anchor..mira.cursor, e.noted()[0].words.clone())
    });
    let text = o.text();
    let at = |range: std::ops::Range<usize>| text.chars().skip(range.start).take(range.len());
    assert_eq!(
        at(theirs).collect::<String>(),
        "hr",
        "still on the same letters"
    );
    assert_eq!(at(words).collect::<String>(), "two");
    o.press("secondary-z");
    assert_eq!(o.text(), was, "one step");
    assert_eq!(o.selected(), was);
    o.press("secondary-shift-z");
    assert_eq!(o.text(), "**one two**\n\n- **three**");
    o.mark(Markup::Bold);
    assert_eq!(o.text(), was, "it's a switch");
}

#[gpui::test]
fn undoing_a_format_leaves_what_others_wrote_since(cx: &mut TestAppContext) {
    let mut o = open(cx, "one\ntwo");
    o.select_from((0, 0), (1, 3));
    o.mark(Markup::Bullets);
    assert_eq!(o.text(), "- one\n- two");
    assert!(o.theirs(&DocEdit::replacing(3, 0, "👍")));
    o.press("secondary-z");
    assert_eq!(o.text(), "o👍ne\ntwo");
}

#[gpui::test]
fn nothing_is_formatted_while_a_letter_is_composed(cx: &mut TestAppContext) {
    let mut o = open(cx, "one ");
    o.put_caret(0, 4);
    o.editor.update_in(o.cx, |e, window, cx| {
        e.replace_and_mark_text_in_range(None, "か", None, window, cx);
    });
    o.mark(Markup::Heading(1));
    assert_eq!(o.text(), "one か");
}

#[gpui::test]
fn whoever_keeps_the_text_can_refuse_a_format(cx: &mut TestAppContext) {
    let mut o = open(cx, "one");
    o.editor.update(o.cx, |e, _| e.kept_by(Rc::new(|_| false)));
    o.select_from((0, 0), (0, 3));
    o.mark(Markup::Bold);
    assert_eq!((o.text(), o.selected()), ("one".into(), "one".into()));
    o.press("secondary-z");
    assert_eq!(o.text(), "one");
}

#[gpui::test]
fn more_lines_than_one_edit_has_places_for_are_formatted_too(cx: &mut TestAppContext) {
    let mut o = open(cx, &lines(2_500));
    o.press("secondary-a");
    o.mark(Markup::Quote);
    let text = o.text();
    assert!(text.lines().all(|line| line.starts_with("> line")));
    o.press("secondary-z");
    assert_eq!(o.text(), lines(2_500));
}

#[gpui::test]
fn the_right_button_keeps_whats_selected_and_else_moves_the_caret(cx: &mut TestAppContext) {
    let mut o = open(cx, "one two\nthree");
    o.select_from((0, 0), (0, 3));
    o.right(0, 1);
    assert_eq!(o.selected(), "one");
    o.right(1, 2);
    assert_eq!((o.selected().as_str(), o.caret()), ("", (1, 2)));
}
