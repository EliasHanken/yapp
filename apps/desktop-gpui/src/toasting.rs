//! The shell's toast (`ui::toast`): showing one, letting it go when its time is up,
//! and Undo from its button or ⌘Z.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, Window, div,
};

use crate::escape::Layer;
use crate::shell::Shell;
use crate::ui::toast::{self, OnUndo};

/// How far under the channel's header the toast floats: clear of the bar that says how
/// many messages are new (`catching_up.rs`), and never over the newest message, which is
/// at the other end.
pub(crate) const UNDER_HEADER: f32 = 48.0;

impl Shell {
    /// Show `text`, with Undo running `undo`; it goes on its own.
    pub(crate) fn show_toast(
        &mut self,
        text: impl Into<SharedString>,
        undo: Option<OnUndo<Self>>,
        cx: &mut Context<Self>,
    ) {
        self.show_toast_for(text, undo, None, cx);
    }

    /// [`Self::show_toast`], staying `shown_for` when given.
    pub(crate) fn show_toast_for(
        &mut self,
        text: impl Into<SharedString>,
        undo: Option<OnUndo<Self>>,
        shown_for: Option<Duration>,
        cx: &mut Context<Self>,
    ) {
        let shown = self.toasts.show_for(text, undo, shown_for, Instant::now());
        // Detached on purpose: it only clears this toast if it is still the one showing,
        // and does nothing once the shell is gone.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(shown.after).await;
            let _ = this.update(cx, |this, cx| {
                if this.toasts.expire(shown.id, Instant::now()) {
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Undo what the toast showing offers to undo (its button, or ⌘Z). Not while a
    /// panel or a question covers the toast: ⌘Z there must not undo something you
    /// can't see. When nothing is undone the key goes on to whoever else wants it.
    pub(crate) fn undo_toast(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let covered = self.is_open(Layer::Panel, cx) || self.is_open(Layer::Confirm, cx);
        match self.toasts.take_undo(covered) {
            Some(undo) => {
                undo(self, window, cx);
                cx.notify();
            }
            None => cx.propagate(),
        }
    }

    /// The toast showing, centred near the top of the window.
    pub(crate) fn render_toast(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (text, undoable) = self.toasts.showing()?;
        let id = self.toasts.id()?;
        let on_undo = undoable
            .then(|| cx.listener(|this: &mut Self, _, window, cx| this.undo_toast(window, cx)));
        let toast = div()
            .flex()
            .justify_center()
            .debug_selector(|| "toast-place".into())
            .child(toast::toast(
                id,
                text,
                cx.has_active_drag(),
                on_undo,
                &self.theme,
            ));
        Some(
            self.floats_under_bars(self.theme.layout.header_height + UNDER_HEADER, toast)
                .left_0()
                .right_0()
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, px};
    use yapp_domain::Role;

    use crate::a11y_tree;
    use crate::shell_fixture::{open, workspace};

    /// It used to float over the composer, on the message just sent.
    #[gpui::test]
    fn a_toast_keeps_clear_of_the_newest_message(cx: &mut TestAppContext) {
        let home = workspace("Home", Role::Member, &["general"]);
        let mut o = open(cx, vec![home], vec![]);
        let header = o.shell(|s, _, cx| {
            s.show_toast("Sent", None, cx);
            s.theme.layout.header_height
        });
        let toast = o.cx.debug_bounds("toast-place").expect("a toast");
        let window = o.cx.update(|window, _| window.viewport_size());
        assert!(toast.top() >= px(header), "under the header");
        assert!(toast.bottom() < window.height / 2.0, "{toast:?}");
    }

    #[gpui::test]
    fn a_toast_is_said_politely_and_so_is_the_same_one_again(cx: &mut TestAppContext) {
        let home = workspace("Home", Role::Member, &["general"]);
        let mut o = open(cx, vec![home], vec![]);
        let mut nodes = Vec::new();
        for _ in 0..2 {
            o.shell(|s, _, cx| s.show_toast("Copied", None, cx));
            let tree = a11y_tree::tree(o.cx);
            let toast = tree.labelled("Copied");
            assert_eq!(toast.live.as_deref(), Some("Polite"));
            nodes.push(toast.id.clone());
        }
        // The system tells of what comes, not of what stays as it was.
        assert_ne!(nodes[0], nodes[1]);
    }
}
