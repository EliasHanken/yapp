//! The page editor in a window: its keys, the mouse, input methods, what others write, and
//! what it draws of a long page.
#![allow(clippy::unwrap_used)]

mod marking;

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AppContext as _, ClipboardItem, Entity, EntityInputHandler as _, InteractiveElement as _,
    Modifiers, MouseButton, MouseDownEvent, StatefulInteractiveElement as _, TestAppContext,
    VisualTestContext, point, size,
};

use yapp_domain::DocCommentId;

use super::text::Height;
use super::*;
use crate::mention_pills::{Named, PillColors};
use crate::ui::in_view::follow;

/// A page that scrolls, with something over the text, as in Docs.
struct Page {
    editor: Entity<TextEditor>,
    scroll: ScrollHandle,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .on_children_prepainted(follow(&self.scroll))
            .child(
                div()
                    .id("scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(div().h(px(60.)))
                    .child(self.editor.clone()),
            )
    }
}

struct Opened<'a> {
    editor: Entity<TextEditor>,
    scroll: ScrollHandle,
    /// What came out of it.
    edits: Rc<RefCell<Vec<DocEdit>>>,
    cx: &'a mut VisualTestContext,
}

/// An editor for `text` with the keys in it, in a window 400 wide and 300 high.
fn open<'a>(cx: &'a mut TestAppContext, text: &str) -> Opened<'a> {
    cx.update(crate::keys::bind_keys);
    let scroll = ScrollHandle::new();
    let (inner, text) = (scroll.clone(), text.to_owned());
    let (page, cx) = cx.add_window_view(move |_, cx| Page {
        editor: cx.new(|cx| {
            let theme = Theme::load(true);
            TextEditor::new(&text, "Text", "Write it here", inner.clone(), theme, cx)
        }),
        scroll: inner,
    });
    cx.simulate_resize(size(px(400.), px(300.)));
    let editor = page.read_with(cx, |p, _| p.editor.clone());
    let edits = Rc::new(RefCell::new(Vec::new()));
    let heard = edits.clone();
    cx.update(|window, cx| {
        window.focus(&editor.focus_handle(cx), cx);
        cx.subscribe(&editor, move |_, edited: &Edited, _| {
            heard.borrow_mut().push(edited.0.clone())
        })
        .detach();
    });
    let mut opened = Opened {
        editor,
        scroll,
        edits,
        cx,
    };
    // The caret is at the end, as in every field. Here it begins at the start.
    opened.put_caret(0, 0);
    opened
}

impl Opened<'_> {
    /// Frames until nothing moves any more.
    fn settle(&mut self) {
        for _ in 0..3 {
            self.cx.run_until_parked();
            self.cx.update(|window, _| window.refresh());
        }
        self.cx.run_until_parked();
    }

    fn text(&self) -> String {
        self.editor.read_with(self.cx, |e, _| e.text())
    }

    fn press(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        self.settle();
    }

    fn types(&mut self, words: &str) {
        self.cx.simulate_input(words);
        self.settle();
    }

    fn selected(&self) -> String {
        (self.editor).read_with(self.cx, |e, _| e.text.slice(e.selection.range()))
    }

    /// The caret's paragraph and byte.
    fn caret(&self) -> (usize, usize) {
        let caret = self.editor.read_with(self.cx, |e, _| e.selection.caret);
        (caret.paragraph, caret.byte)
    }

    fn put_caret(&mut self, paragraph: usize, byte: usize) {
        self.editor.update(self.cx, |e, cx| {
            e.select(Place::new(paragraph, byte), false, cx)
        });
        self.settle();
    }

    fn theirs(&mut self, edit: &DocEdit) -> bool {
        let went = self
            .editor
            .update(self.cx, |e, cx| e.apply_theirs(edit, cx));
        self.settle();
        went
    }

    /// Where the top of `paragraph` is on screen.
    fn on_screen(&self, paragraph: usize) -> f32 {
        self.editor.read_with(self.cx, |e, _| {
            (e.seen.as_ref().unwrap().bounds.top() + e.top(paragraph)).into()
        })
    }

    fn measured(&self) -> usize {
        self.editor.read_with(self.cx, |e, _| {
            let all = e.text.paragraphs().iter();
            all.filter(|p| matches!(p.height, Height::Measured(_)))
                .count()
        })
    }

    /// Where a place is in the window: the middle of the row, at the place's left.
    fn point_of(&mut self, paragraph: usize, byte: usize) -> gpui::Point<Pixels> {
        self.editor.update_in(self.cx, |e, window, _| {
            let shaped = e.shape(paragraph, window).unwrap();
            let at = shaped.caret(byte, false);
            let origin = e.seen.as_ref().unwrap().bounds.origin;
            origin + point(at.x + px(1.), e.top(paragraph) + at.y + shaped.row / 2.)
        })
    }

    fn mouse(&mut self, paragraph: usize, byte: usize, clicks: usize, shift: bool) {
        let position = self.point_of(paragraph, byte);
        self.cx.simulate_event(MouseDownEvent {
            position,
            modifiers: Modifiers {
                shift,
                ..Default::default()
            },
            button: MouseButton::Left,
            click_count: clicks,
            first_mouse: false,
        });
    }

    fn mouse_up(&mut self) {
        self.cx
            .simulate_mouse_up(point(px(0.), px(0.)), MouseButton::Left, Modifiers::none());
        self.settle();
    }
}

fn lines(n: usize) -> String {
    let lines: Vec<String> = (0..n).map(|i| format!("line {i}")).collect();
    lines.join("\n")
}

