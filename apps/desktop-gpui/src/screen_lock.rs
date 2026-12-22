//! Knowing when the screen locks: nobody at the computer can see that the camera is on
//! then, so it goes off ([`PutAway::ScreenLocked`]). macOS and Windows tell apps; where
//! nothing does (Linux), there is no camera button either.

#[cfg(target_os = "macos")]
#[path = "screen_lock/mac.rs"]
mod system;
#[cfg(windows)]
#[path = "screen_lock/windows.rs"]
mod system;

use gpui::App;
use tokio::sync::mpsc;

use crate::lifecycle::PutAway;

/// Say [`PutAway::ScreenLocked`] each time the screen locks, for as long as the app runs.
pub fn watch(cx: &mut App) {
    let (locked, told) = mpsc::unbounded_channel();
    #[cfg(any(target_os = "macos", windows))]
    system::watch(move || {
        let _ = locked.send(());
    });
    #[cfg(not(any(target_os = "macos", windows)))]
    drop(locked);
    follow(told, cx);
}

/// Put the app away each time `locked` says the screen locked.
fn follow(mut locked: mpsc::UnboundedReceiver<()>, cx: &mut App) {
    cx.spawn(async move |cx| {
        while locked.recv().await.is_some() {
            cx.update(|cx| cx.set_global(PutAway::ScreenLocked));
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
    fn each_lock_puts_the_app_away(cx: &mut gpui::TestAppContext) {
        let (locked, told) = mpsc::unbounded_channel();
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
        for times in 1..=2 {
            locked.send(()).expect("still followed");
            cx.run_until_parked();
            assert_eq!(*heard.borrow(), vec![PutAway::ScreenLocked; times]);
        }
    }
}
