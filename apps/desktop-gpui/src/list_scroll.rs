//! Reacting to a list being scrolled, and scrolling one to a row.

use gpui::{
    App, Context, FollowMode, ListOffset, ListScrollEvent, ListState, WeakEntity, Window, px,
};

/// Scroll `state` so row `ix` is in view. A list following its newest row would snap
/// back to it on the next frame, so it stops following (it follows again once you
/// scroll back to the bottom).
pub(crate) fn reveal(state: &ListState, ix: usize) {
    state.pause_following_tail();
    state.scroll_to_reveal_item(ix);
}

/// Whether row `ix` is known to be on screen (laid out, not above or below the view).
pub(crate) fn on_screen(state: &ListState, ix: usize) -> bool {
    let is_there = || {
        state.item_is_above_viewport(ix) == Some(false)
            && state.item_is_below_viewport(ix) == Some(false)
    };
    let Some(newest) = at_its_end(state) else {
        return is_there();
    };
    // There it counts from under its newest row, so every row is "above".
    let follows = state.is_following_tail();
    count_from_first_in_view(state, newest);
    let is_there = is_there();
    state.scroll_to_end();
    if follows {
        state.set_follow_mode(FollowMode::Tail);
    }
    is_there
}

/// A row of `state` is about to get higher or lower: what's at the top of the view stays there.
/// A list at its end would show its end again.
pub(crate) fn hold_place(state: &ListState) {
    if let Some(newest) = at_its_end(state) {
        state.pause_following_tail();
        count_from_first_in_view(state, newest);
    }
}

/// Have a list at its end, under its `newest` row, count from its first row in view: scrolling
/// down to the newest does that.
fn count_from_first_in_view(state: &ListState, newest: usize) {
    state.scroll_to(ListOffset {
        item_ix: 0,
        offset_in_item: px(0.),
    });
    state.scroll_to_reveal_item(newest);
}

/// The newest row of `state`, if it's scrolled to its end.
fn at_its_end(state: &ListState) -> Option<usize> {
    let count = state.item_count();
    let newest = count.checked_sub(1)?;
    (state.logical_scroll_top().item_ix >= count).then_some(newest)
}

/// [`reveal`] row `ix` only if it isn't on screen. A list at its end always does: a row that's
/// whole in view stays where it is, with the list following on, and one that's cut off at the
/// top is shown whole.
pub(crate) fn reveal_if_hidden(state: &ListState, ix: usize) {
    if at_its_end(state).is_some() || !on_screen(state, ix) {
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
    use super::{after_scroll, on_screen, reveal, reveal_if_hidden};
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

    /// Then there's no first row in view for the list, which rests at its end.
    #[gpui::test]
    fn the_wheel_asks_for_older_messages_though_all_that_are_loaded_fit(cx: &mut TestAppContext) {
        use crate::shell_fixture::{message, open, person, workspace};

        let home = workspace("Home", yapp_domain::Role::Member, &["general"]);
        let (channel, ann) = (home.channels[0].id, person("Ann"));
        let said = (1..=20).map(|n| message(channel, n, &ann, "Yes"));
        let mut o = open(cx, vec![home], said.collect());
        o.cx.simulate_resize(size(px(1200.), px(1600.)));
        o.cx.run_until_parked();
        o.shell(|s, _, _| s.client.pretend_online());
        let view = o.shell(|s, _, _| {
            let state = &s.list.as_ref().expect("open").state;
            assert!(state.item_count() > 11);
            assert!(state.max_offset_for_scrollbar().y <= px(0.), "all fit");
            state.viewport_bounds()
        });
        o.cx.update(|window, cx| {
            let up = ScrollEvent {
                position: view.center(),
                delta: ScrollDelta::Pixels(point(px(0.), px(30.))),
                ..Default::default()
            };
            window.dispatch_event(gpui::PlatformInput::Scroll(up), cx);
        });
        assert!(o.shell(|s, _, _| s.is_loading_older()));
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

    /// Five of twenty rows fit. Asking where one is moves nothing.
    #[gpui::test]
    fn at_its_newest_row_a_list_knows_which_are_on_screen(cx: &mut TestAppContext) {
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
                size(px(100.), px(90.)),
                move |_, _| view.into_any_element(),
            );
        };
        draw(cx);
        let seen: Vec<usize> = (0..20).filter(|ix| on_screen(&state, *ix)).collect();
        assert_eq!(seen, [15, 16, 17, 18, 19], "the first is cut off");
        assert!(state.is_following_tail());
        // One that's whole keeps the list where it is; the one cut off is shown whole.
        reveal_if_hidden(&state, 17);
        draw(cx);
        assert!(state.is_following_tail());
        reveal_if_hidden(&state, 15);
        draw(cx);
        let top = state.logical_scroll_top();
        assert_eq!((top.item_ix, top.offset_in_item), (15, px(0.)));
        assert!(!state.is_following_tail());
    }
}
