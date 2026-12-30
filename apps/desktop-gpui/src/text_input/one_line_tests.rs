//! A text wider than its one-line field: the caret stays in view, and a press, a drag and
//! the input method find the letters where they're drawn.

use std::time::Duration;

use gpui::{
    AppContext as _, ClipboardItem, Context, Entity, EntityInputHandler as _, FocusHandle,
    Focusable as _, InteractiveElement as _, IntoElement, Modifiers, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, Point, Render, Styled as _, TestAppContext, VisualTestContext,
    Window, div, point, px,
};

use super::TextInput;
use super::tests::colors;

const LONG: &str = "Lunch waiting until 5 people are here for 1 min";
/// How wide the field is.
const WIDE: Pixels = px(100.);

/// The fields that must all work the same.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Plain,
    /// As for a password.
    Masked,
    /// With something in front of it, as a status has its icon.
    InFront,
}

const KINDS: [Kind; 3] = [Kind::Plain, Kind::Masked, Kind::InFront];

struct Narrow {
    input: Entity<TextInput>,
    kind: Kind,
    /// Something else that can have the keys.
    elsewhere: FocusHandle,
}

impl Render for Narrow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let front = (self.kind == Kind::InFront).then(|| div().w(px(30.)).h(px(20.)));
        div()
            .size_full()
            .pl(px(200.))
            .flex()
            .children(front)
            .child(div().w(WIDE).flex_none().child(self.input.clone()))
            .child(div().track_focus(&self.elsewhere))
    }
}

struct Field<'a> {
    input: Entity<TextInput>,
    elsewhere: FocusHandle,
    kind: Kind,
    cx: &'a mut VisualTestContext,
}

/// A field with the keys, holding `text`, its caret at the end.
fn field<'a>(cx: &'a mut TestAppContext, kind: Kind, text: &'static str) -> Field<'a> {
    cx.update(crate::keys::bind_keys);
    let (host, cx) = cx.add_window_view(|_, cx| Narrow {
        input: cx.new(|cx| {
            let input = TextInput::new("Name", colors(), cx).with_text(text);
            match kind {
                Kind::Masked => input.masked(),
                _ => input,
            }
        }),
        kind,
        elsewhere: cx.focus_handle(),
    });
    let (input, elsewhere) = host.read_with(cx, |h, _| (h.input.clone(), h.elsewhere.clone()));
    let mut field = Field {
        input,
        elsewhere,
        kind,
        cx,
    };
    field.focus();
    field
}

impl Field<'_> {
    fn focus(&mut self) {
        let keys = self.input.read_with(self.cx, |i, cx| i.focus_handle(cx));
        self.cx.update(|window, cx| window.focus(&keys, cx));
        self.cx.run_until_parked();
    }

    fn press(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        self.cx.run_until_parked();
    }

    fn cursor(&mut self) -> usize {
        self.input.read_with(self.cx, |i, _| i.cursor())
    }

    fn selection(&mut self) -> std::ops::Range<usize> {
        self.input.read_with(self.cx, |i, _| i.selection())
    }

    /// The field's top left.
    fn origin(&mut self) -> Point<Pixels> {
        let bounds = self.input.read_with(self.cx, |i, _| i.last_bounds);
        bounds.expect("drawn").origin
    }

    /// Where the caret at `offset` is from the field's left edge, as the input method is
    /// told. The texts here are ASCII, so an offset is the same in UTF-16.
    fn place(&mut self, offset: usize) -> Pixels {
        let left = self.origin().x;
        let input = self.input.clone();
        let at = self.cx.update(|window, cx| {
            input.update(cx, |i, cx| {
                let bounds = i.last_bounds.expect("drawn");
                let layout = i.last_layout.as_ref().expect("drawn");
                let x = layout.position_for(i.shown(offset)).x;
                let at = i.bounds_for_range(offset..offset, bounds, window, cx);
                // What's out of sight is said to be at the edge: its place is told apart here.
                (at.expect("in the text").left(), x)
            })
        });
        let (told, in_text) = at;
        let told = told - left;
        if told > px(0.) && told < WIDE {
            return told;
        }
        in_text - self.scrolled()
    }

    /// How far the text is scrolled: where the first letter seen is in it.
    fn scrolled(&mut self) -> Pixels {
        self.input.read_with(self.cx, |i, _| i.scroll.x)
    }

    /// The caret is where it can be seen, all of it, and there's no empty space after a
    /// text that's wider than the field.
    fn assert_in_view(&mut self, when: &str) {
        let kind = self.kind;
        let caret = self.cursor();
        let at = self.place(caret);
        assert!(
            at >= px(0.) && at + px(2.) <= WIDE + px(0.1),
            "{when}, {kind:?}: the caret is at {at:?}"
        );
        let text = self.input.read_with(self.cx, |i, _| i.text().len());
        let end = self.place(text) + px(2.);
        assert!(
            self.scrolled() == px(0.) || end >= WIDE - px(0.1),
            "{when}, {kind:?}: empty after {end:?}"
        );
    }

    fn down(&mut self, x: Pixels) {
        let at = self.origin() + point(x, px(5.));
        self.cx
            .simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        self.cx.run_until_parked();
    }

    /// The `nth` press in a row at `x`.
    fn click(&mut self, x: Pixels, nth: usize) {
        self.click_with(x, nth, Modifiers::none());
    }

    fn click_with(&mut self, x: Pixels, nth: usize, modifiers: Modifiers) {
        let position = self.origin() + point(x, px(5.));
        self.cx.simulate_event(MouseDownEvent {
            position,
            modifiers,
            button: MouseButton::Left,
            click_count: nth,
            first_mouse: false,
        });
        self.cx.run_until_parked();
    }

    fn drag(&mut self, x: Pixels, y: Pixels) {
        let at = self.origin() + point(x, y);
        self.cx
            .simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
        self.cx.run_until_parked();
    }

    fn up(&mut self, x: Pixels) {
        let at = self.origin() + point(x, px(5.));
        self.cx
            .simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        self.cx.run_until_parked();
    }

    fn wait(&mut self) {
        for _ in 0..100 {
            self.cx.executor().advance_clock(Duration::from_millis(60));
            self.cx.run_until_parked();
        }
    }
}

