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

impl Opened<'_> {
    fn bar(&mut self) -> Option<gpui::Bounds<Pixels>> {
        self.cx.debug_bounds("doc-bar")
    }

    /// The rows of what's selected, in the window.
    fn selected_rows(&mut self) -> std::ops::Range<Pixels> {
        let range = self.editor.read_with(self.cx, |e, _| e.selection.range());
        let start = self.point_of(range.start.paragraph, range.start.byte);
        let end = self.point_of(range.end.paragraph, range.end.byte);
        // The middle of a row is what's known: a little on both sides is in it too.
        start.y - px(8.)..end.y + px(8.)
    }
}

#[gpui::test]
fn the_bar_is_at_the_selection_and_never_on_it(cx: &mut TestAppContext) {
    let mut o = open(cx, &lines(60));
    assert!(o.bar().is_none(), "nothing is selected");
    o.select_from((5, 0), (5, 4));
    let (bar, rows) = (o.bar().expect("there"), o.selected_rows());
    assert!(bar.bottom() <= rows.start, "over it: {bar:?} {rows:?}");
    // Scrolled until it's the first row in view, there's no room over it.
    let hidden = o.editor.read_with(o.cx, |e, _| {
        let seen = e.seen.as_ref().unwrap();
        rows.start - seen.view.top()
    });
    let before = o.scroll.offset();
    o.scroll.set_offset(before - point(px(0.), hidden));
    o.settle();
    let (bar, rows) = (o.bar().expect("there"), o.selected_rows());
    assert!(bar.top() >= rows.end, "under it: {bar:?} {rows:?}");
    // All that's in view is selected: there's no place that isn't on it.
    o.press("secondary-a");
    assert!(o.bar().is_none());
    o.put_caret(5, 0);
    assert!(o.bar().is_none(), "it goes with the selection");
}

#[gpui::test]
fn a_press_in_the_bar_formats_and_keeps_the_keys_and_the_selection(cx: &mut TestAppContext) {
    let mut o = open(cx, "\n\n\nmake it big");
    o.select_from((3, 8), (3, 11));
    let bold = o.cx.debug_bounds("doc-bar: Bold").expect("there");
    o.cx.simulate_click(bold.center(), Modifiers::none());
    o.settle();
    assert_eq!(o.text(), "\n\n\nmake it **big**");
    assert_eq!(o.selected(), "big");
    let tree = crate::a11y_tree::tree(o.cx);
    assert!(tree.has("Button", "Bold") && tree.has("Toolbar", "Format"));
    o.press("secondary-shift-x");
    assert!(o.text().contains("~~"), "{}", o.text());
    o.types("small");
    assert!(o.text().contains("small") && !o.text().contains("big"));
    assert!(o.bar().is_none());
}

#[gpui::test]
fn in_a_narrow_page_the_bar_has_only_whats_for_words(cx: &mut TestAppContext) {
    let mut o = open(cx, "\n\n\nmake it big");
    o.cx.simulate_resize(size(px(200.), px(300.)));
    o.select_from((3, 0), (3, 4));
    let bar = o.bar().expect("there");
    assert!(bar.left() >= px(0.) && bar.right() <= px(200.), "{bar:?}");
    assert!(o.cx.debug_bounds("doc-bar: Link").is_some());
    assert!(o.cx.debug_bounds("doc-bar: Quote").is_none());
}

#[gpui::test]
fn the_bar_waits_until_the_mouse_is_up_and_isnt_there_in_code(cx: &mut TestAppContext) {
    let mut o = open(cx, "\n\n\nmake it big\n```\ncode\n```");
    let at = o.point_of(3, 1);
    let press = gpui::MouseDownEvent {
        button: MouseButton::Left,
        position: at,
        click_count: 2,
        ..Default::default()
    };
    o.cx.simulate_event(press);
    o.settle();
    assert_eq!(o.selected(), "make");
    assert!(o.bar().is_none(), "the button is still down");
    o.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    o.settle();
    assert!(o.bar().is_some());
    o.select_from((5, 0), (5, 4));
    assert!(o.bar().is_none());
}

