//! What moves by itself on a page: a bar with a known end (`PanelRow::runs`). It's drawn again
//! when it looks different, at most once a second, and only while it's in view in a window that
//! shows. Each draw of it asks for the next, so out of sight nothing goes on.

use std::time::Instant;

use gpui::{Bounds, Context, IntoElement, Pixels, Styled as _, Task, Window, canvas};
use time::Duration;

use crate::shell::Shell;

/// The page is drawn again at a moment.
pub(super) struct Tick {
    pub(super) at: Instant,
    _wait: Task<()>,
}

/// Goes into something that looks different after `next`, as high and wide as it is.
pub(super) fn seen(next: std::time::Duration, cx: &Context<Shell>) -> impl IntoElement + use<> {
    let shell = cx.entity().downgrade();
    let drawn = move |at: Bounds<Pixels>, window: &mut Window, cx: &mut gpui::App| {
        if window.is_visible() && at.intersects(&window.content_mask().bounds) {
            cx.defer(move |cx| {
                let _ = shell.update(cx, |shell, cx| shell.draw_again_after(next, cx));
            });
        }
    };
    canvas(drawn, |_, _, _, _| {}).absolute().inset_0()
}

impl Shell {
    /// How far the server's clock is ahead of this one's, as the open panel's page said.
    pub(crate) fn server_ahead(&self) -> Duration {
        let open = self.panels.open.as_ref();
        let shows = open.and_then(|open| self.panels.held.get(&open.key));
        let page = shows.and_then(|shows| shows.page());
        page.map_or(Duration::ZERO, |page| page.ahead)
    }

    /// Draw the open page again after `next`, unless something sooner does.
    fn draw_again_after(&mut self, next: std::time::Duration, cx: &mut Context<Self>) {
        // A made-up window stands still.
        let Some(open) = self.panels.open.as_mut().filter(|_| !self.fixture) else {
            return;
        };
        let at = cx.background_executor().now() + next;
        if open.tick.as_ref().is_some_and(|tick| tick.at <= at) {
            return;
        }
        let wait = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(next).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(open) = &mut this.panels.open {
                    open.tick = None;
                }
                cx.notify();
            });
        });
        open.tick = Some(Tick { at, _wait: wait });
    }
}