#[gpui::test]
fn the_caret_stays_in_view_while_you_type(cx: &mut TestAppContext) {
    for kind in KINDS {
        let mut f = field(cx, kind, "");
        for letter in LONG.chars() {
            f.cx.simulate_input(&letter.to_string());
            f.cx.run_until_parked();
            f.assert_in_view("typing");
        }
        assert!(f.scrolled() > px(0.));
    }
}

#[gpui::test]
fn the_caret_stays_in_view_with_the_arrows_home_and_end(cx: &mut TestAppContext) {
    for kind in KINDS {
        let mut f = field(cx, kind, LONG);
        f.assert_in_view("at first");
        f.press("home");
        assert_eq!((f.cursor(), f.scrolled()), (0, px(0.)));
        for _ in 0..LONG.len() {
            f.press("right");
            f.assert_in_view("right");
        }
        for _ in 0..LONG.len() {
            f.press("left");
            f.assert_in_view("left");
        }
        f.press("end");
        assert_eq!(f.cursor(), LONG.len());
        f.assert_in_view("end");
    }
}

#[gpui::test]
fn what_you_select_to_stays_in_view(cx: &mut TestAppContext) {
    for kind in KINDS {
        let mut f = field(cx, kind, LONG);
        for _ in 0..30 {
            f.press("shift-left");
            f.assert_in_view("selecting left");
        }
        assert_eq!(f.selection(), LONG.len() - 30..LONG.len());
        for _ in 0..30 {
            f.press("shift-right");
            f.assert_in_view("selecting right");
        }
        f.press("home cmd-a");
        f.assert_in_view("all");
    }
}

#[gpui::test]
fn what_you_paste_ends_in_view(cx: &mut TestAppContext) {
    for kind in KINDS {
        let mut f = field(cx, kind, "At ");
        f.cx.write_to_clipboard(ClipboardItem::new_string(LONG.into()));
        f.press("cmd-v");
        assert_eq!(f.cursor(), 3 + LONG.len());
        f.assert_in_view("pasted");
        assert!(f.scrolled() > px(0.));
    }
}

#[gpui::test]
fn a_text_that_gets_shorter_scrolls_back(cx: &mut TestAppContext) {
    for kind in KINDS {
        let mut f = field(cx, kind, LONG);
        for _ in 0..LONG.len() - 3 {
            f.press("backspace");
            f.assert_in_view("deleting back");
        }
        assert_eq!(f.scrolled(), px(0.), "it fits");

        let mut f = field(cx, kind, LONG);
        for _ in 0..8 {
            f.press("left");
        }
        for _ in 0..30 {
            f.press("backspace");
            f.assert_in_view("deleting in it");
        }
        for _ in 0..8 {
            f.press("delete");
            f.assert_in_view("deleting ahead");
        }
        f.press("cmd-a backspace");
        assert_eq!(f.scrolled(), px(0.));
    }
}

