//! Knowing when nobody at the computer can see that the camera is on, or that a screen or a
//! terminal is shared: the screen locked, the computer or its screens went to sleep, or
//! another user's session took over. All end then ([`PutAway`]), and don't come back by
//! themselves. A lock alone isn't enough to go by: whether sleep locks is the person's own
//! setting. macOS and Windows tell apps, and on Linux logind does, mostly. Where a lock could
//! go unnoticed ([`TellsOfLocks`]), whoever shares a terminal is told so.

#[cfg(target_os = "macos")]
#[path = "screen_lock/mac.rs"]
mod system;
#[cfg(windows)]
#[path = "screen_lock/windows.rs"]
mod system;
// Its tests run on any Unix, against a bus of their own.
#[cfg(any(target_os = "linux", all(test, unix)))]
mod linux;

use gpui::{App, Global};
use tokio::sync::mpsc;

use crate::lifecycle::PutAway;

/// Whether the app is told each time the screen locks. Not until that's known.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TellsOfLocks(pub bool);

impl Global for TellsOfLocks {}

impl TellsOfLocks {
    pub(crate) fn now(cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|tells| tells.0)
    }
}

/// What the system tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum News {
    /// The app was put away.
    Away(PutAway),
    /// Whether a lock will be told from now on.
    TellsOfLocks(bool),
}

/// Say how ([`PutAway`]) each time that happens, for as long as the app runs.
pub fn watch(cx: &mut App) {
    let (tell, told) = mpsc::unbounded_channel();
    #[cfg(target_os = "macos")]
    let _ = tell.send(News::TellsOfLocks(true));
    #[cfg(target_os = "macos")]
    system::watch(move |away| {
        let _ = tell.send(News::Away(away));
    });
    #[cfg(windows)]
    system::watch(move |news| {
        let _ = tell.send(news);
    });
    #[cfg(target_os = "linux")]
    linux::watch(move |news| {
        let _ = tell.send(news);
    });
    #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
    drop(tell);
    follow(told, cx);
}

/// Tell the app what `told` says.
fn follow(mut told: mpsc::UnboundedReceiver<News>, cx: &mut App) {
    cx.spawn(async move |cx| {
        while let Some(news) = told.recv().await {
            cx.update(|cx| match news {
                News::Away(away) => cx.set_global(away),
                News::TellsOfLocks(tells) => cx.set_global(TellsOfLocks(tells)),
            });
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    #[gpui::test]
    fn each_time_it_happens_the_app_is_put_away_for_that(cx: &mut gpui::TestAppContext) {
        let (tell, told) = mpsc::unbounded_channel();
        let heard = Rc::new(RefCell::new(Vec::new()));
        cx.update(|cx| {
            let heard = heard.clone();
            cx.observe_global::<PutAway>(move |cx| {
                heard.borrow_mut().push(*cx.global::<PutAway>())
            })
            .detach();
            follow(told, cx);
        });
        cx.run_until_parked();
        assert!(heard.borrow().is_empty(), "nothing yet");
        let news = [PutAway::ScreenLocked, PutAway::Asleep, PutAway::Asleep];
        for (i, away) in news.into_iter().enumerate() {
            tell.send(News::Away(away)).expect("still followed");
            cx.run_until_parked();
            assert_eq!(*heard.borrow(), news[..=i]);
        }
    }

    #[gpui::test]
    fn a_lock_counts_as_told_only_once_and_while_the_system_does(cx: &mut gpui::TestAppContext) {
        let (tell, told) = mpsc::unbounded_channel();
        cx.update(|cx| {
            assert!(!TellsOfLocks::now(cx), "nothing known yet");
            follow(told, cx);
        });
        for tells in [true, false] {
            tell.send(News::TellsOfLocks(tells))
                .expect("still followed");
            cx.run_until_parked();
            assert_eq!(cx.update(|cx| TellsOfLocks::now(cx)), tells);
        }
    }
}
