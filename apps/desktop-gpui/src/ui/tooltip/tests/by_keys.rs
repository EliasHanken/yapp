use gpui::{Entity, FocusHandle};

use super::*;
use crate::a11y_tree::tree;
use crate::form::trap_focus;

/// The four buttons, a wide one, and something with a hint round a button without one.
struct Form {
    scope: FocusHandle,
    escapes: usize,
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::load(false);
        let buttons = NAMES.map(|name| icon_button(name, Icon::Add, name, &t));
        let inside = div().id("inside").size(px(20.0)).focusable().tab_stop(true);
        let around = div().id("around").child(inside);
        trap_focus(div().id("form"), &self.scope)
            .size_full()
            .on_action(cx.listener(|form, _: &crate::shell::CloseTopmost, _, _| form.escapes += 1))
            .on_key_down(cx.listener(|form, key: &gpui::KeyDownEvent, _, _| {
                form.escapes += usize::from(key.keystroke.key == "escape")
            }))
            .child(div().flex().gap(px(2.0)).p(px(100.0)).children(buttons))
            .child(around.tip(Tooltip::builder("Around", t)))
    }
}

fn form(cx: &mut TestAppContext) -> (Entity<Form>, &mut VisualTestContext) {
    cx.update(crate::keys::bind_keys);
    let (form, cx) = cx.add_window_view(|_, cx| Form {
        scope: cx.focus_handle(),
        escapes: 0,
    });
    cx.simulate_resize(size(px(600.0), px(400.0)));
    cx.update(|window, cx| {
        window.activate_window();
        window.focus(&form.read(cx).scope.clone(), cx);
    });
    cx.run_until_parked();
    (form, cx)
}

fn press(cx: &mut VisualTestContext, keys: &str) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

#[gpui::test]
fn it_comes_as_the_keys_rest_and_the_next_at_once(cx: &mut TestAppContext) {
    let (_, cx) = form(cx);
    press(cx, "tab");
    after(cx, FIRST_AFTER - A_MOMENT);
    assert_eq!(up(cx), None);
    after(cx, A_MOMENT);
    assert_eq!(up(cx), Some("Pins"));
    assert_eq!(until_still(cx), 0, "nothing is drawn at rest");
    for name in ["Search", "People", "More"] {
        press(cx, "tab");
        assert_eq!(up(cx), Some(name), "no time has passed");
    }
    press(cx, "shift-tab");
    assert_eq!(up(cx), Some("People"));
    let hint = cx.debug_bounds("tooltip").expect("up");
    let button = cx.debug_bounds("People").expect("drawn");
    // From inside its edge, which is a point wide.
    assert_eq!(hint.top(), button.bottom() - px(1.0) + GAP);
}

#[gpui::test]
fn on_the_way_past_none_comes(cx: &mut TestAppContext) {
    let (_, cx) = form(cx);
    for _ in 0..3 {
        press(cx, "tab");
        after(cx, FIRST_AFTER / 2);
        assert_eq!(up(cx), None);
    }
}

#[gpui::test]
fn escape_takes_it_away_and_does_nothing_else(cx: &mut TestAppContext) {
    let (form, cx) = form(cx);
    press(cx, "tab");
    after(cx, FIRST_AFTER);
    assert_eq!(up(cx), Some("Pins"));
    press(cx, "escape");
    assert_eq!(up(cx), None);
    let escapes = |cx: &mut VisualTestContext| form.read_with(cx, |form, _| form.escapes);
    assert_eq!(escapes(cx), 0);
    after(cx, FIRST_AFTER * 2);
    assert_eq!(up(cx), None, "nor is it back");
    press(cx, "escape");
    assert!(escapes(cx) > 0, "this one is for what's there");
}

#[gpui::test]
fn a_key_the_pointer_and_a_press_take_it_away(cx: &mut TestAppContext) {
    let (_, cx) = form(cx);
    let ends: [fn(&mut VisualTestContext); 4] = [
        |cx| press(cx, "a"),
        |cx| off(cx),
        |cx| {
            let at = point(px(400.0), px(300.0));
            cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        },
        |cx| cx.update(|window, cx| window.blur(cx)),
    ];
    for (nth, end) in ends.into_iter().enumerate() {
        press(cx, "tab");
        after(cx, FIRST_AFTER);
        assert!(up(cx).is_some(), "{nth}");
        end(cx);
        cx.run_until_parked();
        assert_eq!(up(cx), None, "{nth}");
        after(cx, FIRST_AFTER * 2);
        assert_eq!(up(cx), None, "{nth}: back");
    }
}

/// What has the keys by a click says nothing, also as you type on.
#[gpui::test]
fn only_what_the_keys_reached_has_one(cx: &mut TestAppContext) {
    let (form, cx) = form(cx);
    press(cx, "tab");
    let pins = cx
        .update(|window, cx| window.focused(cx))
        .expect("has the keys");
    cx.update(|window, cx| window.focus(&form.read(cx).scope.clone(), cx));
    off(cx);
    cx.update(|window, cx| window.focus(&pins, cx));
    after(cx, FIRST_AFTER * 2);
    assert_eq!(up(cx), None);
    press(cx, "a");
    after(cx, FIRST_AFTER * 2);
    assert_eq!(up(cx), None);
}

/// The button in it has the keys, not what the hint is for.
#[gpui::test]
fn whats_around_it_has_no_say(cx: &mut TestAppContext) {
    let (_, cx) = form(cx);
    press(cx, "tab tab tab tab tab");
    after(cx, FIRST_AFTER * 2);
    assert!(cx.debug_bounds("tooltip: Around").is_none());
}

/// There's one at a time, whichever came first.
#[gpui::test]
fn the_pointers_gives_way_to_it(cx: &mut TestAppContext) {
    let (_, cx) = form(cx);
    over(cx, "More");
    after(cx, FIRST_AFTER);
    assert_eq!(up(cx), Some("More"));
    press(cx, "tab");
    assert_eq!(up(cx), Some("Pins"), "at once, as it's the next");
    over(cx, "Search");
    after(cx, A_MOMENT);
    assert_eq!(up(cx), Some("Search"));
}

/// Its words are the button's name.
#[gpui::test]
fn a_screen_reader_has_the_words_once(cx: &mut TestAppContext) {
    let (_, cx) = form(cx);
    press(cx, "tab");
    after(cx, FIRST_AFTER);
    assert_eq!(up(cx), Some("Pins"));
    assert_eq!(tree(cx).times_said("Pins"), 1);
}
