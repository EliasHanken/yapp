//! Keeping this app's own windows out of a whole-screen share on Windows: your messages,
//! and the share itself, which would show itself smaller and smaller. Windows leaves a
//! window out of every capture once its process asks (`WDA_EXCLUDEFROMCAPTURE`, Windows 10
//! 2004 and later). That includes your own screenshots, so it lasts only while a screen
//! is shared. Only quick capture's windows and popped-out tiles stay out always: no share
//! puts them back.

#[cfg(target_os = "windows")]
pub(super) mod windows;

use std::collections::BTreeSet;
use std::sync::{Mutex, MutexGuard};

use super::CaptureError;

/// One of this app's windows, by the system's number for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct OurWindow {
    pub(super) id: isize,
    /// Whether it is on screen, where a capture would show it.
    pub(super) visible: bool,
}

/// This app's windows, and the system's switch for each.
pub(super) trait OurWindows {
    fn all(&self) -> Result<Vec<OurWindow>, CaptureError>;
    /// Whether the system keeps it out of captures now.
    fn is_left_out(&self, id: isize) -> bool;
    /// Keep it out of captures; whether the system did.
    fn leave_out(&self, id: isize) -> bool;
    /// Let captures show it again. One that closed is no error.
    fn put_back(&self, id: isize);
    /// Whether it stays out for as long as it's open, shared or not. The window itself
    /// knows, not a list of numbers: a closed window's may come back as another window's.
    fn is_always_out(&self, id: isize) -> bool;
}

/// The screen shares running now, and what they left out. Shared between them: when one
/// share replaces another, the first may end after the second began.
#[derive(Debug)]
pub(super) struct Shares {
    running: usize,
    left_out: BTreeSet<isize>,
}

impl Shares {
    pub(super) const fn none() -> Self {
        Shares {
            running: 0,
            left_out: BTreeSet::new(),
        }
    }
}

/// This app's windows stay out of captures while one of these lives.
pub(super) struct LeftOut<'a, W: OurWindows> {
    shares: &'a Mutex<Shares>,
    windows: W,
}

impl<'a, W: OurWindows> LeftOut<'a, W> {
    /// Call [`LeftOut::look_again`] next: no window is left out yet.
    pub(super) fn new(shares: &'a Mutex<Shares>, windows: W) -> Self {
        let left_out = LeftOut { shares, windows };
        left_out.lock().running += 1;
        left_out
    }

    /// Leave out the windows opened since the last look too. Returns whether no window on
    /// screen is still captured; not, if that can't be told.
    pub(super) fn look_again(&self) -> bool {
        let mut shares = self.lock();
        let open = match self.windows.all() {
            Ok(open) => open,
            Err(e) => {
                // At each look, ten times a second: too often for `debug`.
                tracing::trace!(error = %e, "couldn't list this app's windows");
                return false;
            }
        };
        // A closed window's number may come back as another window's.
        (shares.left_out).retain(|id| open.iter().any(|window| window.id == *id));
        let mut none_captured = true;
        for window in open {
            // One that is already is ours to put back too, unless it stays out always.
            if self.windows.is_left_out(window.id) || self.windows.leave_out(window.id) {
                shares.left_out.insert(window.id);
            }
            if window.visible && !self.windows.is_left_out(window.id) {
                none_captured = false;
            }
        }
        none_captured
    }