#[gpui::test]
fn writing_deleting_and_undoing_with_the_keys(cx: &mut TestAppContext) {
    let mut o = open(cx, "");
    o.types("Räume und");
    o.press("enter");
    o.types("- one two");
    assert_eq!(o.text(), "Räume und\n- one two");
    o.press("ctrl-backspace");
    if !cfg!(target_os = "macos") {
        assert_eq!(o.text(), "Räume und\n- one ");
        o.press("secondary-z");
    }
    assert_eq!(o.text(), "Räume und\n- one two");
    o.press("secondary-z");
    assert_eq!(o.text(), "Räume und\n- one ");
    o.press("secondary-shift-z backspace backspace backspace backspace");
    assert_eq!(o.text(), "Räume und\n- one");
    o.press("secondary-z secondary-z secondary-z secondary-z secondary-z secondary-z");
    assert_eq!(o.text(), "", "all of it");
    o.press("secondary-shift-z");
    assert_eq!(o.text(), "Räume ");
}

#[gpui::test]
fn enter_in_a_point_takes_the_rest_of_its_line_along(cx: &mut TestAppContext) {
    let mut o = open(cx, "- Grüße 日本 Räume\n- eggs");
    o.put_caret(0, "- Grüße 日本 ".len());
    o.press("enter");
    assert_eq!(o.text(), "- Grüße 日本 \n- Räume\n- eggs");
    assert_eq!(o.caret(), (1, 2));
    o.press("shift-end enter");
    assert_eq!(o.text(), "- Grüße 日本 \n- \n- \n- eggs");
}

/// The next line has a mark of its own.
#[gpui::test]
fn enter_over_more_than_one_line_is_a_line_break(cx: &mut TestAppContext) {
    let mut o = open(cx, "- milk\n- eggs");
    o.put_caret(0, 6);
    o.press("shift-right");
    assert_eq!(o.selected(), "\n");
    o.press("enter");
    assert_eq!(o.text(), "- milk\n- eggs");
}

#[gpui::test]
fn enter_goes_on_with_a_list_until_a_point_stays_empty(cx: &mut TestAppContext) {
    let mut o = open(cx, "");
    o.types("- [x] milk");
    o.press("enter");
    o.types("eggs");
    assert_eq!(o.text(), "- [x] milk\n- [ ] eggs");
    o.press("enter enter");
    assert_eq!(o.text(), "- [x] milk\n- [ ] eggs\n");
    assert_eq!(o.caret(), (2, 0));
    o.press("secondary-z");
    assert_eq!(o.text(), "- [x] milk\n- [ ] eggs\n- [ ] ", "one step back");
    o.press("secondary-z shift-enter");
    assert_eq!(o.text(), "- [x] milk\n- [ ] eggs\n", "just a new line");
    // In code it's code.
    o.types("```");
    o.press("enter");
    o.types("- a");
    o.press("enter");
    assert!(o.text().ends_with("```\n- a\n"), "{}", o.text());
}

#[gpui::test]
fn every_change_comes_out_as_an_edit_of_the_text_before(cx: &mut TestAppContext) {
    let before = "# Räume\n\n- 👍🏽 one\n- two";
    let mut o = open(cx, before);
    o.press("down down end backspace");
    o.types("x");
    o.press("enter shift-up secondary-b delete secondary-z secondary-z secondary-a");
    o.types("new");
    o.press("secondary-z secondary-shift-z enter");
    let mut text = before.to_owned();
    for edit in o.edits.borrow().iter() {
        text = edit.apply(&text).unwrap();
    }
    assert_eq!(text, o.text());
    assert_eq!(text, "new\n");
}

#[gpui::test]
fn copying_cutting_and_pasting_several_lines(cx: &mut TestAppContext) {
    let mut o = open(cx, "one\ntwo\nthree");
    o.press("shift-down secondary-x");
    assert_eq!(o.text(), "two\nthree");
    let copied = o.cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some("one\n"));
    o.cx.write_to_clipboard(ClipboardItem::new_string("a\r\nb".into()));
    o.press("secondary-v");
    assert_eq!(o.text(), "a\nbtwo\nthree");
    assert_eq!(o.caret(), (1, 1));
    o.press("secondary-z secondary-z");
    assert_eq!(o.text(), "one\ntwo\nthree");
    assert_eq!(o.selected(), "one\n");
}

#[gpui::test]
fn up_and_down_go_along_the_same_column_over_shorter_rows(cx: &mut TestAppContext) {
    let mut o = open(cx, "a longer line\nab\n\nanother long one");
    o.put_caret(0, 8);
    o.press("down");
    assert_eq!(o.caret(), (1, 2));
    o.press("down");
    assert_eq!(o.caret(), (2, 0));
    o.press("down");
    assert_eq!(o.caret(), (3, 8));
    o.press("down");
    assert_eq!(o.caret(), (3, 16), "past the last row is the end");
    o.press("up up up up up");
    assert_eq!(o.caret(), (0, 0));
}

#[gpui::test]
fn home_and_end_stay_on_the_row_of_a_line_that_wraps(cx: &mut TestAppContext) {
    let mut o = open(cx, &"word ".repeat(40));
    let rows = o
        .editor
        .update_in(o.cx, |e, window, _| e.shape(0, window).unwrap().rows);
    assert!(rows.len() > 2, "{rows:?}");
    o.press("down end");
    assert_eq!(o.caret(), (0, rows[2]), "the end of the second row");
    o.press("end");
    assert_eq!(o.caret(), (0, rows[2]), "still that row");
    o.press("home");
    assert_eq!(o.caret(), (0, rows[1]));
    o.press("home");
    assert_eq!(o.caret(), (0, rows[1]));
    o.press("shift-end");
    assert_eq!(o.selected().len(), rows[2] - rows[1]);
    o.press("right down");
    assert!(o.caret().1 > rows[2], "on from the start of the third");
}

