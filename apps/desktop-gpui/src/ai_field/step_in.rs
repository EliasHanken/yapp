//! What the field has for AI comes in as it turns to it, one after the other: whom it asks,
//! where that runs, where it's sent and who sees it.

use std::time::Duration;

use gpui::{
    AnyElement, App, IntoElement, ParentElement as _, RenderOnce, Styled as _, Window, div, px,
};

use crate::motion::{CHOICE, Moving};
use crate::shell::Shell;

/// When the first begins, and how much later each of the next.
const FIRST: Duration = Duration::from_millis(40);
const APART: Duration = Duration::from_millis(35);
/// How far beside its place it comes from, and below it.
const FROM: [f32; 2] = [-26.0, 10.0];

#[derive(IntoElement)]
struct StepIn {
    what: AnyElement,
    comes: Moving,
}

impl RenderOnce for StepIn {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let now = cx.background_executor().now();
        let share = self.comes.at(now);
        let place = div().relative().min_w_0().child(self.what);
        if !self.comes.moves(now) {
            return place;
        }
        window.request_animation_frame();
        place
            .left(px(FROM[0] * (1.0 - share)))
            .top(px(FROM[1] * (1.0 - share)))
            .opacity(share.clamp(0.0, 1.0))
    }
}

impl Shell {
    /// `what`, the `nth` of those that come in as the field turns to AI.
    pub(crate) fn steps_in(&self, what: AnyElement, nth: u32) -> AnyElement {
        let Some(turned) = self.ai_field.turned else {
            return what;
        };
        let begins = turned + FIRST + APART * nth;
        let mut comes = Moving::share(0.0, begins);
        comes.go(1.0, CHOICE, begins);
        StepIn { what, comes }.into_any_element()
    }
}
