//! Where the caret is drawn at the start of a row: beside the first letter, not over it.

use gpui::{
    AppContext as _, Bounds, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, Styled as _, TestAppContext, VisualTestContext, Window,
    div, px,
};

use super::tests::colors;
use super::{CARET, TextInput};

struct Host {
    input: Entity<TextInput>,
    /// Whether what the field is in ends where the field does, and cuts what's outside.
    tight: bool,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let around = div()
            .debug_selector(|| "field".into())
            .w(px(200.))
            .child(self.input.clone());
        let around = match self.tight {
            true => around.overflow_hidden(),
            false => around,
        };
        div().size_full().pl(px(50.)).child(around)
    }
}

/// `input` with the keys on it.
fn drawn(
    cx: &mut TestAppContext,
    tight: bool,
    input: impl FnOnce(TextInput) -> TextInput,
) -> &mut VisualTestContext {
    cx.update(crate::keys::bind_keys);
    let (host, cx) = cx.add_window_view(|_, cx| Host {
        input: cx.new(|cx| input(TextInput::new("Search", colors(), cx))),
        tight,
    });
    let keys = host.read_with(cx, |h, cx| h.input.focus_handle(cx));
    cx.update(|window, cx| window.focus(&keys, cx));
    cx.run_until_parked();
    cx
}

/// The caret's left and right as seen, from where the text starts.
fn caret(cx: &mut VisualTestContext) -> (Pixels, Pixels) {
    let field: Bounds<Pixels> = cx.debug_bounds("field").expect("the field was drawn");
    let (scale, quads) = cx.update(|window, _| (window.scale_factor(), window.painted_quads()));
    let [quad] = &quads[..] else {
        panic!("only the caret is drawn as a box: {quads:?}");
    };
    let seen = quad.bounds.intersect(&quad.content_mask.bounds);
    let from_start = |x: gpui::ScaledPixels| px(x.as_f32() / scale) - field.left();
    (from_start(seen.left()), from_start(seen.right()))
}

const BESIDE: (Pixels, Pixels) = (px(-CARET), px(0.));

#[gpui::test]
fn the_caret_is_beside_the_hint_not_over_it(cx: &mut TestAppContext) {
    let cx = drawn(cx, false, |input| input);
    assert_eq!(caret(cx), BESIDE);
}

#[gpui::test]
fn the_caret_is_beside_the_hint_of_a_field_with_several_rows(cx: &mut TestAppContext) {
    let cx = drawn(cx, false, |input| input.multiline(5));
    assert_eq!(caret(cx), BESIDE);
}

#[gpui::test]
fn the_caret_is_beside_the_first_letter_of_what_you_wrote(cx: &mut TestAppContext) {
    let cx = drawn(cx, false, |input| input.with_text("Kettle"));
    let (at_the_end, _) = caret(cx);
    assert!(at_the_end > px(0.), "after the last letter: {at_the_end:?}");
    cx.simulate_keystrokes("home");
    cx.run_until_parked();
    assert_eq!(caret(cx), BESIDE);
}

/// With no room beside the text, a caret over the letter's edge is better than none.
#[gpui::test]
fn the_caret_is_whole_where_theres_no_room_beside_the_text(cx: &mut TestAppContext) {
    let cx = drawn(cx, true, |input| input);
    assert_eq!(caret(cx), (px(0.), px(CARET)));
}