#[gpui::test]
fn only_what_is_in_view_is_shaped(cx: &mut TestAppContext) {
    let mut o = open(cx, &lines(2_000));
    let shown = o.measured();
    assert!((5..40).contains(&shown), "{shown}");
    let whole = o.editor.read_with(o.cx, |e, _| e.top(usize::MAX));
    let row = o
        .editor
        .read_with(o.cx, |e, _| e.look.as_ref().unwrap().metrics.line_height);
    assert_eq!(whole, row * 2_000.);
    o.types("x");
    assert_eq!(o.measured(), shown, "and typing shapes no others");
}

#[gpui::test]
fn the_page_goes_with_the_caret(cx: &mut TestAppContext) {
    let mut o = open(cx, &lines(500));
    let in_view = |o: &Opened, paragraph: usize| {
        let at = o.on_screen(paragraph);
        assert!((0.0..290.0).contains(&at), "{paragraph} is at {at}");
    };
    let (end, start) = match cfg!(target_os = "macos") {
        true => ("cmd-down", "cmd-up"),
        false => ("ctrl-end", "ctrl-home"),
    };
    o.press(end);
    assert_eq!(o.caret().0, 499);
    in_view(&o, 499);
    o.press("pageup");
    let up = o.caret().0;
    assert!((480..497).contains(&up), "{up}");
    in_view(&o, up);
    o.press("pagedown");
    assert_eq!(o.caret().0, 499);
    o.press(start);
    in_view(&o, 0);
    o.press("shift-pagedown shift-pagedown");
    in_view(&o, o.caret().0);
    assert!(o.selected().starts_with("line 0\n"));
    // The wheel leaves it, and writing comes back to it.
    o.scroll.set_offset(point(px(0.), px(-3_000.)));
    o.settle();
    assert!(o.on_screen(o.caret().0) < 0.0);
    o.types("x");
    in_view(&o, o.caret().0);
}

#[gpui::test]
fn whats_read_stays_where_it_is_while_others_write_over_it(cx: &mut TestAppContext) {
    let mut o = open(cx, &lines(500));
    o.scroll.set_offset(point(px(0.), px(-4_000.)));
    o.settle();
    let first = o
        .editor
        .read_with(o.cx, |e, _| e.seen.as_ref().unwrap().first);
    assert!(first > 50);
    let was = o.on_screen(first);
    // Three lines come at the start, one of them long, and then a hundred go.
    let long = format!("a\n{}\nb\n", "long ".repeat(60));
    assert!(o.theirs(&DocEdit::replacing(0, 0, long)));
    assert_eq!(o.on_screen(first + 3), was);
    let text = o.text();
    let hundred = text.match_indices('\n').nth(99).unwrap().0;
    let gone = text[..hundred + 1].chars().count();
    assert!(o.theirs(&DocEdit::replacing(0, gone, "")));
    assert_eq!(o.on_screen(first + 3 - 100), was);
    // Right over the first line in view.
    let first = first - 97;
    let at = o.editor.read_with(o.cx, |e, _| {
        e.text.count(Count::Chars, Place::new(first, 0))
    });
    assert!(o.theirs(&DocEdit::replacing(at, 0, "new\n")));
    assert_eq!(o.on_screen(first + 1), was);
}

#[gpui::test]
fn a_selection_stays_on_its_words_and_undo_takes_back_only_ones_own(cx: &mut TestAppContext) {
    let mut o = open(cx, "one two three");
    o.put_caret(0, 4);
    o.press("shift-right shift-right shift-right");
    assert_eq!(o.selected(), "two");
    let came = o.edits.borrow().len();
    assert!(o.theirs(&DocEdit::replacing(0, 3, "1\n👍🏽")));
    assert_eq!(o.selected(), "two");
    assert_eq!(o.edits.borrow().len(), came, "theirs isn't sent back");
    o.types("2");
    assert!(o.theirs(&DocEdit::replacing(0, 0, "And ")));
    assert_eq!(o.text(), "And 1\n👍🏽 2 three");
    o.press("secondary-z");
    assert_eq!(o.text(), "And 1\n👍🏽 two three");
    assert_eq!(o.selected(), "two");
    o.press("secondary-z");
    assert_eq!(o.text(), "And 1\n👍🏽 two three", "theirs stays");
    assert!(
        !o.theirs(&DocEdit::replacing(9_999, 0, "x")),
        "past the end"
    );
}

#[gpui::test]
fn others_cursors_are_drawn_and_move_with_the_text(cx: &mut TestAppContext) {
    let mut o = open(cx, "one two");
    let other = |id, anchor, cursor| Other {
        id,
        name: "Mira".into(),
        color: gpui::red(),
        fill: gpui::red(),
        anchor,
        cursor,
    };
    o.editor.update(o.cx, |e, cx| {
        e.set_others(vec![other(1, 4, 7), other(2, 7, 7)], cx)
    });
    o.types("a ");
    let now = o.editor.read_with(o.cx, |e, _| e.others.clone());
    assert_eq!(now, [other(1, 6, 9), other(2, 9, 9)]);
    let editor = o.editor.clone();
    let (boxes, carets) = o.cx.update(|window, cx| {
        editor.update(cx, |e, _| {
            let shaped = e.shape(0, window).unwrap();
            let shaped = vec![(0, px(0.), shaped)];
            let frame = e.frame(shaped, Default::default(), px(400.), None, window);
            frame.counts()
        })
    });
    assert_eq!((boxes, carets), (1, 2));
}