fn pasted_over(cx: &mut TestAppContext, text: &str, words: &str, address: &str) -> String {
    let mut o = open(cx, text);
    let from = text.find(words).unwrap();
    o.select_from((0, from), (0, from + words.len()));
    o.cx.write_to_clipboard(ClipboardItem::new_string(address.into()));
    o.press("secondary-v");
    let now = o.text();
    o.press("secondary-z");
    assert_eq!(
        (o.text().as_str(), o.selected().as_str()),
        (text, words),
        "one step"
    );
    now
}

#[gpui::test]
fn an_address_pasted_over_words_makes_them_a_link(cx: &mut TestAppContext) {
    let mut over = |text, words, address| pasted_over(cx, text, words, address);
    let to = "https://a.example/x";
    assert_eq!(
        over("see this now", "this", to),
        format!("see [this]({to}) now")
    );
    assert_eq!(
        over("see this", "this", " mailto:a@b.example\n"),
        "see [this](mailto:a@b.example)"
    );
    assert_eq!(
        over("see this", "this", "http://a.example"),
        "see [this](http://a.example)"
    );
    // A bracket in it would end it.
    assert_eq!(
        over("see this", "this", "https://a.example/x_(y)"),
        "see [this](https://a.example/x_%28y%29)"
    );
    // The words of a link get the new address.
    assert_eq!(
        over("[this](https://old.example)", "this", to),
        format!("[this]({to})")
    );
}

#[gpui::test]
fn what_makes_no_link_is_pasted_as_words(cx: &mut TestAppContext) {
    let to = "https://a.example";
    for (text, words, pasted, then) in [
        (
            "see this",
            "this",
            "javascript:alert(1)",
            "see javascript:alert(1)",
        ),
        ("see this", "this", "file:///etc", "see file:///etc"),
        ("see this", "this", "a.example", "see a.example"),
        (
            "see this",
            "this",
            "https://a.example and more",
            "see https://a.example and more",
        ),
        // One address for another, also in a link.
        (
            "see https://old.example",
            "https://old.example",
            to,
            "see https://a.example",
        ),
        (
            "[a](https://old.example)",
            "https://old.example",
            to,
            "[a](https://a.example)",
        ),
        // Where a link can't be.
        ("a ] b", "a ] b", to, to),
        ("`code`", "code", to, "`https://a.example`"),
    ] {
        assert_eq!(
            pasted_over(cx, text, words, pasted),
            then,
            "{pasted} over {text}"
        );
    }
    let mut o = open(cx, "one\ntwo");
    o.press("secondary-a");
    o.cx.write_to_clipboard(ClipboardItem::new_string(to.into()));
    o.press("secondary-v");
    assert_eq!(o.text(), to, "over lines");
}

#[gpui::test]
fn an_address_pasted_with_nothing_selected_is_only_pasted(cx: &mut TestAppContext) {
    let to = "https://a.example";
    for (text, caret, then) in [
        ("see this", 8, "see thishttps://a.example"),
        ("see this", 6, "see thhttps://a.exampleis"),
        (
            "[this](https://old.example)",
            3,
            "[thhttps://a.exampleis](https://old.example)",
        ),
    ] {
        let mut o = open(cx, text);
        o.put_caret(0, caret);
        o.cx.write_to_clipboard(ClipboardItem::new_string(to.into()));
        o.press("secondary-v");
        assert_eq!(o.text(), then);
    }
}

#[gpui::test]
fn an_address_that_a_link_cant_hold_is_pasted_as_words(cx: &mut TestAppContext) {
    let to = "https://[::1]/x";
    let old = "[this](https://old.example)";
    assert_eq!(
        pasted_over(cx, old, "this", to),
        "[https://[::1]/x](https://old.example)"
    );
    assert_eq!(
        pasted_over(cx, "see this", "this", to),
        "see https://[::1]/x"
    );
    // It would end at the first bracket, with the words of another link in it.
    let text = "a](https://b.example) c";
    assert_eq!(
        pasted_over(cx, text, text, "https://a.example"),
        "https://a.example"
    );
}
