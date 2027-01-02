//! An empty shape where something is on its way: as large as what comes, so nothing jumps,
//! and never like what's drawn for "there is none" (#835). What comes soon shows no sign of
//! loading at all: the shape is only a gap until [`SLOW`] has passed. What comes as a list or a
//! chat has a shape of its own ([`shapes`](super::shapes)).

use std::time::Duration;

use gpui::{
    App, Context, ElementId, InteractiveElement as _, IntoElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};

use crate::theme::Theme;

/// What comes sooner than this comes without a word.
pub const SLOW: Duration = Duration::from_millis(150);

/// Whether something has been awaited for long enough to say so.
struct Awaited {
    slow: bool,
}

impl Awaited {
    fn new(cx: &mut Context<Self>) -> Awaited {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SLOW).await;
            let _ = this.update(cx, |this, cx| {
                this.slow = true;
                cx.notify();
            });
        })
        .detach();
        Awaited { slow: false }
    }
}

/// Whether `id`, which is being drawn, is awaited for longer than [`SLOW`]. It's drawn again then.
pub(super) fn is_slow(id: ElementId, window: &mut Window, cx: &mut App) -> bool {
    let awaited = window.use_keyed_state(id, cx, |_, cx| Awaited::new(cx));
    awaited.read(cx).slow
}

/// The place of `what` ("Loading their bio…", for a screen reader), `width` by `height`,
/// for as long as it's drawn.
pub fn waiting(
    id: impl Into<ElementId>,
    what: impl Into<SharedString>,
    (width, height): (f32, f32),
    t: &Theme,
) -> Waiting {
    Waiting {
        id: id.into(),
        what: what.into(),
        size: (width, height),
        theme: *t,
    }
}

#[derive(IntoElement)]
pub struct Waiting {
    id: ElementId,
    what: SharedString,
    size: (f32, f32),
    theme: Theme,
}

impl RenderOnce for Waiting {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let slow = is_slow(self.id.clone(), window, cx);
        let (width, height) = self.size;
        div()
            .id(self.id)
            .flex_none()
            .w(px(width))
            .max_w_full()
            .h(px(height))
            .rounded(px(self.theme.radius.sm))
            .when(slow, |d| {
                d.bg(self.theme.colors.hover)
                    .role(Role::Status)
                    .aria_label(self.what)
            })
    }
}

#[cfg(test)]
mod tests {
    use gpui::{ParentElement as _, Render, TestAppContext};

    use super::*;
    use crate::a11y_tree;

    struct Page;

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            div().child(waiting("coming", "Loading it…", (80.0, 20.0), &t))
        }
    }

    #[gpui::test]
    fn nothing_says_its_loading_until_it_took_a_while(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Page);
        let says = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            a11y_tree::tree(cx).has("Status", "Loading it…")
        };
        assert!(!says(cx));
        cx.executor().advance_clock(Duration::from_millis(149));
        assert!(!says(cx), "too soon");
        cx.executor().advance_clock(Duration::from_millis(2));
        assert!(says(cx));
    }
}
