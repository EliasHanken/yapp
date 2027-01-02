//! The same hint for whoever goes by keyboard: as the keys reach a control and rest there, as long
//! as the pointer would have to ([`super::wait`]).
//!
//! GPUI's own comes only under the pointer, so this one is drawn by the control itself, over all
//! else. Which control has the keys is asked once they have come to rest: the focused one hears
//! [`Hint`], and its [`Mark`] tells whether it's that one or only has it in it.
//!
//! A screen reader has the control's name already, and hears nothing of this.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    Action as _, AnyView, App, AppContext as _, Bounds, Entity, FocusHandle, Global,
    InteractiveElement as _, IntoElement, MouseDownEvent, MouseMoveEvent, ParentElement as _,
    Pixels, RenderOnce, Styled as _, Subscription, Task, WeakFocusHandle, Window, actions, canvas,
    deferred, div,
};

use super::{By, QUICK, Side, Up, wait};

actions!(hints, [Hint]);

/// Over menus and dialogs, as GPUI's own are.
const OVER_ALL: usize = usize::MAX;

/// Which one is up, and what hears the keys for it.
struct ByKeys {
    shown: Option<Shown>,
    /// Until the keys have rested.
    _rests: Option<Task<()>>,
    _hears: Subscription,
}

impl Global for ByKeys {}

struct Shown {
    mark: WeakFocusHandle,
    control: WeakFocusHandle,
    up: Entity<Up>,
    /// Where the control is, as last drawn.
    at: Rc<Cell<Bounds<Pixels>>>,
}

impl Shown {
    /// It's there as long as its control has the keys, and they are what's used.
    fn is_there(&self, window: &Window, cx: &App) -> bool {
        let has_keys = (window.focused(cx)).is_some_and(|focused| self.control == focused);
        has_keys && window.last_input_was_keyboard() && window.is_window_active()
    }
}

/// In a control with a hint: tells where that is and whether it has the keys, and draws the hint.
#[derive(IntoElement, Clone, Default)]
pub(super) struct Mark {
    /// Where its control is.
    pub(super) at: Rc<Cell<Bounds<Pixels>>>,
    /// Its own, which nothing ever goes to: whoever has this one in it has the mark.
    its: Rc<RefCell<Option<FocusHandle>>>,
}

impl Mark {
    /// Its control, or something in that, has the keys, and they rest there.
    pub(super) fn show(
        &self,
        side: Side,
        build: impl FnOnce(&mut Window, &mut App) -> AnyView,
        window: &mut Window,
        cx: &mut App,
    ) {
        let mark = self.its.borrow().clone();
        let mark = mark.filter(|mark| mark.within_focused(window, cx));
        let (Some(mark), Some(control)) = (mark, window.focused(cx)) else {
            // It's something in it. What's around may have a hint for that.
            return cx.propagate();
        };
        let at = Rc::new(Cell::new(self.at.get()));
        let by = By {
            control: at.clone(),
            side,
            pointer: None,
        };
        let hint = build(window, cx);
        let up = cx.new(|cx| Up::new(hint, Some(by), cx));
        cx.global_mut::<ByKeys>().shown = Some(Shown {
            mark: mark.downgrade(),
            control: control.downgrade(),
            up,
            at,
        });
        window.refresh();
    }
}

impl RenderOnce for Mark {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        hear_keys(cx);
        let mark = window.use_keyed_state("hint-mark", cx, |_, cx| cx.focus_handle());
        let mark = mark.read(cx).clone();
        *self.its.borrow_mut() = Some(mark.clone());
        let shown = cx.global::<ByKeys>().shown.as_ref();
        let shown = shown.filter(|shown| shown.mark == mark && shown.is_there(window, cx));
        let (up, drawn) = shown
            .map(|shown| (shown.up.clone(), shown.at.clone()))
            .unzip();
        let (at, is_up) = (self.at, up.is_some());
        let tells = canvas(
            move |bounds, _, _| {
                at.set(bounds);
                drawn.inspect(|drawn| drawn.set(bounds));
            },
            move |_, _, window, _| {
                if is_up {
                    window.on_mouse_event(|_: &MouseMoveEvent, _, window, cx| _ = hide(window, cx));
                    window.on_mouse_event(|_: &MouseDownEvent, _, window, cx| _ = hide(window, cx));
                }
            },
        );
        div()
            .absolute()
            .inset_0()
            .child(tells.size_full())
            .child(div().absolute().size_0().track_focus(&mark))
            .children(up.map(|up| deferred(up).with_priority(OVER_ALL)))
    }
}

/// Takes the one that's up away: whether one was there.
fn hide(window: &mut Window, cx: &mut App) -> bool {
    let Some(shown) = cx.global_mut::<ByKeys>().shown.take() else {
        return false;
    };
    window.refresh();
    shown.is_there(window, cx)
}

/// From the first control with a hint on: each key takes away the one that's up, and where it
/// takes the keys to, they rest.
fn hear_keys(cx: &mut App) {
    if cx.has_global::<ByKeys>() {
        return;
    }
    let hears = cx.intercept_keystrokes(|event, window, cx| {
        let wait = wait();
        let key = &event.keystroke;
        if hide(window, cx) && key.key == "escape" && !key.modifiers.modified() {
            return cx.stop_propagation();
        }
        let (here, before) = (window.window_handle(), window.focused(cx));
        let before = before.map(|before| before.downgrade());
        let rests = cx.spawn(async move |cx| {
            cx.background_executor().timer(wait).await;
            let _ = here.update(cx, |_, window, cx| {
                let now = window.focused(cx);
                let same = match (&before, &now) {
                    (Some(before), Some(now)) => before == now,
                    (before, now) => before.is_none() && now.is_none(),
                };
                if same {
                    // Typed or pressed: whoever does that has read it.
                    QUICK.set(Default::default());
                } else if window.last_input_was_keyboard() {
                    window.dispatch_action(Hint.boxed_clone(), cx);
                }
            });
        });
        cx.global_mut::<ByKeys>()._rests = Some(rests);
    });
    cx.set_global(ByKeys {
        shown: None,
        _rests: None,
        _hears: hears,
    });
}