fn someone(id: u32, name: &str, at: usize) -> Other {
    Other {
        id,
        name: name.to_owned().into(),
        color: gpui::red(),
        fill: gpui::red(),
        anchor: at,
        cursor: at,
    }
}

impl Opened<'_> {
    /// The names at cursors in the first paragraph of a text 400 wide, and where they stand.
    fn names(&mut self) -> Vec<(String, gpui::Bounds<gpui::Pixels>)> {
        self.names_with(None)
    }

    /// The same with your caret there.
    fn names_with(
        &mut self,
        yours: Option<gpui::Bounds<gpui::Pixels>>,
    ) -> Vec<(String, gpui::Bounds<gpui::Pixels>)> {
        let editor = self.editor.clone();
        self.cx.update(|window, cx| {
            editor.update(cx, |e, _| {
                let shaped = vec![(0, px(0.), e.shape(0, window).unwrap())];
                let frame = e.frame(shaped, Default::default(), px(400.), yours, window);
                frame.names()
            })
        })
    }

    fn others(&mut self, others: Vec<Other>) {
        self.editor
            .update(self.cx, |e, cx| e.set_others(others, cx));
        self.cx.run_until_parked();
    }
}

#[gpui::test]
fn someones_name_is_at_their_cursor_for_a_while_after_they_move(cx: &mut TestAppContext) {
    let mut o = open(cx, "one two");
    let names = |o: &mut Opened<'_>| -> Vec<String> {
        o.names().into_iter().map(|(name, _)| name).collect()
    };
    o.others(vec![someone(1, "Mira", 7), someone(2, "Jonas", 2)]);
    assert_eq!(names(&mut o), ["Mira", "Jonas"]);
    o.cx.executor().advance_clock(NAMED_FOR);
    o.cx.run_until_parked();
    assert!(names(&mut o).is_empty());
    // You write before both: they didn't move.
    o.types("a ");
    o.others(vec![someone(1, "Mira", 9), someone(2, "Jonas", 4)]);
    assert!(names(&mut o).is_empty());
    o.others(vec![someone(1, "Mira", 8), someone(2, "Jonas", 4)]);
    assert_eq!(names(&mut o), ["Mira"]);
    o.editor.update(o.cx, |e, _| e.pointed = Some(2));
    assert_eq!(names(&mut o), ["Mira", "Jonas"], "the pointer is on it");
}

#[gpui::test]
fn names_at_cursors_stay_inside_the_text_and_off_each_other(cx: &mut TestAppContext) {
    let long = "word ".repeat(200);
    let mut o = open(cx, &long);
    let wide = "Someone with a name that goes on and on";
    let all = (0..40).map(|n| someone(n, wide, 60 + n as usize)).collect();
    o.others(all);
    let names = o.names();
    assert_eq!(names.len(), 40);
    assert!(names[0].0.ends_with('…') && names[0].0.chars().count() <= 25);
    for (ix, (_, at)) in names.iter().enumerate() {
        assert!(at.left() >= px(0.) && at.right() <= px(400.), "{at:?}");
        let others = &names[..ix];
        assert!(
            !others.iter().any(|(_, other)| other.intersects(at)),
            "{at:?}"
        );
    }
}

#[gpui::test]
fn a_name_isnt_over_the_row_you_write_in(cx: &mut TestAppContext) {
    let mut o = open(cx, &"word ".repeat(200));
    o.others(vec![someone(1, "Mira", 100)]);
    let caret = |o: &mut Opened<'_>, at: usize| {
        let editor = o.editor.clone();
        o.cx.update(|window, cx| {
            editor.update(cx, |e, _| {
                let shaped = e.shape(0, window).unwrap();
                gpui::Bounds::new(shaped.caret(at, false), size(px(2.), shaped.row))
            })
        })
    };
    let theirs = caret(&mut o, 100);
    let names = o.names();
    assert!(names[0].1.bottom() <= theirs.top(), "over their row");
    // Yours is in the row above theirs.
    let above = (0..100)
        .rev()
        .find(|at| caret(&mut o, *at).top() < theirs.top());
    let yours = caret(&mut o, above.unwrap());
    let names = o.names_with(Some(yours));
    assert!(names[0].1.top() >= theirs.bottom(), "under it: {names:?}");
}

#[gpui::test]
fn clicking_dragging_and_double_clicking_select(cx: &mut TestAppContext) {
    let mut o = open(cx, "one two three\nfour five\nsix");
    o.mouse(1, 5, 1, false);
    o.mouse_up();
    assert_eq!(o.caret(), (1, 5));
    o.mouse(0, 4, 1, true);
    o.mouse_up();
    assert_eq!(o.selected(), "two three\nfour ");
    o.mouse(0, 5, 2, false);
    assert_eq!(o.selected(), "two");
    let to = o.point_of(1, 7);
    o.cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    assert_eq!(o.selected(), "two three\nfour five", "in whole words");
    o.mouse_up();
    o.cx.simulate_mouse_move(to, None, Modifiers::none());
    assert_eq!(o.selected(), "two three\nfour five");
    o.mouse(1, 2, 3, false);
    o.mouse_up();
    assert_eq!(o.selected(), "four five");
}

