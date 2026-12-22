//! Knowing when nobody at the computer can see that the camera is on: the screen locked,
//! the computer or its screens went to sleep, or another user's session took over. The
//! camera goes off then ([`PutAway`]), and doesn't come back by itself. A lock alone isn't
//! enough to go by: whether sleep locks is the person's own setting. macOS and Windows tell
//! apps; where nothing does (Linux), there is no camera button either.

#[cfg(target_os = "macos")]
#[path = "screen_lock/mac.rs"]
mod system;
#[cfg(windows)]
#[path = "screen_lock/windows.rs"]
mod system;

use gpui::App;
use tokio::sync::mpsc;

use crate::lifecycle::PutAway;

/// Say how ([`PutAway`]) each time that happens, for as long as the app runs.
pub fn watch(cx: &mut App) {
    let (tell, told) = mpsc::unbounded_channel();
    #[cfg(any(target_os = "macos", windows))]
    system::watch(move |away| {
        let _ = tell.send(away);
    });
    #[cfg(not(any(target_os = "macos", windows)))]
    drop(tell);
    follow(told, cx);
}

/// Put the app away each time `told` says so.
fn follow(mut told: mpsc::UnboundedReceiver<PutAway>, cx: &mut App) {
    cx.spawn(async move |cx| {
        while let Some(away) = told.recv().await {
            cx.update(|cx| cx.set_global(away));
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
            tell.send(away).expect("still followed");
            cx.run_until_parked();
            assert_eq!(*heard.borrow(), news[..=i]);
        }
    }
}
