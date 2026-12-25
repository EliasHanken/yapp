//! The menu's side to the view that owns it, without that view's type.
//!
//! A menu takes about 150 KB of code, and as many kinds of view open one as there are menus.
//! So everything it does is written once for any owner and any action: only [`reach`] and
//! [`Action::of`] are made for each (docs/research/app-size.md).

use std::any::Any;
use std::rc::Rc;

use gpui::{App, Context, Window};

use super::{MenuEvent, MenuState};

/// What an entry does, in the owner's own type. The menu only tells one from another and
/// hands them back.
#[derive(Clone)]
pub(super) struct Action {
    does: Rc<dyn Any>,
    same: fn(&dyn Any, &dyn Any) -> bool,
}

impl Action {
    pub(super) fn of<A: PartialEq + 'static>(does: A) -> Self {
        Action {
            does: Rc::new(does),
            same: |a, b| match (a.downcast_ref::<A>(), b.downcast_ref::<A>()) {
                (Some(a), Some(b)) => a == b,
                _ => false,
            },
        }
    }

    /// As the owner gave it.
    fn given<A: Clone + 'static>(&self) -> A {
        let does = self.does.downcast_ref::<A>();
        does.expect("a menu has actions of one type").clone()
    }
}

impl PartialEq for Action {
    fn eq(&self, other: &Self) -> bool {
        (self.same)(&*self.does, &*other.does)
    }
}

impl MenuEvent<Action> {
    fn given<A: Clone + 'static>(self) -> MenuEvent<A> {
        match self {
            MenuEvent::Chose(action) => MenuEvent::Chose(action.given()),
            MenuEvent::Opened(action) => MenuEvent::Opened(action.given()),
            MenuEvent::Dismissed => MenuEvent::Dismissed,
            MenuEvent::PressedOutside(at) => MenuEvent::PressedOutside(at),
        }
    }
}

/// The view that has the menu open, while something happens to it.
pub(super) trait Owner {
    /// Where it keeps what's open and lit.
    fn state(&mut self) -> &mut MenuState;
    /// Tells it what happened.
    fn tell(&mut self, event: MenuEvent<Action>, window: &mut Window);
    /// It has to be drawn again.
    fn notify(&mut self);
    fn app(&mut self) -> &mut App;
}

/// Calls what it's given with the owner, if that's still there.
pub(super) type Reach =
    Rc<dyn Fn(&mut dyn FnMut(&mut dyn Owner, &mut Window), &mut Window, &mut App)>;

/// How the menu reaches the view of `cx`: `slot` finds the menu's state in it, and `on` hears
/// what happens.
pub(super) fn reach<V: 'static, A: Clone + 'static>(
    slot: impl Fn(&mut V) -> &mut MenuState + 'static,
    on: impl Fn(&mut V, MenuEvent<A>, &mut Window, &mut Context<V>) + 'static,
    cx: &Context<V>,
) -> Reach {
    let view = cx.weak_entity();
    Rc::new(move |act, window, cx| {
        let _ = view.update(cx, |this, cx| {
            let (slot, on) = (&slot, &on);
            act(&mut Reached { this, cx, slot, on }, window)
        });
    })
}

/// What the owner does when something happens.
type Hears<V, A> = dyn Fn(&mut V, MenuEvent<A>, &mut Window, &mut Context<V>);

/// The owner, reached.
struct Reached<'a, 'b, V, A> {
    this: &'a mut V,
    cx: &'a mut Context<'b, V>,
    slot: &'a dyn Fn(&mut V) -> &mut MenuState,
    on: &'a Hears<V, A>,
}

impl<V: 'static, A: Clone + 'static> Owner for Reached<'_, '_, V, A> {
    fn state(&mut self) -> &mut MenuState {
        (self.slot)(self.this)
    }

    fn tell(&mut self, event: MenuEvent<Action>, window: &mut Window) {
        (self.on)(self.this, event.given(), window, self.cx)
    }

    fn notify(&mut self) {
        self.cx.notify()
    }

    fn app(&mut self) -> &mut App {
        self.cx
    }
}