#[gpui::test]
fn a_drag_held_under_the_page_goes_on(cx: &mut TestAppContext) {
    let mut o = open(cx, &lines(300));
    o.mouse(0, 0, 1, false);
    let under = point(px(30.), px(305.));
    o.cx.simulate_mouse_move(under, MouseButton::Left, Modifiers::none());
    let first = o.caret().0;
    assert!(first >= 9, "at once as far as is in view, not {first}");
    for _ in 0..20 {
        o.cx.executor()
            .advance_clock(std::time::Duration::from_millis(60));
        o.cx.run_until_parked();
    }
    assert!(o.caret().0 >= first + 15, "{first} to {}", o.caret().0);
    o.mouse_up();
    assert!(o.selected().starts_with("line 0\nline 1\n"));
    // And from the last in view up to the first.
    let last = o.caret().0;
    o.mouse(last - 1, 0, 1, false);
    let over = point(px(30.), px(-5.));
    o.cx.simulate_mouse_move(over, MouseButton::Left, Modifiers::none());
    assert!(o.caret().0 <= last - 8, "{last} to {}", o.caret().0);
    o.mouse_up();
}

#[gpui::test]
fn an_input_method_composes_in_its_place_while_others_write(cx: &mut TestAppContext) {
    let mut o = open(cx, "a\nb ");
    o.put_caret(1, 2);
    o.editor.update_in(o.cx, |e, window, cx| {
        e.replace_and_mark_text_in_range(None, "か", Some(1..1), window, cx);
        assert_eq!(e.marked_text_range(window, cx), Some(4..5));
        assert!(
            e.bounds_for_range(4..5, Default::default(), window, cx)
                .is_some()
        );
    });
    assert!(o.theirs(&DocEdit::replacing(0, 0, "👍 ")));
    o.press("secondary-z enter");
    assert_eq!(o.text(), "👍 a\nb か", "it isn't done");
    o.editor.update_in(o.cx, |e, window, cx| {
        assert_eq!(e.marked_text_range(window, cx), Some(7..8));
        e.replace_text_in_range(None, "漢字", window, cx);
        assert_eq!(e.text_length_utf16(window, cx), Some(9));
        let mut actual = None;
        let text = e.text_for_range(0..2, &mut actual, window, cx);
        assert_eq!(text.as_deref(), Some("👍"));
    });
    assert_eq!(o.text(), "👍 a\nb 漢字");
    o.press("secondary-z");
    assert_eq!(o.text(), "👍 a\nb ");
}

#[gpui::test]
fn formatting_wraps_whats_selected(cx: &mut TestAppContext) {
    let mut o = open(cx, "Räume\nmake it big");
    o.put_caret(1, 11);
    o.press("shift-left shift-left shift-left secondary-b");
    assert_eq!(o.text(), "Räume\nmake it **big**");
    assert_eq!(o.selected(), "big");
    o.press("secondary-b");
    assert_eq!(o.text(), "Räume\nmake it big");
}

#[gpui::test]
fn a_screen_reader_finds_a_text_field_with_a_run_for_each_line(cx: &mut TestAppContext) {
    let o = open(cx, "# one\ntwo");
    let tree = crate::a11y_tree::tree(o.cx);
    let field = tree.one("MultilineTextInput");
    assert_eq!(field.label.as_deref(), Some("Text"));
    assert_eq!(field.value.as_deref(), Some("# one\ntwo"));
    for action in ["Focus", "SetValue", "SetTextSelection"] {
        assert!(field.accepts(action), "{action}");
    }
    let runs = tree.children_of(field);
    let runs: Vec<_> = runs.iter().map(|r| r.value.clone().unwrap()).collect();
    assert_eq!(runs, ["# one\n", "two"]);
}

/// Whatever two people do, in whatever order: the editor's text is what the edits make of it.
#[gpui::test]
fn the_text_is_always_what_the_edits_make_of_it(cx: &mut TestAppContext) {
    let mut seed = 11_u64;
    let mut any = move |below: usize| {
        // xorshift64
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % below.max(1) as u64) as usize
    };
    let mut text = "# Räume\n\n```\ncode\n```\n- 👩‍👩‍👦 e\u{301}".to_owned();
    let o = open(cx, &text);
    let words = ["a", "\n", "é", "👍🏽", "```\n", "one two", "\u{301}", ""];
    for round in 0..3_000 {
        let long = text.chars().count();
        let at = any(long + 1);
        let gone = any(4).min(long - at);
        let added = words[any(words.len())];
        let edit = DocEdit::replacing(at, gone, added);
        o.editor.update(o.cx, |e, cx| match any(5) {
            0 | 1 => {
                assert!(e.apply_theirs(&edit, cx));
                text = edit.apply(&text).unwrap();
            }
            2 => {
                let place = e.text.place(Count::Chars, at);
                e.select(place, any(2) == 0, cx);
            }
            _ => {
                let range = e.selection.range();
                e.write(range, added, None, How::Keys, cx);
            }
        });
        if any(4) == 0 {
            let keys = [
                "secondary-z",
                "secondary-shift-z",
                "backspace",
                "left",
                "shift-right",
            ];
            o.cx.simulate_keystrokes(keys[any(keys.len())]);
        }
        for edit in o.edits.borrow_mut().drain(..) {
            text = edit.apply(&text).unwrap();
        }
        assert_eq!(o.text(), text, "round {round}");
        o.editor.read_with(o.cx, |e, _| {
            let fresh = PageText::new(&text);
            let part = |p: &PageText| p.paragraphs().iter().map(|p| p.part).collect::<Vec<_>>();
            assert_eq!(part(&e.text), part(&fresh), "round {round}");
        });
    }
}

