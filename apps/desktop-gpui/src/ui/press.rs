//! What a button's box does as it's pressed: it gets two points smaller all round and a little
//! paler, and comes up again more slowly. Its words or icon stay where they are, and so does
//! what can be clicked.
//!
//! The box is a [`Face`], put in a button with [`Face::of`]: that button paints no fill and no
//! line of its own. By the mouse, Enter and Space alike.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    App, Bounds, DispatchPhase, Div, Element, ElementId, EntityId, FocusHandle, GlobalElementId,
    Hitbox, HitboxBehavior, Hsla, InspectorElementId, InteractiveElement as _, LayoutId,
    MouseButton, MouseDownEvent, MouseUpEvent, ParentElement as _, Pixels, Stateful, Window, px,
    quad, transparent_black,
};

use crate::motion::{self, LET_GO, Moving, PRESS};
use crate::theme::Theme;
use crate::theme::contrast::over;

/// How much smaller on each side, all the way down.
const IN: f32 = 2.0;
/// How much of it shows then.
const PALER: f32 = 0.82;

/// A corner that makes the box's ends half circles.
pub(crate) const ROUND: f32 = 9999.0;

/// A button's box: a fill and a line, or neither until it's pointed at.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Fill {
    pub color: Option<Hsla>,
    pub line: Option<Hsla>,
}

/// What a box filled with `rest` is filled with while it's pointed at: a quiet fill as much
/// more as an empty one gets. What lies over something stays as solid as it is.
pub(crate) fn pointed_fill(rest: Option<Hsla>, t: &Theme) -> Hsla {
    match rest {
        None => t.colors.hover,
        Some(quiet) if quiet.a < 1.0 => quiet.alpha(quiet.a + t.colors.hover.a),
        Some(solid) => over(t.colors.hover, solid).into(),
    }
}

/// The box of a button whose edge is one point wide.
pub(crate) fn face(rest: Fill, round: f32) -> Face {
    Face {
        rest,
        pointed_at: rest,
        round: px(round),
        gives: true,
        pressed: Rc::default(),
    }
}

pub(crate) struct Face {
    rest: Fill,
    pointed_at: Fill,
    round: Pixels,
    gives: bool,
    /// What [`Pressed`] is, once it's drawn, for the button's keys.
    pressed: Rc<RefCell<Option<Kept>>>,
}

/// Kept from one draw to the next.
type Kept = Rc<RefCell<Pressed>>;

impl Face {
    pub(crate) fn pointed_at(mut self, look: Fill) -> Self {
        self.pointed_at = look;
        self
    }

    /// Whether a press does anything: one that can't be used doesn't give.
    pub(crate) fn gives(mut self, gives: bool) -> Self {
        self.gives = gives;
        self
    }

    /// `button` with this as its box. Its first child: the words lie on it.
    pub(crate) fn of(self, button: Stateful<Div>) -> Stateful<Div> {
        if !self.gives {
            return button.child(self);
        }
        let (down, up) = (self.pressed.clone(), self.pressed.clone());
        button
            .capture_key_down(move |press, window, cx| {
                let key = &press.keystroke;
                let it = matches!(key.key.as_str(), "enter" | "space");
                if it && !key.modifiers.modified() {
                    hold(&down, Some(By::Key(window.focused(cx))), cx);
                }
            })
            .capture_key_up(move |_, _, cx| {
                if held_by(&up, |by| matches!(by, By::Key(_))) {
                    hold(&up, None, cx);
                }
            })
            .child(self)
    }
}

/// What holds it down.
#[derive(Clone, PartialEq)]
enum By {
    Mouse,
    /// A key, which comes up elsewhere if the focus goes: then it's let go of.
    Key(Option<FocusHandle>),
}

/// How far down it is.
struct Pressed {
    by: Option<By>,
    down: Moving,
    /// What draws it.
    view: EntityId,
}

