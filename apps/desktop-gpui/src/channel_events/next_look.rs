//! What's said of an event goes by the time: "in 5 min" becomes "in 4 min", then "on now",
//! and one that's over takes no answers. Whoever draws events notes when what it drew says
//! something else ([`words::next_change`]), and is woken then: one timer to the soonest of
//! those, so nothing ticks, and none is set where no event is drawn.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{Context, Task};
use jiff::tz::TimeZone;
use time::OffsetDateTime;
use yapp_protocol::channel_events::EventDto;

use super::words;

#[derive(Default)]
pub(super) struct NextLook {
    /// What's waited for.
    soonest: Rc<Cell<Option<OffsetDateTime>>>,
    timer: RefCell<Option<Task<()>>>,
}

impl NextLook {
    /// `event` was drawn at `now`: call `look` when that's no longer right.
    pub(super) fn after<V: 'static>(
        &self,
        event: &EventDto,
        (now, tz): (OffsetDateTime, &TimeZone),
        look: fn(&mut V, &mut Context<V>),
        cx: &mut Context<V>,
    ) {
        let date = event.dates.first();
        let Some(at) = date.and_then(|d| words::next_change(d, event.minutes, now, tz)) else {
            return;
        };
        if self.soonest.get().is_some_and(|soonest| soonest <= at) {
            return;
        }
        self.soonest.set(Some(at));
        let soonest = self.soonest.clone();
        let wait = (at - now).try_into().unwrap_or_default();
        *self.timer.borrow_mut() = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(wait).await;
            soonest.set(None);
            let _ = view.update(cx, look);
        }));
    }

    #[cfg(test)]
    pub(super) fn waits(&self) -> bool {
        self.soonest.get().is_some()
    }
}