#[gpui::test]
fn a_picture_goes_in_with_the_caret_in_its_brackets(cx: &mut TestAppContext) {
    let mut page = open(cx, "år one\ntwo");
    page.put_caret(0, "år ".len());
    let before = page.text();
    let put = ["\n![the way in", "](yapp:1)"];
    page.editor.update(page.cx, |e, cx| {
        let at = e.selection().end;
        e.put_in(at, put, true, cx)
    });
    page.settle();
    assert_eq!(page.text(), "år \n![the way in](yapp:1)one\ntwo");
    assert_eq!(page.caret(), (1, "![the way in".len()));
    page.editor.update(page.cx, |e, cx| e.insert("!", cx));
    assert_eq!(page.text(), "år \n![the way in!](yapp:1)one\ntwo");
    page.press("secondary-z secondary-z");
    assert_eq!(page.text(), before);
}

#[gpui::test]
fn what_comes_later_goes_to_the_place_held_for_it_and_replaces_nothing(cx: &mut TestAppContext) {
    let mut page = open(cx, "one two");
    page.put_caret(0, 3);
    page.editor.update(page.cx, |e, _| e.hold_place());
    // You go on typing there, someone writes before it, and then you select a word.
    page.types(" and");
    assert!(page.theirs(&DocEdit::replacing(0, 0, "👋🏽 ")));
    page.press("end shift-left shift-left shift-left");
    page.editor.update(page.cx, |e, cx| {
        let at = e.held_place().unwrap();
        e.put_in(at, ["<", ">"], false, cx);
        let words = e.text();
        assert_eq!(words, "👋🏽 one<> and two");
        assert_eq!(&words[e.selection()], "two", "still selected");
    });
    page.types("x");
    assert_eq!(page.text(), "👋🏽 one<> and x");
}

/// Text as the system sends it: a character at a time, however many make an emoji.
fn typed_apart(o: &mut Opened, text: &str) {
    o.editor.update_in(o.cx, |e, window, cx| {
        for c in text.chars() {
            e.replace_text_in_range(None, &c.to_string(), window, cx);
        }
    });
    o.settle();
}

#[gpui::test]
fn an_emoji_that_comes_in_pieces_is_whole_and_never_half_hidden(cx: &mut TestAppContext) {
    let mut o = open(cx, "");
    let text =
        "👩\u{200D}💻 👍🏽 می\u{200C}خواهم 🏴\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}!";
    typed_apart(&mut o, text);
    assert_eq!(o.text(), text);
    let mut now = String::new();
    for edit in o.edits.borrow().iter() {
        now = edit
            .apply_to_doc(&now)
            .expect("a server takes each of them");
    }
    assert_eq!(now, text);
}

#[gpui::test]
fn what_nobody_sees_doesnt_stay_in_the_text(cx: &mut TestAppContext) {
    let mut o = open(cx, "- one\nمی\u{200C}خ");
    o.put_caret(1, "می\u{200C}خ".len());
    o.press("backspace");
    assert_eq!(
        o.text(),
        "- one\nمی",
        "the joiner goes with the letter it was before"
    );
    o.press("secondary-z");
    assert_eq!(o.text(), "- one\nمی\u{200C}خ");
    o.put_caret(0, 5);
    let pasted = "\n\t- two\u{202E}\u{200B}\n\t- three";
    o.cx.write_to_clipboard(ClipboardItem::new_string(pasted.into()));
    o.press("secondary-v");
    let shown = "- one\n    - two\n    - three\nمی\u{200C}خ";
    assert_eq!(o.text(), shown);
    assert_eq!(o.caret(), (2, "    - three".len()));
    o.press("secondary-z");
    assert_eq!(o.text(), "- one\nمی\u{200C}خ");
}

/// Whoever keeps the text takes this many characters and no more.
fn keeps_at_most(o: &mut Opened, most: usize) -> Rc<RefCell<String>> {
    let kept = Rc::new(RefCell::new(o.text()));
    let there = kept.clone();
    o.editor.update(o.cx, |e, _| {
        e.kept_by(Rc::new(move |edit| {
            let new = edit.apply(&there.borrow()).unwrap();
            let takes = new.chars().count() <= most;
            if takes {
                *there.borrow_mut() = new;
            }
            takes
        }))
    });
    kept
}

#[gpui::test]
fn what_isnt_taken_never_was_in_the_text(cx: &mut TestAppContext) {
    let mut o = open(cx, "12345");
    let kept = keeps_at_most(&mut o, 8);
    o.types("abcdef");
    assert_eq!(o.text(), "abc12345");
    assert_eq!(o.caret(), (0, 3));
    o.press("shift-right shift-right");
    o.cx.write_to_clipboard(ClipboardItem::new_string("too long".into()));
    o.press("secondary-v");
    assert_eq!(o.selected(), "12", "still selected");
    o.types("x");
    assert_eq!(
        (o.text(), kept.borrow().clone()),
        ("abcx345".into(), "abcx345".into())
    );
    // Others fill the room, so that taking back what was replaced doesn't fit any more.
    let theirs = DocEdit::replacing(7, 0, "6");
    *kept.borrow_mut() = theirs.apply(&o.text()).unwrap();
    assert!(o.theirs(&theirs));
    o.press("secondary-z");
    assert_eq!(o.text(), "abcx3456");
    let theirs = DocEdit::replacing(7, 1, "");
    *kept.borrow_mut() = theirs.apply(&o.text()).unwrap();
    assert!(o.theirs(&theirs));
    o.press("secondary-z");
    assert_eq!(o.text(), "abc12345", "and it can be taken back later");
    o.press("secondary-z");
    assert_eq!(o.text(), "12345");
    assert_eq!(*kept.borrow(), "12345");
}

