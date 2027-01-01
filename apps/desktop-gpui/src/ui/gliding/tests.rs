use gpui::{
    Context, InteractiveElement as _, Render, StatefulInteractiveElement as _, TestAppContext,
    VisualTestContext,
};

use super::*;
use crate::motion::frames::{frame, until_still};
use crate::segmented::{segment, segmented};
use crate::theme::Theme;
use crate::ui::switch::switch_row;

thread_local! {
    /// Where the pill was painted last, from its row's corner.
    pub(super) static SEEN: Cell<Option<Bounds<Pixels>>> = const { Cell::new(None) };
}

const NAMES: [&str; 3] = ["Off", "Standard", "Strong"];

struct Levels {
    chosen: Option<usize>,
    wide: f32,
}

impl Render for Levels {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::load(true);
        let choices = NAMES.iter().enumerate().map(|(i, name)| {
            segment(*name, *name, self.chosen == Some(i), &t)
                .debug_selector(move || NAMES[i].to_owned())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.chosen = Some(i);
                    cx.notify();
                }))
        });
        let choices: Vec<_> = choices.collect();
        let strip = segmented("levels", "Levels", &t).children(choices);
        div()
            .w(px(self.wide))
            .child(strip.debug_selector(|| "strip".into()))
    }
}

/// A choice from the strip's corner.
fn place(name: &'static str, cx: &mut VisualTestContext) -> Bounds<Pixels> {
    let strip = cx.debug_bounds("strip").expect("drawn").origin;
    // The strip's own line is outside what its children are measured from.
    cx.debug_bounds(name).expect("drawn") - strip - point(px(1.0), px(1.0))
}

fn seen() -> Bounds<Pixels> {
    SEEN.get().expect("a pill")
}

fn near(a: Bounds<Pixels>, b: Bounds<Pixels>) -> bool {
    let off = [
        a.left() - b.left(),
        a.right() - b.right(),
        a.top() - b.top(),
    ];
    off.into_iter().all(|off| off.abs() < px(0.5))
}

fn levels(cx: &mut TestAppContext) -> (gpui::Entity<Levels>, &mut VisualTestContext) {
    cx.add_window_view(|_, _| Levels {
        chosen: Some(0),
        wide: 420.0,
    })
}

#[gpui::test]
fn the_pill_is_on_the_chosen_one_from_the_first_draw(cx: &mut TestAppContext) {
    let (_, cx) = levels(cx);
    let off = place("Off", cx);
    assert!(near(seen(), off), "{:?} {off:?}", seen());
    assert_eq!(until_still(cx), 0, "and nothing moves");
}

#[gpui::test]
fn it_glides_to_the_next_with_its_front_ahead_and_then_rests(cx: &mut TestAppContext) {
    let (view, cx) = levels(cx);
    let (off, strong) = (place("Off", cx), place("Strong", cx));
    let middle = cx.debug_bounds("Strong").unwrap().center();
    cx.simulate_click(middle, gpui::Modifiers::none());
    view.read_with(cx, |view, _| assert_eq!(view.chosen, Some(2), "at once"));
    assert!(near(seen(), off), "it leaves from where it was");
    for _ in 0..5 {
        assert!(frame(cx));
    }
    let on_its_way = seen();
    let front = (on_its_way.right() - off.right()) / (strong.right() - off.right());
    let back = (on_its_way.left() - off.left()) / (strong.left() - off.left());
    assert!(
        0.0 < back && back + 0.1 < front && front < 1.1,
        "{back} {front}"
    );
    assert!(until_still(cx) < 40);
    assert!(near(seen(), strong));
    assert!(!frame(cx), "nothing is drawn at rest");
}

#[gpui::test]
fn turned_round_it_goes_on_from_where_it_is(cx: &mut TestAppContext) {
    let (view, cx) = levels(cx);
    let choose = |i, cx: &mut VisualTestContext| {
        view.update(cx, |view, cx| {
            view.chosen = Some(i);
            cx.notify();
        });
        cx.run_until_parked();
    };
    choose(2, cx);
    (0..5).for_each(|_| assert!(frame(cx)));
    let before = seen();
    choose(0, cx);
    assert!(near(seen(), before));
    frame(cx);
    assert!(seen().left() > before.left(), "with the speed it had");
    until_still(cx);
    let off = place("Off", cx);
    assert!(near(seen(), off));
}

#[gpui::test]
fn a_row_of_another_width_has_it_in_place_at_once(cx: &mut TestAppContext) {
    let (view, cx) = levels(cx);
    view.update(cx, |view, cx| {
        (view.chosen, view.wide) = (Some(1), 420.0);
        cx.notify();
    });
    until_still(cx);
    view.update(cx, |view, cx| {
        view.wide = 300.0;
        cx.notify();
    });
    cx.run_until_parked();
    let standard = place("Standard", cx);
    assert!(near(seen(), standard));
    assert_eq!(until_still(cx), 0);
}

#[gpui::test]
fn less_motion_puts_it_there_at_once(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (view, cx) = levels(cx);
    view.update(cx, |view, cx| {
        view.chosen = Some(2);
        cx.notify();
    });
    cx.run_until_parked();
    let strong = place("Strong", cx);
    assert!(near(seen(), strong));
    assert_eq!(until_still(cx), 0);
}

#[gpui::test]
fn with_none_chosen_there_is_no_pill_and_the_next_just_appears(cx: &mut TestAppContext) {
    let (view, cx) = levels(cx);
    let choose = |chosen, cx: &mut VisualTestContext| {
        SEEN.set(None);
        view.update(cx, |view, cx| {
            view.chosen = chosen;
            cx.notify();
        });
        cx.run_until_parked();
    };
    choose(None, cx);
    assert_eq!(SEEN.get(), None);
    until_still(cx);
    choose(Some(1), cx);
    let standard = place("Standard", cx);
    assert!(near(seen(), standard));
}

/// Two rows, the second with nothing chosen.
struct Two;

impl Render for Two {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::load(true);
        let lost = segment("lost", "Lost", true, &t);
        div()
            .id("page")
            .child(segmented("levels", "Levels", &t).child(segment("a", "A", false, &t)))
            .child(div().id("elsewhere").child(lost))
    }
}

#[gpui::test]
fn a_choice_in_no_row_gives_its_place_to_none(cx: &mut TestAppContext) {
    SEEN.set(None);
    cx.add_window_view(|_, _| Two);
    assert_eq!(SEEN.get(), None);
}

struct Row(bool);

impl Render for Row {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::load(false);
        switch_row("s", div(), "Sounds", None, self.0, true, &t)
    }
}

#[gpui::test]
fn a_switchs_knob_glides_over_and_rests(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, _| Row(false));
    assert_eq!((seen().left(), seen().right()), (px(2.0), px(14.0)));
    assert_eq!(until_still(cx), 0);
    view.update(cx, |row, cx| {
        row.0 = true;
        cx.notify();
    });
    cx.run_until_parked();
    (0..4).for_each(|_| assert!(frame(cx)));
    assert!(seen().size.width > px(13.0), "it stretches on its way");
    assert!(until_still(cx) < 40);
    assert_eq!((seen().left(), seen().right()), (px(16.0), px(28.0)));
}
