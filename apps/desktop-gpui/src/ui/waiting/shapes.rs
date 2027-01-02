//! The shape of what's coming, where one waits for it: grey bars as the real thing will lie, so
//! that it takes their place and nothing moves. They stand still, and like everything that's
//! [`waiting`](super::waiting) for, they aren't there at all until it has taken a while.
//!
//! - [`coming`]: a place that waits. A screen reader hears once what for, and nothing of the bars.
//! - [`messages`]: the shape of a chat's end, and [`replies`] of a thread's beginning.
//! - [`bar`] and [`round`]: what others are made of.

use gpui::{
    AnyElement, App, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    RenderOnce, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px, relative,
};

use super::is_slow;
use crate::theme::Theme;

/// How high a line of a message is, in letters.
const LINE: f32 = 1.45;
/// The name over it, likewise.
const NAME: f32 = 1.618;
/// And the bar that stands for its words.
const BAR: f32 = 0.7;

/// The place of `what` ("Loading messages…"), in which `shape` stands. `id` is what's waited for:
/// another one gets its own moment without a shape.
pub(crate) fn coming(
    id: impl Into<ElementId>,
    what: impl Into<SharedString>,
    shape: impl FnOnce(&Theme) -> AnyElement + 'static,
    t: &Theme,
) -> Coming {
    Coming {
        id: id.into(),
        what: what.into(),
        shape: Box::new(shape),
        theme: *t,
    }
}

#[derive(IntoElement)]
pub(crate) struct Coming {
    id: ElementId,
    what: SharedString,
    shape: Box<dyn FnOnce(&Theme) -> AnyElement>,
    theme: Theme,
}

impl RenderOnce for Coming {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let slow = is_slow(self.id.clone(), window, cx);
        div()
            .id(self.id)
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .when(slow, |d| {
                d.role(Role::Status)
                    .aria_label(self.what)
                    .child((self.shape)(&self.theme))
            })
    }
}

/// A line of text that will be `wide`, a share of its column.
pub(crate) fn bar(wide: f32, t: &Theme) -> Div {
    let high = (t.size.body * BAR).round();
    let bar = div().w(relative(wide)).h(px(high)).rounded(px(high / 2.0));
    div()
        .h(px(t.size.body * LINE))
        .flex()
        .items_center()
        .child(bar.bg(t.colors.hover))
}

/// Somebody's picture.
pub(crate) fn round(size: f32, t: &Theme) -> Div {
    let round = div().flex_none().size(px(size)).rounded_full();
    round.bg(t.colors.hover)
}

/// What people write, from the newest up: how wide the name is and each line, as a share of the
/// column. It's the same each time, and no more than a tall window has room for.
const SAID: [(f32, &[f32]); 12] = [
    (0.14, &[0.44]),
    (0.11, &[0.72, 0.31]),
    (0.17, &[0.26]),
    (0.14, &[0.58, 0.66, 0.2]),
    (0.11, &[0.37]),
    (0.17, &[0.81, 0.49]),
    (0.14, &[0.3]),
    (0.11, &[0.53]),
    (0.17, &[0.69, 0.4]),
    (0.14, &[0.24, 0.61]),
    (0.11, &[0.46]),
    (0.17, &[0.76, 0.28]),
];

/// The end of a chat with `many` messages: as many as there's room for, up from the field.
pub(crate) fn messages(many: usize, t: &Theme) -> AnyElement {
    let said = (0..SAID.len().min(many)).rev().map(|nth| message(nth, t));
    let end = div().size_full().flex().flex_col().justify_end();
    // As much as the chat leaves under its newest message.
    let end = end.pb(Theme::space(4)).children(said);
    end.into_any_element()
}

/// The `many` replies of a thread, down from its top.
pub(crate) fn replies(many: usize, t: &Theme) -> AnyElement {
    let said = (0..SAID.len().min(many)).map(|nth| message(nth, t));
    div().children(said).into_any_element()
}

/// The `nth` of [`SAID`], laid out as `message_row.rs` does.
fn message(nth: usize, t: &Theme) -> Div {
    let (name, lines) = SAID[nth];
    let half = px(t.layout.message_group_gap / 2.0);
    let words = div().debug_selector(move || format!("coming-{nth}"));
    let words = words.children(lines.iter().map(|wide| bar(*wide, t)));
    let beside = div().flex_1().min_w_0().flex().flex_col();
    div()
        .flex_none()
        .flex()
        .gap(Theme::space(3))
        .mx(Theme::space(2))
        .px(Theme::space(2))
        .mt(half)
        .pt(half)
        .pb(px(2.0))
        .child(round(t.layout.avatar_size, t))
        .child(
            beside
                .child(bar(name, t).h(px(t.size.body * NAME)))
                .child(words),
        )
}

#[cfg(test)]
mod tests {
    use gpui::{Context, Render, TestAppContext};

    use super::*;
    use crate::motion::frames::until_still;
    use crate::ui::waiting::SLOW;

    struct Page;

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            let coming = coming("coming", "Loading replies…", |t| replies(2, t), &t);
            div().size_full().flex().flex_col().child(coming)
        }
    }

    #[gpui::test]
    fn a_shape_stands_still_and_has_as_many_as_come(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Page);
        cx.run_until_parked();
        assert!(cx.debug_bounds("coming-0").is_none());
        cx.executor().advance_clock(SLOW);
        cx.run_until_parked();
        let [first, second] = ["coming-0", "coming-1"].map(|at| cx.debug_bounds(at));
        assert!(first.expect("drawn").bottom() < second.expect("drawn").top());
        assert!(cx.debug_bounds("coming-2").is_none());
        assert_eq!(until_still(cx), 0, "nobody asks for a frame while it waits");
    }
}