#[gpui::test]
fn a_press_lands_on_the_letter_you_see(cx: &mut TestAppContext) {
    for kind in KINDS {
        let mut f = field(cx, kind, LONG);
        let before = f.scrolled();
        assert!(before > px(0.));
        let letter = LONG.len() - 5;
        let at = f.place(letter) + px(1.);
        f.down(at);
        f.up(at);
        assert_eq!(f.cursor(), letter, "{kind:?}");
        assert_eq!(f.scrolled(), before, "and the text doesn't jump");
        // The input method asks for the letter at a point the same way.
        let origin = f.origin();
        let input = f.input.clone();
        let there = f.cx.update(|window, cx| {
            input.update(cx, |i, cx| {
                i.character_index_for_point(origin + point(at, px(5.)), window, cx)
            })
        });
        assert_eq!(there, Some(letter), "{kind:?}");
    }
}

#[gpui::test]
fn a_drag_selects_what_it_passes_and_scrolls_on_past_an_edge(cx: &mut TestAppContext) {
    for kind in KINDS {
        let mut f = field(cx, kind, LONG);
        let (from, to) = (LONG.len() - 7, LONG.len() - 3);
        let (start, end) = (f.place(from) + px(1.), f.place(to) + px(1.));
        f.down(start);
        f.drag(end, px(5.));
        assert_eq!(f.selection(), from..to, "{kind:?}, in it");
        // Past the left edge, and under the field, where the pointer goes easily.
        f.drag(px(-15.), px(40.));
        let first = f.selection().start;
        assert!(first < from && first > 0, "{kind:?}: {first}");
        f.assert_in_view("dragged past the edge");
        f.wait();
        assert_eq!(f.selection(), 0..from, "{kind:?}, held there");
        assert_eq!(f.scrolled(), px(0.));
        // And the other way, hardly past it.
        f.drag(WIDE + px(1.), px(-20.));
        f.wait();
        assert_eq!(f.selection(), from..LONG.len(), "{kind:?}, held there");
        f.assert_in_view("dragged to the end");
        // Back in the field it's the letter under the pointer again.
        let at = f.place(to) + px(1.);
        f.drag(at, px(5.));
        f.wait();
        assert_eq!(f.selection(), from..to, "{kind:?}, back in it");
        f.drag(px(-5.), px(5.));
        f.up(px(-5.));
        let left_at = f.selection();
        f.wait();
        assert_eq!(f.selection(), left_at, "{kind:?}, let go");
        f.drag(px(50.), px(5.));
        assert_eq!(f.selection(), left_at, "{kind:?}, and moved on");
    }
}

#[gpui::test]
fn the_input_method_is_told_where_the_letters_are_seen(cx: &mut TestAppContext) {
    for kind in KINDS {
        let mut f = field(cx, kind, LONG);
        let input = f.input.clone();
        f.cx.update(|window, cx| {
            input.update(cx, |i, cx| {
                i.replace_and_mark_text_in_range(None, "ni", None, window, cx)
            })
        });
        f.cx.run_until_parked();
        let told = |f: &mut Field<'_>, range: std::ops::Range<usize>| {
            let input = f.input.clone();
            f.cx.update(|window, cx| {
                input.update(cx, |i, cx| {
                    let bounds = i.last_bounds.expect("drawn");
                    let at = i.bounds_for_range(range, bounds, window, cx);
                    let at = at.expect("in the text");
                    (at.left() - bounds.left(), at.right() - bounds.left())
                })
            })
        };
        let (left, right) = told(&mut f, LONG.len()..LONG.len() + 2);
        assert!(
            left > px(50.) && right <= WIDE - px(1.9),
            "{left:?}, {right:?}"
        );
        // What's out of sight is at the edge, not over what's beside the field.
        assert_eq!(told(&mut f, 0..2), (px(0.), px(0.)), "{kind:?}");
    }
}

