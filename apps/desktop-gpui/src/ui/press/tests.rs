use std::cell::Cell;

use gpui::{
    Context, IntoElement, KeyUpEvent, Keystroke, Modifiers, Render,
    StatefulInteractiveElement as _, Styled as _, TestAppContext, VisualTestContext, div,
};

use super::*;
use crate::motion::frames::{frame, until_still};
use crate::theme::Theme;
use crate::ui::button::primary_button;

thread_local! {
    /// The box as it was painted last.
    pub(super) static SEEN: Cell<Option<Bounds<Pixels>>> = const { Cell::new(None) };
}

struct Save {
    clicked: usize,
    enabled: bool,
}

impl Render for Save {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let save = primary_button("save", "Save", self.enabled, &Theme::load(false))
            .debug_selector(|| "save".into())
            .on_click(cx.listener(|this, _, _, _| this.clicked += 1));
        div().flex().child(save)
    }
}

fn save(enabled: bool, cx: &mut TestAppContext) -> (gpui::Entity<Save>, &mut VisualTestContext) {
    cx.add_window_view(|_, _| Save {
        clicked: 0,
        enabled,
    })
}

/// How much smaller the box is than the button, on each side.
fn smaller(cx: &mut VisualTestContext) -> f32 {
    let button = cx.debug_bounds("save").expect("drawn");
    f32::from(SEEN.get().expect("a box").left() - button.left())
}

#[gpui::test]
fn it_goes_down_under_the_mouse_and_comes_up_again(cx: &mut TestAppContext) {
    let (view, cx) = save(true, cx);
    let (button, none) = (cx.debug_bounds("save").unwrap(), Modifiers::none());
    assert_eq!((smaller(cx), until_still(cx)), (0.0, 0));
    cx.simulate_mouse_down(button.center(), MouseButton::Left, none);
    assert!(until_still(cx) > 2);
    assert_eq!(smaller(cx), IN);
    assert_eq!(cx.debug_bounds("save"), Some(button), "only its box moved");
    cx.simulate_mouse_up(button.center(), MouseButton::Left, none);
    view.read_with(cx, |view, _| assert_eq!(view.clicked, 1, "at once"));
    assert!(until_still(cx) > 5);
    assert_eq!(smaller(cx), 0.0);
    assert!(!frame(cx), "nothing is drawn at rest");
}

#[gpui::test]
fn a_press_at_its_very_edge_still_counts(cx: &mut TestAppContext) {
    let (view, cx) = save(true, cx);
    let corner = cx.debug_bounds("save").unwrap().origin + gpui::point(px(0.5), px(8.0));
    cx.simulate_mouse_down(corner, MouseButton::Left, Modifiers::none());
    until_still(cx);
    cx.simulate_mouse_up(corner, MouseButton::Left, Modifiers::none());
    view.read_with(cx, |view, _| assert_eq!(view.clicked, 1));
}

#[gpui::test]
fn enter_presses_it_the_same_and_it_lets_go_if_the_keys_leave(cx: &mut TestAppContext) {
    let (view, cx) = save(true, cx);
    cx.update(|window, cx| window.focus_next(cx));
    cx.run_until_parked();
    let enter = Keystroke::parse("enter").unwrap();
    cx.simulate_keystrokes("enter");
    until_still(cx);
    assert_eq!(smaller(cx), IN);
    cx.simulate_event(KeyUpEvent {
        keystroke: enter.clone(),
    });
    until_still(cx);
    assert_eq!(smaller(cx), 0.0);
    view.read_with(cx, |view, _| assert_eq!(view.clicked, 1));
    cx.simulate_keystrokes("enter");
    until_still(cx);
    cx.update(|window, cx| window.blur(cx));
    cx.run_until_parked();
    until_still(cx);
    assert_eq!(smaller(cx), 0.0);
}

#[gpui::test]
fn one_that_cant_be_used_doesnt_give(cx: &mut TestAppContext) {
    let (_, cx) = save(false, cx);
    let button = cx.debug_bounds("save").unwrap();
    cx.simulate_mouse_down(button.center(), MouseButton::Left, Modifiers::none());
    until_still(cx);
    assert_eq!(smaller(cx), 0.0);
}

#[gpui::test]
fn with_less_motion_it_stays_as_it_is(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (_, cx) = save(true, cx);
    let button = cx.debug_bounds("save").unwrap();
    cx.simulate_mouse_down(button.center(), MouseButton::Left, Modifiers::none());
    assert_eq!((smaller(cx), until_still(cx)), (0.0, 0));
}
