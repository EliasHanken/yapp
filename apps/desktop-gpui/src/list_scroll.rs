//! Reacting to a list being scrolled, and scrolling one to a row.

use gpui::{App, Context, ListScrollEvent, ListState, WeakEntity, Window};

/// Scroll `state` so row `ix` is in view. A list following its newest row would snap
/// back to it on the next frame, so it stops following (it follows again once you
/// scroll back to the bottom).
pub(crate) fn reveal(state: &ListState, ix: usize) {
    state.pause_following_tail();
    state.scroll_to_reveal_item(ix);
}

/// Whether row `ix` is known to be on screen (laid out, not above or below the view).
pub(crate) fn on_screen(state: &ListState, ix: usize) -> bool {
    state.item_is_above_viewport(ix) == Some(false)
        && state.item_is_below_viewport(ix) == Some(false)
}

/// [`reveal`] row `ix` only if it isn't on screen, so a list following its newest row
/// keeps following while the row is in view.
pub(crate) fn reveal_if_hidden(state: &ListState, ix: usize) {
    if !on_screen(state, ix) {
        reveal(state, ix);
    }
}

/// Scroll `state` so the end of row `ix` is in view, once what was just put there is drawn
/// and the row's new height known.
pub(crate) fn reveal_end_once_drawn(state: &ListState, ix: Option<usize>, window: &Window) {
    let Some(ix) = ix else { return };
    let state = state.clone();
    // The next frame draws it; the one after knows where it is.
    window.on_next_frame(move |window, _| {
        window.on_next_frame(move |window, _| {
            let view = state.viewport_bounds();
            let row = state.bounds_for_item(ix);
            if row.is_some_and(|row| row.bottom() > view.bottom()) {
                reveal(&state, ix);
                window.refresh();
            }
        });
    });
}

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
    use super::{after_scroll, reveal};
    use gpui::{
        Context, FollowMode, IntoElement, ListAlignment, ListState, Render, ScrollDelta,
        ScrollEvent, TestAppContext, Window, div, list, point, prelude::*, px, size,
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

    #[gpui::test]
    fn a_list_following_its_newest_row_stays_on_a_revealed_older_one(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let state = ListState::new(20, ListAlignment::Bottom, px(10.));
        state.set_follow_mode(FollowMode::Tail);
        let feed = cx.new(|_| Feed {
            state: state.clone(),
            saw_tail: None,
        });
        let draw = |cx: &mut gpui::VisualTestContext| {
            let view = feed.clone();
            cx.draw(
                point(px(0.), px(0.)),
                size(px(100.), px(100.)),
                move |_, _| view.into_any_element(),
            );
        };
        draw(cx);
        assert!(state.is_following_tail(), "starts at the newest");

        reveal(&state, 2);
        draw(cx);
        draw(cx);

        assert_eq!(state.logical_scroll_top().item_ix, 2, "row 2 is in view");
        assert!(!state.is_following_tail());
    }
}
