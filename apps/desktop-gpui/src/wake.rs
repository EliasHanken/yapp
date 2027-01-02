//! Draws a view again at a moment it waits for, and not at every refresh of the screen until
//! then: what moves a few times a second has the whole window drawn only as often.

use std::time::{Duration, Instant};

use gpui::{App, Task, Window};

/// The next moment after `now` that's a whole number of `every`, so that all that moves by itself
/// is drawn in the same frames, and not each in its own.
pub(crate) fn in_step(now: Instant, every: Duration) -> Instant {
    thread_local!(static BEGAN: Instant = Instant::now());
    let gone = now.saturating_duration_since(BEGAN.with(|began| *began));
    let into = gone.as_nanos() % every.as_nanos();
    now + every - Duration::from_nanos(into as u64)
}

/// When the view is drawn next. Dropped, it isn't.
#[derive(Default)]
pub(crate) struct Wake(Option<(Instant, Task<()>)>);

impl Wake {
    /// Draw the view that's being drawn again at `due`; at the next refresh if that's now.
    pub(crate) fn at(&mut self, due: Instant, window: &mut Window, cx: &mut App) {
        if due <= cx.background_executor().now() {
            self.0 = None;
            window.request_animation_frame();
            return;
        }
        // Drawn for another reason meanwhile.
        if self.0.as_ref().is_some_and(|(at, _)| *at == due) {
            return;
        }
        let view = window.current_view();
        let timer = cx.spawn(async move |cx| {
            // A timer may go off a little early.
            loop {
                let left = due.saturating_duration_since(cx.background_executor().now());
                if left.is_zero() {
                    break;
                }
                cx.background_executor().timer(left).await;
            }
            cx.update(|cx| cx.notify(view));
        });
        self.0 = Some((due, timer));
    }

    pub(crate) fn never(&mut self) {
        self.0 = None;
    }
}