#[gpui::test]
fn an_input_method_that_isnt_taken_leaves_the_text_whole(cx: &mut TestAppContext) {
    let mut o = open(cx, "1234");
    let kept = keeps_at_most(&mut o, 6);
    o.editor.update_in(o.cx, |e, window, cx| {
        e.replace_and_mark_text_in_range(None, "かん", None, window, cx);
        e.replace_and_mark_text_in_range(None, "かんじ", None, window, cx);
        assert_eq!(e.marked_text_range(window, cx), Some(0..2));
        e.replace_text_in_range(None, "かんじ", window, cx);
        assert_eq!(e.marked_text_range(window, cx), None);
    });
    assert_eq!(
        (o.text(), kept.borrow().clone()),
        ("かん1234".into(), "かん1234".into())
    );
    o.press("secondary-z");
    assert_eq!(
        (o.text(), kept.borrow().clone()),
        ("1234".into(), "1234".into())
    );
}

#[gpui::test]
fn whats_being_composed_is_done_once_the_keys_go_elsewhere(cx: &mut TestAppContext) {
    let mut o = open(cx, "one ");
    o.put_caret(0, 4);
    o.editor.update_in(o.cx, |e, window, cx| {
        e.replace_and_mark_text_in_range(None, "かん", None, window, cx)
    });
    o.settle();
    // With another window in front the input method goes on where it was.
    o.cx.deactivate_window();
    o.settle();
    assert!(o.editor.read_with(o.cx, |e, _| e.is_composing()));
    o.cx.update(|window, _| window.activate_window());
    o.settle();
    o.cx.update(|window, cx| window.blur(cx));
    o.settle();
    assert!(!o.editor.read_with(o.cx, |e, _| e.is_composing()));
    let editor = o.editor.clone();
    o.cx.update(|window, cx| window.focus(&editor.focus_handle(cx), cx));
    o.types("x");
    assert_eq!(o.text(), "one かんx");
    o.press("secondary-z secondary-z");
    assert_eq!(o.text(), "one ", "and undo works again");
}

fn noted(id: DocCommentId, words: Range<usize>) -> Noted {
    Noted {
        id,
        words,
        is_chosen: false,
    }
}

#[gpui::test]
fn words_with_a_comment_keep_their_tint_while_the_text_changes(cx: &mut TestAppContext) {
    let o = open(cx, "Bring jam and bread");
    let (jam, all) = (DocCommentId::new(), DocCommentId::new());
    (o.editor).update(o.cx, |e, cx| {
        e.set_noted(vec![noted(all, 0..19), noted(jam, 6..9)], cx);
        assert!(e.apply_theirs(&DocEdit::replacing(0, 0, "Do "), cx));
    });
    let now = o.editor.read_with(o.cx, |e, _| e.noted().to_vec());
    assert_eq!(now, [noted(all, 3..22), noted(jam, 9..12)]);
    (o.editor).update(o.cx, |e, cx| {
        // Of two comments at a place, the one about fewer words is meant.
        assert_eq!(e.noted_at(Place::new(0, 10)), Some(jam));
        assert_eq!(e.noted_at(Place::new(0, 4)), Some(all));
        assert_eq!(e.noted_at(Place::new(0, 0)), None);
        assert_eq!(e.tinted().len(), 2);
        // Words that are gone have no tint.
        assert!(e.apply_theirs(&DocEdit::replacing(9, 3, ""), cx));
        assert_eq!(e.tinted().len(), 1);
    });
}

#[gpui::test]
fn words_held_for_a_comment_stay_the_same_words(cx: &mut TestAppContext) {
    let o = open(cx, "Bring jam and bread");
    (o.editor).update(o.cx, |e, cx| {
        assert_eq!(e.hold_words(cx), None, "nothing is selected");
        e.select_these(5, 6, cx);
        assert_eq!(e.hold_words(cx), None, "a space says nothing");
        // Selected from its end to its start.
        e.select_these(9, 6, cx);
        assert_eq!(e.hold_words(cx).as_deref(), Some("jam"));
        assert!(e.apply_theirs(&DocEdit::replacing(0, 5, "Take"), cx));
        assert_eq!(e.held_words(), Some(5..8));
        assert!(e.apply_theirs(&DocEdit::replacing(4, 5, ""), cx));
        assert!(e.held_words().is_some_and(|words| words.is_empty()));
        e.let_go_of_words(cx);
        assert_eq!(e.held_words(), None);
    });
}

#[gpui::test]
fn pressing_words_with_a_comment_tells_which(cx: &mut TestAppContext) {
    let o = open(cx, "jam and bread");
    let jam = DocCommentId::new();
    let told = Rc::new(RefCell::new(Vec::new()));
    let heard = told.clone();
    o.cx.update(|_, cx| {
        cx.subscribe(&o.editor, move |_, pressed: &PressedOn, _| {
            heard.borrow_mut().push(pressed.0)
        })
        .detach();
        o.editor
            .update(cx, |e, cx| e.set_noted(vec![noted(jam, 0..3)], cx));
    });
    o.cx.run_until_parked();
    let text = (o.editor).read_with(o.cx, |e, _| e.seen.as_ref().unwrap().bounds);
    let row = text.top() + px(8.);
    o.cx.simulate_click(point(text.left() + px(4.), row), Modifiers::none());
    assert_eq!(*told.borrow(), [jam]);
    o.cx.simulate_click(point(text.left() + px(300.), row), Modifiers::none());
    assert_eq!(told.borrow().len(), 1, "beside the words");
}

