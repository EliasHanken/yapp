//! The hint that appears while the pointer rests on a control: what it does and, if it
//! has one, its shortcut. An inverted chip (the `toast` colours), so it reads apart
//! from the page in both themes. Use it on every control that shows only an icon.
//!
//! [`Tips::tip`] puts it on a control. The first waits until the pointer has rested there, so
//! nothing comes up on the way past; while one is up, or just went, the next is there at once.
//! It stands beside its control, not at the pointer, where it would lie over the next one.
//! It doesn't move (`docs/design/motion.md`). By keyboard it comes as the keys rest on the
//! control (`by_keys.rs`).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use gpui::{
    AnyView, App, AppContext as _, AvailableSpace, Bounds, Context, Div, FontWeight, Hsla,
    InteractiveElement as _, IntoElement, ParentElement, Pixels, Point, Render, SharedString, Size,
    StatefulInteractiveElement, Styled as _, Window, canvas, div, point, px,
};

use crate::theme::Theme;
use crate::ui::shortcut;

mod by_keys;
#[cfg(test)]
mod tests;

use self::by_keys::{Hint, Mark};

/// The pointer rests this long on a control before the first one.
pub(crate) const FIRST_AFTER: Duration = Duration::from_millis(450);
/// This long after one went, the next is still there at once.
pub(crate) const NEXT_WITHIN: Duration = Duration::from_millis(350);

/// Between it and its control.
const GAP: Pixels = px(6.0);
/// Between it and the window's edges.
const EDGE: Pixels = px(8.0);
/// The rail is this wide. Its buttons stand one under the other.
const RAIL: Pixels = px(64.0);

thread_local! {
    /// Held by each hint that's up, and for [`NEXT_WITHIN`] after it went. An element says how
    /// long to wait as it's made, where neither the window nor the app is at hand.
    static QUICK: RefCell<Weak<()>> = const { RefCell::new(Weak::new()) };
}

/// What the ones that are up hold, if any is or just was.
fn quick() -> Option<Rc<()>> {
    QUICK.with_borrow(Weak::upgrade)
}

fn wait() -> Duration {
    match quick() {
        Some(_) => Duration::ZERO,
        None => FIRST_AFTER,
    }
}

/// On which side of its control a hint stands.
#[derive(Clone, Copy, PartialEq)]
enum Side {
    /// Under it, or over it where there's no room.
    Under,
    /// For what has others right under it: the rows of a list.
    Beside,
}

/// Puts a hint on a control.
pub(crate) trait Tips: StatefulInteractiveElement + ParentElement {
    /// Under it, or over it at the window's foot. In the rail it's beside it.
    fn tip(self, build: impl Fn(&mut Window, &mut App) -> AnyView + 'static) -> Self {
        on(self, Side::Under, build)
    }

    /// Beside a row, whose neighbours are right over and under it.
    fn tip_beside(self, build: impl Fn(&mut Window, &mut App) -> AnyView + 'static) -> Self {
        on(self, Side::Beside, build)
    }

    /// For what finds its place itself.
    fn tip_in_place(self, build: impl Fn(&mut Window, &mut App) -> AnyView + 'static) -> Self {
        shows(self, move |window, cx| (build(window, cx), None))
    }
}

impl<E: StatefulInteractiveElement + ParentElement> Tips for E {}

fn on<E: StatefulInteractiveElement + ParentElement>(
    control: E,
    side: Side,
    build: impl Fn(&mut Window, &mut App) -> AnyView + 'static,
) -> E {
    let (mark, build) = (Mark::default(), Rc::new(build));
    let (by_keys, its) = (mark.clone(), build.clone());
    let at = mark.at.clone();
    let control = control.child(mark).on_action(move |_: &Hint, window, cx| {
        by_keys.show(side, |window, cx| its(window, cx), window, cx)
    });
    shows(control, move |window, cx| {
        let by = By {
            control: at.clone(),
            side,
            pointer: Some(window.mouse_position().x),
        };
        (build(window, cx), Some(by))
    })
}

#[expect(clippy::disallowed_methods, reason = "the one place that may")]
fn shows<E: StatefulInteractiveElement>(
    control: E,
    build: impl Fn(&mut Window, &mut App) -> (AnyView, Option<By>) + 'static,
) -> E {
    control
        .tooltip_show_delay(wait())
        .tooltip(move |window, cx| {
            let (hint, by) = build(window, cx);
            cx.new(|cx| Up::new(hint, by, cx)).into()
        })
        // Whoever pressed it has read it: what's under the pointer then waits again.
        .capture_any_mouse_down(|_, _, _| QUICK.set(Weak::new()))
}

/// Where a hint belongs.
#[derive(Clone)]
struct By {
    control: Rc<Cell<Bounds<Pixels>>>,
    side: Side,
    /// Where the pointer was as it came up, if that's what brought it.
    pointer: Option<Pixels>,
}

