//! Quitting asks first when it would lose something, whichever way it's done: ⌘Q,
//! closing the window where that quits, or restarting to update. What the system ends
//! (Quit in the Dock's menu, shutting down) can't ask.

use gpui::{AnyWindowHandle, App, Context, Global, WeakEntity, Window};

use crate::confirm::{Confirmation, asks};
use crate::shell::Shell;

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
    /// Do `quit`, first asking if a voice message would be lost.
    pub(crate) fn before_quitting(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        quit: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) {
        if !self.voice_messages.is_unsent() {
            return quit(self, cx);
        }
        crate::lifecycle::come_forward(window, cx);
        let ask = Confirmation::new(
            asks::lose_voice_message(),
            cx,
            move |this: &mut Self, _, cx| quit(this, cx),
        );
        self.ask(ask, window, cx);
    }
}
