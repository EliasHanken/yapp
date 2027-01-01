//! Quitting asks first when it would lose something, whichever way it's done: ⌘Q,
//! closing the window where that quits, or restarting to update. What the system ends
//! (Quit in the Dock's menu, shutting down) can't ask.
//!
//! However it quits, it first waits a moment until what was just written is kept or sent.

#[cfg(windows)]
mod windows;

use std::pin::Pin;
use std::sync::mpsc;
use std::time::Duration;

use gpui::{AnyWindowHandle, App, Context, Global, WeakEntity, Window};

use crate::composer::ComposeTarget;
use crate::confirm::Confirmation;
use crate::confirm::asks::{self, Unsent};
use crate::job::Jobs;
use crate::shell::Shell;

#[cfg(windows)]
pub(crate) use self::windows::close_what_is_left;

/// The chat, which knows what isn't sent, and its window.
struct AskedBy {
    shell: WeakEntity<Shell>,
    window: AnyWindowHandle,
}

impl Global for AskedBy {}

/// From now on `shell` is asked before quitting, while it's there.
pub(crate) fn asked_by(shell: WeakEntity<Shell>, window: AnyWindowHandle, cx: &mut App) {
    cx.set_global(AskedBy { shell, window });
}

/// How long quitting waits at most. It takes a few milliseconds, unless the disk hangs.
const AT_MOST: Duration = Duration::from_secs(2);

/// The app that quits closes its client first.
struct ClosesItsClient;

impl Global for ClosesItsClient {}

/// From now on quitting waits until the client is closed. Not so in a test, unless it asks.
pub(crate) fn close_the_client(cx: &mut App) {
    cx.set_global(ClosesItsClient);
}

/// Do `last` before the app is gone, but don't keep it from quitting for longer than `at_most`.
/// Whether it was done. GPUI's own wait for what's done on quitting is too short for a disk
/// that's busy.
fn wait_for(rt: &Jobs, last: impl Future<Output = ()> + Send + 'static, at_most: Duration) -> bool {
    let (done, is_done) = mpsc::channel();
    drop(rt.spawn(async move {
        last.await;
        let _ = done.send(());
    }));
    is_done.recv_timeout(at_most).is_ok()
}

/// ⌘Q and the menu's Quit.
pub(crate) fn listen(cx: &mut App) {
    cx.on_action(|_: &crate::shell::Quit, cx| quit(cx));
}

/// Quit, once whatever is going on in the window now is done.
pub(crate) fn quit(cx: &mut App) {
    cx.defer(|cx| {
        let asked_by = cx.try_global::<AskedBy>();
        let Some((shell, window)) = asked_by.map(|a| (a.shell.clone(), a.window)) else {
            return cx.quit();
        };
        let asked = window.update(cx, |_, window, cx| {
            shell.update(cx, |shell, cx| {
                shell.before_quitting(window, cx, |_, cx| cx.quit())
            })
        });
        // Not in the chat (signing in): there's nothing to lose.
        if !matches!(asked, Ok(Ok(()))) {
            cx.quit();
        }
    });
}

impl Shell {
    /// The app quits now, whichever way: keep what's written and nowhere else yet.
    pub(crate) fn quits(&mut self, cx: &mut Context<Self>) -> Pin<Box<dyn Future<Output = ()>>> {
        let saved = (self.lost_edits.is_some() && !self.signing_out).then(|| {
            self.keep_drafts_now(cx);
            self.drafts.flush()
        });
        let saved = async move {
            if let Some(saved) = saved {
                let _ = saved.await;
            }
        };
        // Signing out sees to the client itself.
        if self.signing_out || cx.try_global::<ClosesItsClient>().is_none() {
            return Box::pin(saved);
        }
        let client = self.client.clone();
        let closed = async move {
            saved.await;
            client.shutdown().await;
        };
        if !wait_for(&self.rt, closed, AT_MOST) {
            log::warn!("quitting before everything was kept: it took too long");
        }
        Box::pin(std::future::ready(()))
    }

    /// What quitting now would lose.
    pub(crate) fn unsent(&self, cx: &App) -> Unsent {
        Unsent {
            voice: self.voice_messages.is_unsent(),
            files: self.has_attached(),
            doc: self.has_unsaved_doc(cx),
            copies: false,
        }
    }

    /// Whether files or a GIF wait in a message box to be sent, open or not: of a draft only
    /// the text is saved.
    fn has_attached(&self) -> bool {
        let open = [ComposeTarget::Channel, ComposeTarget::Thread];
        let mut open = open.into_iter().filter_map(|at| self.composer(at));
        open.any(|composer| !composer.model().attachments().is_empty())
            || self.parked_drafts.any_attached()
            || !self.draft_gifs.is_empty()
    }

    /// Do `quit`, first asking if a voice message, attached files or something written in Docs
    /// that has to be saved would be lost. What's written in a page together is kept, and sent
    /// next time.
    pub(crate) fn before_quitting(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        quit: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let lost = self.unsent(cx);
        if lost == Unsent::default() {
            return quit(self, cx);
        }
        crate::staying::come_forward(window, cx);
        let ask = Confirmation::new(
            asks::quit_and_lose(lost),
            cx,
            move |this: &mut Self, _, cx| quit(this, cx),
        );
        self.ask(ask, window, cx);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn quitting_waits_for_whats_last_but_not_for_ever() {
        let runs = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .build()
            .unwrap();
        let runs = Jobs::on(runs.handle());
        assert!(wait_for(&runs, async {}, AT_MOST));
        let hangs = std::future::pending();
        assert!(!wait_for(&runs, hangs, Duration::from_millis(20)));
    }

    #[test]
    fn quitting_goes_on_once_nothing_can_be_done_any_more() {
        let gone = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let jobs = Jobs::on(gone.handle());
        drop(gone);
        let before = std::time::Instant::now();
        assert!(!wait_for(&jobs, async {}, Duration::from_secs(60)));
        assert!(before.elapsed() < Duration::from_secs(30));
    }
}