impl By {
    /// Where a hint of this size stands in a window of that size.
    fn place(&self, hint: Size<Pixels>, window: Size<Pixels>) -> Point<Pixels> {
        let c = self.control.get();
        let within = |at: Pixels, its: Pixels, all: Pixels| at.min(all - EDGE - its).max(EDGE);
        let level = within(c.center().y - hint.height / 2.0, hint.height, window.height);
        if self.side == Side::Beside || c.right() <= RAIL {
            let (after, before) = (c.right() + GAP, c.left() - GAP - hint.width);
            if after + hint.width + EDGE <= window.width {
                return point(after, level);
            }
            if before >= EDGE {
                return point(before, level);
            }
        }
        // Of something wide it's at the pointer, or where it begins, not in the far middle.
        let middle = match c.size.width > hint.width {
            true => (self.pointer.unwrap_or(c.left()))
                .max(c.left() + hint.width / 2.0)
                .min(c.right() - hint.width / 2.0),
            false => c.center().x,
        };
        let left = within(middle - hint.width / 2.0, hint.width, window.width);
        let (under, over) = (c.bottom() + GAP, c.top() - GAP - hint.height);
        let top = match under + hint.height + EDGE <= window.height || over < EDGE {
            true => within(under, hint.height, window.height),
            false => over,
        };
        point(left, top)
    }
}

/// A hint that's up.
struct Up {
    hint: AnyView,
    by: Option<By>,
    /// See [`QUICK`].
    held: Option<Rc<()>>,
}

impl Up {
    fn new(hint: AnyView, by: Option<By>, cx: &mut Context<Self>) -> Self {
        let held = quick().unwrap_or_default();
        QUICK.set(Rc::downgrade(&held));
        // Its control went, and it with it.
        cx.on_release(|up, cx| up.goes(cx)).detach();
        Up {
            hint,
            by,
            held: Some(held),
        }
    }

    fn goes(&mut self, cx: &mut App) {
        if let Some(held) = self.held.take() {
            went(held, cx);
        }
    }
}

/// One went that held this. Once it's too late for the next to come at once, all controls are
/// drawn again, as each was told then how long it waits.
fn went(held: Rc<()>, cx: &mut App) {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(NEXT_WITHIN).await;
        let last = Rc::into_inner(held).is_some();
        if last && quick().is_none() {
            cx.update(|cx| cx.refresh_windows());
        }
    })
    .detach();
}

impl Render for Up {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // GPUI makes it once more as it goes, doesn't draw that, and keeps it until something
        // else is drawn.
        let drawn = Rc::new(Cell::new(false));
        let (is_drawn, up) = (drawn.clone(), cx.weak_entity());
        cx.defer(move |cx| {
            if !is_drawn.get() {
                let _ = up.update(cx, |up, cx| up.goes(cx));
            }
        });
        let (hint, by) = (self.hint.clone(), self.by.clone());
        canvas(
            move |here, window, cx| {
                drawn.set(true);
                let mut hint = hint.into_any_element();
                let its = hint.layout_as_root(AvailableSpace::min_size(), window, cx);
                let at = by.map_or(here.origin, |by| by.place(its, window.viewport_size()));
                hint.prepaint_at(at, window, cx);
                hint
            },
            |_, mut hint, window, cx| hint.paint(window, cx),
        )
        .size_0()
    }
}

/// Longer words than this go on to another line.
pub(crate) const WIDEST: f32 = 340.0;

pub struct Tooltip {
    text: SharedString,
    /// The shortcut in words ("⌘K").
    keys: Option<SharedString>,
    theme: Theme,
}

impl Tooltip {
    /// What [`Tips::tip`] takes: builds the tooltip view when it's shown. `keys` is
    /// the control's shortcut, as GPUI writes key bindings (see [`shortcut`]).
    pub fn with_keys(
        text: impl Into<SharedString>,
        keys: Option<&str>,
        theme: Theme,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        let text = text.into();
        let keys: Option<SharedString> = keys.map(|k| shortcut::label(k).into());
        move |_, cx| {
            let (text, keys) = (text.clone(), keys.clone());
            cx.new(|_| Tooltip { text, keys, theme }).into()
        }
    }

    /// A tooltip with words only.
    pub fn builder(
        text: impl Into<SharedString>,
        theme: Theme,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        Self::with_keys(text, None, theme)
    }
}

/// A shortcut drawn as a small framed hint ("⌘Z"), its frame and its words in these colours.
pub fn framed_keys(
    keys: SharedString,
    (frame, words): (Hsla, Hsla),
    t: &Theme,
) -> impl IntoElement {
    let shown = keys.clone();
    div()
        .debug_selector(move || format!("keys: {shown}"))
        .flex_none()
        .px(px(4.0))
        .rounded(px(t.radius.xs))
        .border_1()
        .border_color(frame)
        .text_size(px(t.size.caption))
        .text_color(words)
        .child(keys)
}

/// The chip a hint is written on.
pub(crate) fn chip(t: &Theme) -> Div {
    let c = t.colors;
    div()
        .debug_selector(|| "tooltip".into())
        .flex()
        .px(Theme::space(2))
        .py(px(4.0))
        .rounded(px(t.radius.sm))
        .bg(c.toast)
        .text_size(px(t.size.small))
        .font_weight(FontWeight::MEDIUM)
        .text_color(c.toast_text)
        .shadow_md()
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        chip(&t)
            .items_center()
            .gap(Theme::space(2))
            .child(
                div()
                    .debug_selector(|| format!("tooltip: {}", self.text))
                    .min_w_0()
                    .max_w(px(WIDEST))
                    .child(self.text.clone()),
            )
            .children((self.keys.clone()).map(|keys| {
                let on_chip = (t.colors.toast_line, t.colors.toast_muted);
                framed_keys(keys, on_chip, &t)
            }))
    }
}
