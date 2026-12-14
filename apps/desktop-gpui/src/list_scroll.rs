//! Reacting to a list being scrolled.

use gpui::{App, Context, ListScrollEvent, WeakEntity, Window};

/// A scroll handler for a `ListState` that runs `react` once the list has finished
/// scrolling. GPUI calls scroll handlers while it holds the list's state, so reading
/// that state there (`is_following_tail`, `logical_scroll_top`, …) would panic.
pub(crate) fn after_scroll<T: 'static>(
    this: WeakEntity<T>,
    react: impl Fn(&mut T, &ListScrollEvent, &mut Context<T>) + 'static,
) -> impl FnMut(&ListScrollEvent, &mut Window, &mut App) + 'static {
    let react = std::rc::Rc::new(react);
    move |ev, _, cx| {
        let ev = ListScrollEvent {
            visible_range: ev.visible_range.clone(),
            count: ev.count,
            is_scrolled: ev.is_scrolled,
            is_following_tail: ev.is_following_tail,
        };
        let (this, react) = (this.clone(), react.clone());
        cx.defer(move |cx| {
            let _ = this.update(cx, |t, cx| react(t, &ev, cx));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::after_scroll;
    use gpui::{
        Context, IntoElement, ListAlignment, ListState, Render, ScrollDelta, ScrollEvent,
        TestAppContext, Window, div, list, point, prelude::*, px, size,
    };

    struct Feed {
        state: ListState,
        saw_tail: Option<bool>,
    }

    impl Render for Feed {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            list(self.state.clone(), |_, _, _| {
                div().h(px(20.)).w_full().into_any()
            })
            .w_full()
            .h_full()
        }
    }

    #[gpui::test]
    fn the_reaction_may_read_the_list(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let state = ListState::new(20, ListAlignment::Bottom, px(10.));
        let feed = cx.new(|_| Feed {
            state: state.clone(),
            saw_tail: None,
        });
        state.set_scroll_handler(after_scroll(feed.downgrade(), |f: &mut Feed, _, _| {
            f.saw_tail = Some(f.state.is_following_tail());
        }));
        let view = feed.clone();
        cx.draw(
            point(px(0.), px(0.)),
            size(px(100.), px(100.)),
            move |_, _| view.into_any_element(),
        );

        cx.simulate_event(ScrollEvent {
            position: point(px(50.), px(50.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(30.))),
            ..Default::default()
        });
        cx.run_until_parked();

        assert!(
            feed.read_with(cx, |f, _| f.saw_tail.is_some()),
            "the reaction ran"
        );
    }
}