/// With `text`, in which `@tom` and `@me` are somebody's, and the names that were pressed.
fn open_named<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
) -> (Opened<'a>, Rc<RefCell<Vec<String>>>) {
    let mut o = open(cx, text);
    let pressed = Rc::new(RefCell::new(Vec::new()));
    let heard = pressed.clone();
    let editor = o.editor.clone();
    o.cx.update(|_, cx| {
        let people = crate::docs::nameable::Nameable::these("me", &["tom"]);
        editor.update(cx, |e, cx| e.set_nameable(people, cx));
        cx.subscribe(&editor, move |_, name: &PressedName, _| {
            heard.borrow_mut().push(name.0.to_string())
        })
        .detach();
    });
    o.settle();
    (o, pressed)
}

/// At any width a name, code and what's selected have one box each, over their letters: none is
/// left at the end of the row above.
#[gpui::test]
fn a_name_that_wraps_leaves_nothing_on_the_row_above(cx: &mut TestAppContext) {
    let (mut o, _) = open_named(cx, "Thermos is washed, list is done. @me how many `apples`");
    let fill = PillColors::of(Named::You, &Theme::load(true)).fill;
    let (selection, code) = o.editor.read_with(o.cx, |e, _| {
        let (colors, rich) = e.colors();
        (colors.selection, rich.code_fill)
    });
    let mut tops = std::collections::HashSet::new();
    o.press("home");
    for width in (120..460).step_by(5) {
        o.cx.simulate_resize(size(px(width as f32), px(500.)));
        // Selected too, which has a colour of its own.
        o.editor.update(o.cx, |e, cx| {
            e.select(Place::new(0, 33), false, cx);
            e.select(Place::new(0, 36), true, cx);
        });
        o.settle();
        let boxes = |o: &mut Opened, color| -> Vec<gpui::Bounds<gpui::ScaledPixels>> {
            let quads = o.cx.update(|window, _| window.painted_quads());
            let quads = quads
                .iter()
                .filter(|q| q.background.as_solid() == Some(color));
            let mut boxes: Vec<_> = quads.map(|q| q.bounds).collect();
            // One with round corners is drawn in several pieces.
            boxes.dedup();
            boxes
        };
        let pills = boxes(&mut o, fill);
        assert_eq!(pills.len(), 1, "{width}: {pills:?}");
        assert_eq!(boxes(&mut o, selection).len(), 1, "{width}");
        assert_eq!(boxes(&mut o, code).len(), 1, "{width}");
        tops.insert(pills[0].top().as_f32() as i32);
    }
    assert!(tops.len() > 2, "on several rows: {tops:?}");
}

#[gpui::test]
fn a_name_is_a_mention_and_a_click_is_for_the_person(cx: &mut TestAppContext) {
    let text = "Ask @tom and @me, not @nobody\n```\n@tom\n```";
    let (mut o, pressed) = open_named(cx, text);
    let names = o.editor.read_with(o.cx, |e, _| {
        let names = e.names_at.iter().map(|(name, _)| name.to_string());
        names.collect::<Vec<_>>()
    });
    assert_eq!(names, ["@tom", "@me"]);

    let at = o.cx.debug_bounds("page-name: @tom").unwrap().center();
    o.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    assert!(pressed.borrow().is_empty(), "not before it's let go");
    o.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    o.settle();
    assert_eq!(*pressed.borrow(), ["@tom"]);
    let (paragraph, byte) = o.caret();
    assert!(paragraph == 0 && (4..=8).contains(&byte), "at {byte}");
    // It's still text: written on, it's another name, which nobody has.
    o.press("end");
    o.put_caret(0, 8);
    o.types("my");
    let names = o.editor.read_with(o.cx, |e, _| e.names_at.len());
    assert_eq!(names, 1);
}

#[gpui::test]
fn what_selects_over_a_name_is_for_nobody(cx: &mut TestAppContext) {
    let (mut o, pressed) = open_named(cx, "Ask @tom now");
    let up = |o: &mut Opened, at| {
        o.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        o.settle();
    };
    let (from, to) = (o.point_of(0, 5), o.point_of(0, 7));
    let drag =
        |o: &mut Opened, to| (o.cx).simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    // Dragged within it, and there and back.
    o.mouse(0, 5, 1, false);
    drag(&mut o, to);
    up(&mut o, to);
    assert_eq!(o.selected(), "to");
    o.mouse(0, 5, 1, false);
    drag(&mut o, to);
    drag(&mut o, from);
    up(&mut o, from);
    // From the name to elsewhere, and from elsewhere to it.
    let away = o.point_of(0, 1);
    o.mouse(0, 5, 1, false);
    up(&mut o, away);
    o.mouse(0, 1, 1, false);
    up(&mut o, from);
    // More clicks than one, and Shift.
    for clicks in [2, 3] {
        o.mouse(0, 5, clicks, false);
        up(&mut o, from);
    }
    assert_eq!(o.selected(), "Ask @tom now");
    o.mouse(0, 5, 1, true);
    up(&mut o, from);
    assert!(pressed.borrow().is_empty(), "{:?}", pressed.borrow());
}

#[gpui::test]
fn while_an_input_method_composes_a_click_on_a_name_is_for_the_caret(cx: &mut TestAppContext) {
    let (mut o, pressed) = open_named(cx, "Ask @tom ");
    o.put_caret(0, 9);
    o.editor.update_in(o.cx, |e, window, cx| {
        e.replace_and_mark_text_in_range(None, "か", Some(1..1), window, cx);
    });
    o.settle();
    let at = o.point_of(0, 6);
    o.mouse(0, 6, 1, false);
    o.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    o.settle();
    assert_eq!(o.caret(), (0, 6));
    assert!(pressed.borrow().is_empty());
}
