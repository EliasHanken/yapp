//! The input sensitivity while the Voice page is open: read once when the page opens,
//! shared by the meter (its line) and the Advanced section (automatic or manual), and
//! saved as it changes. A dragged line is saved once it stays put; picking Automatic
//! saves at once and drops a line still waiting; anything waiting is saved as the page
//! closes.

use std::sync::Arc;
use std::time::Duration;

use gpui::{Context, Task};
use yapp_client_core::InputSensitivity;

/// A threshold dragged or keyed is saved once it has stayed put this long.
const SAVE_AFTER: Duration = Duration::from_millis(400);

/// Saves the setting (on client-core, off the UI thread).
pub(super) type Save = Arc<dyn Fn(InputSensitivity) + Send + Sync>;

pub(in crate::settings) struct Sensitivity {
    value: InputSensitivity,
    /// A threshold not saved yet.
    pending: bool,
    save: Save,
    _timer: Option<Task<()>>,
}

impl Sensitivity {
    pub(super) fn new(value: InputSensitivity, save: Save) -> Self {
        Sensitivity {
            value,
            pending: false,
            save,
            _timer: None,
        }
    }

    pub(in crate::settings) fn value(&self) -> InputSensitivity {
        self.value
    }

    /// Move the line to `db`; saved once it stays there.
    pub(super) fn set_threshold(&mut self, db: i8, cx: &mut Context<Self>) {
        let moved = self.value.with_threshold(db);
        if moved == self.value {
            return;
        }
        self.value = moved;
        self.pending = true;
        // A new timer replaces the last: the save waits until the line stays put.
        self._timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = this.update(cx, |this, _| this.flush());
        }));
        cx.notify();
    }

    /// Automatic or manual, saved at once; a line still waiting goes with it.
    pub(super) fn set_automatic(&mut self, automatic: bool, cx: &mut Context<Self>) {
        self.value.automatic = automatic;
        self._timer = None;
        self.pending = true;
        self.flush();
        cx.notify();
    }

    /// Save what's waiting, if anything.
    fn flush(&mut self) {
        if std::mem::take(&mut self.pending) {
            (self.save)(self.value);
        }
    }
}

impl Drop for Sensitivity {
    /// The page closed: what's waiting is saved.
    fn drop(&mut self) {
        self.flush();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use gpui::{AppContext as _, TestAppContext};

    use super::*;

    fn saved() -> (Save, Arc<Mutex<Vec<InputSensitivity>>>) {
        let log = Arc::new(Mutex::new(Vec::new()));
        let into = log.clone();
        let save: Save = Arc::new(move |s| into.lock().expect("not poisoned").push(s));
        (save, log)
    }

    fn manual(db: i8) -> InputSensitivity {
        InputSensitivity {
            automatic: false,
            threshold_db: db,
        }
    }

    #[gpui::test]
    fn a_dragged_line_is_saved_once_it_stays_put(cx: &mut TestAppContext) {
        let (save, log) = saved();
        let s = cx.new(|_| Sensitivity::new(manual(-45), save));
        s.update(cx, |s, cx| {
            s.set_threshold(-40, cx);
            s.set_threshold(-38, cx);
        });
        assert!(log.lock().expect("ok").is_empty(), "not while it moves");
        cx.executor().advance_clock(SAVE_AFTER);
        cx.run_until_parked();
        assert_eq!(*log.lock().expect("ok"), [manual(-38)]);
        cx.update(|cx| assert_eq!(s.read(cx).value(), manual(-38)));
    }

    #[gpui::test]
    fn picking_automatic_drops_a_line_still_waiting(cx: &mut TestAppContext) {
        let (save, log) = saved();
        let s = cx.new(|_| Sensitivity::new(manual(-45), save));
        s.update(cx, |s, cx| {
            s.set_threshold(-30, cx);
            s.set_automatic(true, cx);
        });
        let automatic = InputSensitivity {
            automatic: true,
            threshold_db: -30,
        };
        assert_eq!(*log.lock().expect("ok"), [automatic], "at once");
        cx.executor().advance_clock(SAVE_AFTER * 2);
        cx.run_until_parked();
        drop(s);
        cx.update(|_| {});
        cx.run_until_parked();
        assert_eq!(
            *log.lock().expect("ok"),
            [automatic],
            "the waiting line never overwrites it"
        );
    }

    #[gpui::test]
    fn a_line_still_waiting_is_saved_as_the_page_closes(cx: &mut TestAppContext) {
        let (save, log) = saved();
        let s = cx.new(|_| Sensitivity::new(manual(-45), save));
        s.update(cx, |s, cx| s.set_threshold(-20, cx));
        drop(s);
        cx.update(|_| {});
        cx.run_until_parked();
        assert_eq!(*log.lock().expect("ok"), [manual(-20)]);
    }
}