    fn lock(&self) -> MutexGuard<'a, Shares> {
        self.shares.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl<W: OurWindows> Drop for LeftOut<'_, W> {
    fn drop(&mut self) {
        let mut shares = self.lock();
        shares.running -= 1;
        if shares.running == 0 {
            for id in std::mem::take(&mut shares.left_out) {
                if self.windows.is_always_out(id) {
                    continue;
                }
                self.windows.put_back(id);
                // It may have become one of those meanwhile, on the app's own thread.
                if self.windows.is_always_out(id) {
                    self.windows.leave_out(id);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;

    use super::*;

    /// Windows by id: whether each is visible, and whether it is left out of captures.
    #[derive(Default)]
    struct Desk {
        windows: RefCell<BTreeMap<isize, (bool, bool)>>,
        /// Quick capture's among them.
        always_out: RefCell<BTreeSet<isize>>,
        /// Becomes one of quick capture's just as it's put back.
        opening: Cell<Option<isize>>,
        /// The system refuses to leave this one out.
        stubborn: Option<isize>,
        /// The system doesn't say which windows there are.
        unlisted: Cell<bool>,
    }

    impl Desk {
        fn open(&self, id: isize, visible: bool) {
            self.windows.borrow_mut().insert(id, (visible, false));
        }

        /// A window of quick capture's.
        fn open_card(&self, id: isize) {
            self.open(id, true);
            self.keep_out(id);
        }

        /// As quick capture does with a window just opened.
        fn keep_out(&self, id: isize) {
            self.always_out.borrow_mut().insert(id);
            self.set(id, true);
        }

        fn close(&self, id: isize) {
            self.windows.borrow_mut().remove(&id);
            self.always_out.borrow_mut().remove(&id);
        }

        fn left_out(&self) -> Vec<isize> {
            let windows = self.windows.borrow();
            let left_out = windows.iter().filter(|(_, (_, out))| *out);
            left_out.map(|(id, _)| *id).collect()
        }

        fn set(&self, id: isize, out: bool) {
            if let Some(window) = self.windows.borrow_mut().get_mut(&id) {
                window.1 = out;
            }
        }
    }

    impl OurWindows for &Desk {
        fn all(&self) -> Result<Vec<OurWindow>, CaptureError> {
            if self.unlisted.get() {
                return Err(CaptureError::Failed("no list".into()));
            }
            let windows = self.windows.borrow();
            let all = windows.iter();
            Ok(all
                .map(|(&id, &(visible, _))| OurWindow { id, visible })
                .collect())
        }

        fn is_left_out(&self, id: isize) -> bool {
            self.left_out().contains(&id)
        }

        fn leave_out(&self, id: isize) -> bool {
            if self.stubborn == Some(id) {
                return false;
            }
            self.set(id, true);
            true
        }

        fn put_back(&self, id: isize) {
            if self.opening.get() == Some(id) {
                self.keep_out(id);
            }
            self.set(id, false);
        }

        fn is_always_out(&self, id: isize) -> bool {
            self.always_out.borrow().contains(&id)
        }
    }

    #[test]
    fn windows_are_left_out_while_a_screen_is_shared_and_put_back_after() {
        let (desk, shares) = (Desk::default(), Mutex::new(Shares::none()));
        desk.open(1, true);
        desk.open(2, false);
        let share = LeftOut::new(&shares, &desk);
        assert!(share.look_again());
        assert_eq!(
            desk.left_out(),
            [1, 2],
            "a hidden one too: it may come back up"
        );
        drop(share);
        assert!(desk.left_out().is_empty(), "screenshots show them again");
    }

    #[test]
    fn a_window_opened_during_the_share_is_left_out_at_the_next_look() {
        let (desk, shares) = (Desk::default(), Mutex::new(Shares::none()));
        let share = LeftOut::new(&shares, &desk);
        assert!(share.look_again(), "no window, nothing to show");
        desk.open(3, true);
        assert!(share.look_again());
        assert_eq!(desk.left_out(), [3]);
        drop(share);
        assert!(desk.left_out().is_empty());
    }

    #[test]
    fn a_window_that_cant_be_left_out_counts_only_while_its_on_screen() {
        let desk = Desk {
            stubborn: Some(2),
            ..Desk::default()
        };
        let shares = Mutex::new(Shares::none());
        desk.open(1, true);
        desk.open(2, false);
        let share = LeftOut::new(&shares, &desk);
        assert!(share.look_again(), "hidden: no capture shows it");
        desk.open(2, true);
        assert!(!share.look_again());
        assert_eq!(desk.left_out(), [1], "the others are still left out");
    }

    #[test]
    fn a_look_that_finds_no_list_counts_as_captured_and_forgets_none() {
        let (desk, shares) = (Desk::default(), Mutex::new(Shares::none()));
        desk.open(1, true);
        let share = LeftOut::new(&shares, &desk);
        assert!(share.look_again());
        desk.unlisted.set(true);
        assert!(!share.look_again(), "it can't be told");
        drop(share);
        assert!(desk.left_out().is_empty(), "put back all the same");
    }

    #[test]
    fn a_window_captures_show_again_is_left_out_again_at_the_next_look() {
        let (desk, shares) = (Desk::default(), Mutex::new(Shares::none()));
        desk.open(1, true);
        let share = LeftOut::new(&shares, &desk);
        share.look_again();
        desk.set(1, false);
        assert!(share.look_again());
        assert_eq!(desk.left_out(), [1]);
    }

    #[test]
    fn a_window_already_left_out_is_put_back_too() {
        let (desk, shares) = (Desk::default(), Mutex::new(Shares::none()));
        desk.open(1, true);
        desk.set(1, true);
        let share = LeftOut::new(&shares, &desk);
        assert!(share.look_again());
        drop(share);
        assert!(desk.left_out().is_empty());
    }

    #[test]
    fn a_share_that_replaces_another_keeps_the_windows_out_when_the_first_ends() {
        let (desk, shares) = (Desk::default(), Mutex::new(Shares::none()));
        desk.open(1, true);
        let first = LeftOut::new(&shares, &desk);
        first.look_again();
        let second = LeftOut::new(&shares, &desk);
        second.look_again();
        drop(first);
        assert_eq!(desk.left_out(), [1], "the second still shares the screen");
        drop(second);
        assert!(desk.left_out().is_empty());
    }

    #[test]
    fn a_card_open_before_the_share_stays_out_when_it_ends() {
        let (desk, shares) = (Desk::default(), Mutex::new(Shares::none()));
        desk.open(1, true);
        desk.open_card(2);
        let share = LeftOut::new(&shares, &desk);
        assert!(share.look_again());
        assert_eq!(desk.left_out(), [1, 2]);
        drop(share);
        assert_eq!(desk.left_out(), [2], "only the app's own window is back");
    }

    #[test]
    fn a_card_opened_during_the_share_stays_out_when_it_ends() {
        let (desk, shares) = (Desk::default(), Mutex::new(Shares::none()));
        desk.open(1, true);
        let share = LeftOut::new(&shares, &desk);
        share.look_again();
        desk.open_card(2);
        // A look may also come between the window and its being kept out.
        desk.open(3, true);
        assert!(share.look_again());
        desk.keep_out(3);
        drop(share);
        assert_eq!(desk.left_out(), [2, 3]);
    }

    #[test]
    fn a_card_kept_out_just_as_the_share_ends_stays_out() {
        let (desk, shares) = (Desk::default(), Mutex::new(Shares::none()));
        desk.open(1, true);
        desk.open(2, true);
        let share = LeftOut::new(&shares, &desk);
        share.look_again();
        desk.opening.set(Some(2));
        drop(share);
        assert_eq!(desk.left_out(), [2]);
    }

    #[test]
    fn a_card_stays_out_through_shares_that_come_and_go() {
        let (desk, shares) = (Desk::default(), Mutex::new(Shares::none()));
        desk.open(1, true);
        desk.open_card(2);
        let first = LeftOut::new(&shares, &desk);
        first.look_again();
        let second = LeftOut::new(&shares, &desk);
        second.look_again();
        drop(first);
        assert_eq!(desk.left_out(), [1, 2]);
        // One that shows this app has no `LeftOut`: the same as none.
        drop(second);
        assert_eq!(desk.left_out(), [2]);
        let third = LeftOut::new(&shares, &desk);
        third.look_again();
        drop(third);
        assert_eq!(desk.left_out(), [2]);
    }

    #[test]
    fn a_window_with_the_number_of_a_closed_card_is_put_back() {
        let (desk, shares) = (Desk::default(), Mutex::new(Shares::none()));
        desk.open_card(2);
        let share = LeftOut::new(&shares, &desk);
        share.look_again();
        desk.close(2);
        desk.open(2, true);
        share.look_again();
        assert_eq!(desk.left_out(), [2], "the share leaves it out");
        drop(share);
        assert!(desk.left_out().is_empty(), "it's no card");
    }

    #[test]
    fn a_card_with_the_number_of_a_closed_window_stays_out() {
        let (desk, shares) = (Desk::default(), Mutex::new(Shares::none()));
        desk.open(1, true);
        let share = LeftOut::new(&shares, &desk);
        share.look_again();
        desk.close(1);
        desk.open_card(1);
        drop(share);
        assert_eq!(desk.left_out(), [1]);
    }

    #[test]
    fn a_card_closed_during_the_share_is_no_trouble() {
        let (desk, shares) = (Desk::default(), Mutex::new(Shares::none()));
        desk.open(1, true);
        desk.open_card(2);
        let share = LeftOut::new(&shares, &desk);
        share.look_again();
        desk.close(2);
        assert!(share.look_again());
        assert_eq!(desk.left_out(), [1]);
        drop(share);
        assert!(desk.left_out().is_empty());
    }
}
