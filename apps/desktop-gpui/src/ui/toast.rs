//! "Done. Undo": the short note after an action that can be taken back (muting a
//! channel, and later removing a pin or a reaction). It floats at the bottom right of
//! the page (`toasting.rs`), goes away on its own, and Undo (or ⌘Z) reverses the action. Actions that
//! can't be undone ask first instead (`confirm`).
//!
//! [`Toasts`] keeps the one showing and decides when it goes; [`toast`] draws it. A
//! new toast replaces the one showing.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, ClickEvent, Context, ElementId, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};

use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::{say, shortcut, tooltip};

/// How long a toast stays: long enough to read it and reach Undo.
const SHOWN_FOR: Duration = Duration::from_secs(4);
/// With an Undo, a little longer.
const UNDO_SHOWN_FOR: Duration = Duration::from_secs(7);

/// What Undo does, on the view `V` that showed the toast.
pub type OnUndo<V> = Rc<dyn Fn(&mut V, &mut Window, &mut Context<V>)>;

/// The toast showing.
pub struct Toast<V> {
    id: u64,
    text: SharedString,
    undo: Option<OnUndo<V>>,
    shown_at: Instant,
    /// How long it stays, when that's set by what it undoes (a send's hold).
    shown_for: Option<Duration>,
}

impl<V> Toast<V> {
    /// How long this one stays.
    fn lifetime(&self) -> Duration {
        match (self.shown_for, &self.undo) {
            (Some(shown_for), _) => shown_for,
            (None, Some(_)) => UNDO_SHOWN_FOR,
            (None, None) => SHOWN_FOR,
        }
    }
}

/// The toast a view is showing, if any.
pub struct Toasts<V> {
    current: Option<Toast<V>>,
    next_id: u64,
}

impl<V> Default for Toasts<V> {
    fn default() -> Self {
        Toasts {
            current: None,
            next_id: 0,
        }
    }
}

/// A toast just shown: wait `after`, then call [`Toasts::expire`] with `id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shown {
    pub id: u64,
    pub after: Duration,
}

impl<V> Toasts<V> {
    /// Show `text` from `now`, replacing any toast showing; it stays `shown_for` when
    /// that's given (Undo only works that long), else as long as its kind does.
    pub fn show_for(
        &mut self,
        text: impl Into<SharedString>,
        undo: Option<OnUndo<V>>,
        shown_for: Option<Duration>,
        now: Instant,
    ) -> Shown {
        self.next_id += 1;
        let toast = Toast {
            id: self.next_id,
            text: text.into(),
            undo,
            shown_at: now,
            shown_for,
        };
        let shown = Shown {
            id: toast.id,
            after: toast.lifetime(),
        };
        self.current = Some(toast);
        shown
    }

    /// The toast `id`'s time may be up at `now`: it goes if it's still showing and its
    /// time is up. Returns whether it went.
    pub fn expire(&mut self, id: u64, now: Instant) -> bool {
        let due = self.current.as_ref().is_some_and(|t| {
            t.id == id && now.saturating_duration_since(t.shown_at) >= t.lifetime()
        });
        if due {
            self.current = None;
        }
        due
    }

    /// Undo (the button or ⌘Z): the showing toast's undo, closing it. `None` when
    /// there's nothing to undo, or when the toast is `covered` (by a panel or a
    /// question) so you can't see what you'd undo; the toast stays then.
    pub fn take_undo(&mut self, covered: bool) -> Option<OnUndo<V>> {
        if covered {
            return None;
        }
        let undo = self.current.as_ref()?.undo.clone()?;
        self.current = None;
        Some(undo)
    }

    /// Which toast is showing, for [`Self::take_back`].
    pub fn id(&self) -> Option<u64> {
        self.current.as_ref().map(|t| t.id)
    }

    /// What the toast `id` says or offers isn't so any more: it goes, if it's still showing.
    pub fn take_back(&mut self, id: u64) {
        self.current.take_if(|t| t.id == id);
    }

    /// The toast showing, as words and whether it offers Undo.
    pub fn showing(&self) -> Option<(SharedString, bool)> {
        let t = self.current.as_ref()?;
        Some((t.text.clone(), t.undo.is_some()))
    }
}