#[gpui::test]
fn leaving_the_field_shows_its_beginning(cx: &mut TestAppContext) {
    for kind in KINDS {
        let mut f = field(cx, kind, LONG);
        assert!(f.scrolled() > px(0.));
        let elsewhere = f.elsewhere.clone();
        f.cx.update(|window, cx| window.focus(&elsewhere, cx));
        f.cx.run_until_parked();
        assert_eq!(f.scrolled(), px(0.), "{kind:?}");
        // A press lands on what's seen then, and coming back by keyboard is to the caret.
        f.focus();
        assert_eq!(f.cursor(), LONG.len());
        f.assert_in_view("back again");
        f.cx.update(|window, cx| window.focus(&elsewhere, cx));
        f.cx.run_until_parked();
        let at = f.place(4) + px(1.);
        f.down(at);
        f.up(at);
        assert_eq!((f.cursor(), f.scrolled()), (4, px(0.)), "{kind:?}");
    }
}

/// Voice Control and password managers set the text, and a screen reader the caret.
#[gpui::test]
fn what_a_screen_reader_sets_is_in_view_too(cx: &mut TestAppContext) {
    use gpui::AccessibleAction::SetValue;
    use gpui::accesskit::ActionData;
    for kind in KINDS {
        let mut f = field(cx, kind, "");
        let input = f.input.clone();
        f.cx.update(|window, cx| {
            let text = ActionData::Value(LONG.into());
            input.update(cx, |i, cx| {
                i.handle_accessible_action(SetValue, Some(&text), window, cx)
            })
        });
        f.cx.run_until_parked();
        assert_eq!(f.cursor(), LONG.len());
        f.assert_in_view("set");
    }
}

/// As in a message, and everywhere else.
#[gpui::test]
fn a_double_click_selects_the_word_and_a_third_everything(cx: &mut TestAppContext) {
    const TEXT: &str = "say hey now";
    for kind in KINDS {
        let mut f = field(cx, kind, TEXT);
        let at = f.place(5);
        f.click(at, 1);
        assert_eq!(f.selection(), 5..5, "{kind:?}: the caret, at once");
        f.up(at);
        f.click(at, 2);
        // Where the words are is as secret as they are.
        let word = match kind {
            Kind::Masked => 0..TEXT.len(),
            _ => 4..7,
        };
        assert_eq!(f.selection(), word, "{kind:?}");
        // A hand that isn't quite still keeps it.
        f.drag(at + px(1.), px(5.));
        assert_eq!(f.selection(), word, "{kind:?}");
        f.up(at);
        f.click(at, 3);
        assert_eq!(f.selection(), 0..TEXT.len(), "{kind:?}");
        f.up(at);
        f.click(at, 1);
        assert_eq!(f.selection(), 5..5, "{kind:?}: and a new one starts over");
        f.up(at);
        // On the far side of its last letter the closest place is after the word.
        let edge = f.place(7) - px(1.);
        f.click(edge, 1);
        assert_eq!(f.selection(), 7..7, "{kind:?}");
        f.up(edge);
        f.click(edge, 2);
        assert_eq!(f.selection(), word, "{kind:?}: its last letter");
        f.up(edge);
    }
}

/// Held down at the second press, it goes on selecting from the word, a word at a time.
#[gpui::test]
fn a_drag_after_a_double_click_goes_on_from_the_word(cx: &mut TestAppContext) {
    for kind in [Kind::Plain, Kind::InFront] {
        let mut f = field(cx, kind, "ab cde fg");
        let at = f.place(4);
        let (ahead, behind) = (f.place(8), f.place(1));
        f.click(at, 1);
        f.up(at);
        f.click(at, 2);
        f.drag(ahead, px(5.));
        assert_eq!(f.selection(), 3..9, "{kind:?}: ahead");
        f.drag(behind, px(5.));
        assert_eq!(
            f.selection(),
            0..6,
            "{kind:?}: behind, the word still in it"
        );
        assert_eq!(f.cursor(), 0, "{kind:?}");
        f.drag(at, px(5.));
        assert_eq!(f.selection(), 3..6, "{kind:?}: and back");
        f.up(at);
        f.drag(ahead, px(5.));
        assert_eq!(f.selection(), 3..6, "{kind:?}: let go");
        // A new press selects by letters again.
        f.click(at, 1);
        f.drag(ahead, px(5.));
        assert_eq!(f.selection(), 4..8, "{kind:?}");
        f.up(ahead);
    }
}

#[gpui::test]
fn shift_with_a_double_click_stretches_what_is_selected(cx: &mut TestAppContext) {
    let mut f = field(cx, Kind::Plain, "say hey now");
    let (from, to) = (f.place(1), f.place(9));
    f.click(from, 1);
    f.up(from);
    for nth in [1, 2] {
        f.click_with(to, nth, Modifiers::shift());
        assert_eq!(f.selection(), 1..9, "press {nth}");
        f.up(to);
    }
}