/// It's held down by `by` now, or not any more.
fn hold(pressed: &RefCell<Option<Kept>>, by: Option<By>, cx: &mut App) {
    let pressed = pressed.borrow();
    let Some(mut pressed) = pressed.as_ref().map(|kept| kept.borrow_mut()) else {
        return;
    };
    if pressed.by == by {
        return;
    }
    let (to, how) = match by {
        Some(_) => (1.0, PRESS),
        None => (0.0, LET_GO),
    };
    pressed.by = by;
    pressed.down.go(to, how, cx.background_executor().now());
    cx.notify(pressed.view);
}

fn held_by(pressed: &RefCell<Option<Kept>>, by: impl Fn(&By) -> bool) -> bool {
    let pressed = pressed.borrow();
    let pressed = pressed.as_ref();
    pressed.is_some_and(|kept| kept.borrow().by.as_ref().is_some_and(by))
}

impl Element for Face {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some("face".into())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (
            window.request_layout(super::gliding::all_of_it(), [], cx),
            (),
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        inside: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) -> Hitbox {
        // Out over the button's edge, whose place is kept for the keyboard's ring.
        window.insert_hitbox(inside.dilate(px(1.0)), HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(id) = id else { return };
        let now = cx.background_executor().now();
        let view = window.current_view();
        let pressed = window.with_element_state(id, |was: Option<Kept>, _| {
            let new = || {
                Rc::new(RefCell::new(Pressed {
                    by: None,
                    down: Moving::share(0.0, now),
                    view,
                }))
            };
            let pressed = was.unwrap_or_else(new);
            (pressed.clone(), pressed)
        });
        self.pressed.replace(Some(pressed.clone()));
        // The key that held it comes up where the focus went.
        let lost = held_by(
            &self.pressed,
            |by| matches!(by, By::Key(on) if *on != window.focused(cx)),
        );
        if lost || !self.gives {
            hold(&self.pressed, None, cx);
        }
        let down = pressed.borrow().down;
        let down = match cx.reduce_motion() {
            true => 0.0,
            false => {
                if down.moves(now) {
                    window.request_animation_frame();
                }
                down.at(now)
            }
        };
        // As GPUI's own `hover`: not under what's dragged over it, nor where a finger was.
        let pointed_at =
            hitbox.is_hovered(window) && !cx.has_active_drag() && !window.last_input_was_touch();
        let look = match pointed_at {
            true => self.pointed_at,
            false => self.rest,
        };
        #[cfg(test)]
        tests::LIT.set(look != self.rest);
        let shows = motion::between(1.0, PALER, down);
        let (fill, line) = (look.color, look.line);
        if fill.is_some() || line.is_some() {
            let faded = |color: Option<Hsla>| {
                color.map_or(transparent_black(), |color| color.opacity(shows))
            };
            let at = hitbox.bounds.inset(px(IN * down));
            #[cfg(test)]
            tests::SEEN.set(Some(at));
            let most = (at.size.width.min(at.size.height) / 2.0).max(px(0.0));
            let round = self.round - px(IN * down);
            window.paint_quad(quad(
                at,
                round.clamp(px(0.0), most),
                faded(fill),
                px(if line.is_some() { 1.0 } else { 0.0 }),
                faded(line),
                Default::default(),
            ));
        }
        if self.gives {
            listen(&self.pressed, hitbox, window);
        }
    }
}

/// Hears the button go down and come up. It's only for what's drawn: the click is the
/// button's own, and nothing here keeps it waiting.
fn listen(pressed: &Rc<RefCell<Option<Kept>>>, hitbox: &Hitbox, window: &mut Window) {
    let (on, hitbox) = (pressed.clone(), hitbox.clone());
    window.on_mouse_event(move |press: &MouseDownEvent, phase, window, cx| {
        let it = press.button == MouseButton::Left && hitbox.is_hovered(window);
        if phase == DispatchPhase::Bubble && it {
            hold(&on, Some(By::Mouse), cx);
        }
    });
    let on = pressed.clone();
    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
        if phase == DispatchPhase::Capture && held_by(&on, |by| *by == By::Mouse) {
            hold(&on, None, cx);
        }
    });
}

#[cfg(test)]
mod tests;