/// The toast `id` ([`Toasts::id`]): `text`, then Undo when `on_undo` is given, `with_keys` and
/// its shortcut. A raised surface like a menu's, announced politely to screen readers, the same words again too.
/// With `rows`, no more of them are shown. While something is `carried` it can be let go on what's under the toast.
pub fn toast(
    id: u64,
    text: SharedString,
    carried: bool,
    on_undo: Option<impl Fn(&ClickEvent, &mut Window, &mut App) + 'static>,
    with_keys: bool,
    rows: Option<usize>,
    t: &Theme,
) -> impl IntoElement {
    let c = t.colors;
    let chip = div()
        .id(ElementId::NamedInteger("toast".into(), id))
        .debug_selector(|| "toast".into())
        .role(Role::Status);
    say::politely(chip, text.clone())
        .min_w_0()
        .flex()
        .items_center()
        .gap(Theme::space(3))
        .px(Theme::space(3))
        .py(px(8.0))
        .rounded(px(t.radius.md))
        .border_1()
        .border_color(c.line)
        .bg(c.panel)
        .text_color(c.text)
        .text_size(px(t.size.body))
        .shadow_lg()
        .when(!carried, |d| d.occlude())
        .child(
            div()
                .debug_selector(|| "toast-words".into())
                .min_w_0()
                .when_some(rows, |d, rows| d.line_clamp(rows).text_ellipsis())
                .child(text),
        )
        .when_some(on_undo, |d, on_undo| {
            d.child(
                div()
                    .id("toast-undo")
                    .debug_selector(|| "toast-undo".into())
                    .role(Role::Button)
                    .aria_label("Undo")
                    .map(reachable)
                    .map(say::quiet)
                    .px(px(2.0))
                    .rounded(px(t.radius.xs))
                    .font_weight(FontWeight::SEMIBOLD)
                    .flex_none()
                    .text_color(c.accent_text)
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .focus_visible(|s| s.underline())
                    .on_click(on_undo)
                    .child("Undo"),
            )
            .children(with_keys.then(|| {
                tooltip::framed_keys(
                    shortcut::label(crate::keys::UNDO.shown()).into(),
                    (c.line, c.muted),
                    t,
                )
            }))
        })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui::{Render, TestAppContext};

    use super::*;
    use crate::a11y_tree;

    struct View;

    fn undo(ran: Rc<Cell<bool>>) -> OnUndo<View> {
        Rc::new(move |_, _, _| ran.set(true))
    }

    struct Chip;

    impl Render for Chip {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let undo = |_: &ClickEvent, _: &mut Window, _: &mut App| {};
            let t = Theme::load(true);
            div().child(toast(
                1,
                "Muted #general".into(),
                false,
                Some(undo),
                true,
                None,
                &t,
            ))
        }
    }

    #[gpui::test]
    fn its_words_are_said_and_its_button_isnt(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Chip);
        let tree = a11y_tree::tree(cx);
        assert!(tree.has("Button", "Undo"));
        assert_eq!(tree.said(), [("Polite", "Muted #general")]);
    }

    #[test]
    fn a_toast_goes_once_its_time_is_up_and_not_before() {
        let mut toasts = Toasts::<View>::default();
        let t0 = Instant::now();
        let shown = toasts.show_for("Muted #general", None, None, t0);
        assert_eq!(shown.after, SHOWN_FOR);
        assert!(!toasts.expire(shown.id, t0 + SHOWN_FOR - Duration::from_millis(1)));
        assert!(toasts.showing().is_some());
        assert!(toasts.expire(shown.id, t0 + SHOWN_FOR));
        assert!(toasts.showing().is_none());
    }

    #[test]
    fn one_with_undo_stays_longer() {
        let mut toasts = Toasts::<View>::default();
        let t0 = Instant::now();
        let shown = toasts.show_for("Muted #general", Some(undo(Rc::default())), None, t0);
        assert_eq!(shown.after, UNDO_SHOWN_FOR);
        assert!(UNDO_SHOWN_FOR > SHOWN_FOR);
        assert!(!toasts.expire(shown.id, t0 + SHOWN_FOR));
        assert!(toasts.expire(shown.id, t0 + UNDO_SHOWN_FOR));
    }

    #[test]
    fn one_whose_undo_has_a_deadline_goes_at_it() {
        let mut toasts = Toasts::<View>::default();
        let t0 = Instant::now();
        let hold = Duration::from_secs(10);
        let shown = toasts.show_for("Sending", Some(undo(Rc::default())), Some(hold), t0);
        assert_eq!(shown.after, hold);
        assert!(!toasts.expire(shown.id, t0 + UNDO_SHOWN_FOR));
        assert!(toasts.expire(shown.id, t0 + hold));
    }

    #[test]
    fn a_newer_toast_is_not_closed_by_the_older_ones_timer() {
        let mut toasts = Toasts::<View>::default();
        let t0 = Instant::now();
        let old = toasts.show_for("Muted #general", None, None, t0);
        let new = toasts.show_for("Unmuted #general", None, None, t0 + Duration::from_secs(3));
        assert!(!toasts.expire(old.id, t0 + SHOWN_FOR));
        assert_eq!(
            toasts.showing().map(|s| s.0),
            Some("Unmuted #general".into())
        );
        assert!(toasts.expire(new.id, t0 + Duration::from_secs(3) + SHOWN_FOR));
    }

    #[test]
    fn undo_hands_over_the_action_once_and_closes_the_toast() {
        let mut toasts = Toasts::<View>::default();
        let ran = Rc::new(Cell::new(false));
        toasts.show_for(
            "Muted #general",
            Some(undo(ran.clone())),
            None,
            Instant::now(),
        );
        assert_eq!(toasts.showing(), Some(("Muted #general".into(), true)));
        assert!(toasts.take_undo(false).is_some());
        assert!(toasts.showing().is_none());
        assert!(toasts.take_undo(false).is_none(), "only once");
    }

    #[test]
    fn a_covered_toast_is_not_undone() {
        let mut toasts = Toasts::<View>::default();
        toasts.show_for(
            "Muted #general",
            Some(undo(Rc::default())),
            None,
            Instant::now(),
        );
        assert!(toasts.take_undo(true).is_none(), "a panel covers it");
        assert_eq!(toasts.showing(), Some(("Muted #general".into(), true)));
        assert!(
            toasts.take_undo(false).is_some(),
            "once it's in sight again"
        );
    }

    #[test]
    fn a_toast_without_undo_ignores_undo() {
        let mut toasts = Toasts::<View>::default();
        toasts.show_for("Copied", None, None, Instant::now());
        assert!(toasts.take_undo(false).is_none());
        assert!(toasts.showing().is_some(), "it stays until its time is up");
    }
}
