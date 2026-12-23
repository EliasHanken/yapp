//! Which item an open menu's keys are on, kept as the item itself (its action): items come
//! and go while a menu is open (a scheduled message is sent, a channel gets something to
//! mark as read), and what's lit must never become another one by that.

use std::any::Any;
use std::cell::Cell;
use std::rc::Rc;

use super::Entry;
use super::model::MenuModel;

/// The entries of one draw, as far as the keys need them.
pub(super) struct Rows<A> {
    /// What each does; none for the way back, a line or words.
    pub(super) actions: Vec<Option<A>>,
    pub(super) choosable: Vec<bool>,
    /// Whether it opens a page.
    pub(super) opens: Vec<bool>,
}

impl<A: Clone> Rows<A> {
    pub(super) fn of(entries: &[Entry<A>]) -> Self {
        let actions = entries.iter().map(|e| match e {
            Entry::Item(item) => Some(item.action.clone()),
            Entry::Slider(slider) => Some(slider.entered()),
            Entry::Back | Entry::Separator | Entry::Note(..) => None,
        });
        let choosable = entries.iter().map(|e| match e {
            Entry::Item(item) => item.enabled,
            Entry::Back | Entry::Slider(_) => true,
            Entry::Separator | Entry::Note(..) => false,
        });
        let opens = (entries.iter())
            .map(|e| matches!(e, Entry::Item(item) if item.submenu && item.enabled));
        Rows {
            actions: actions.collect(),
            choosable: choosable.collect(),
            opens: opens.collect(),
        }
    }
}

/// The item the keys are on.
pub(super) struct Lit {
    /// Its action, if it has one.
    action: Option<Rc<dyn Any>>,
    /// Where it was drawn last.
    at: Cell<usize>,
}

impl Lit {
    pub(super) fn new<A: Clone + 'static>(at: usize, rows: &Rows<A>) -> Self {
        let action = rows.actions[at].clone();
        Lit {
            action: action.map(|a| Rc::new(a) as Rc<dyn Any>),
            at: Cell::new(at),
        }
    }

    /// Where it is among `rows`: itself, or once it's gone the nearest that can be chosen.
    pub(super) fn among<A: PartialEq + 'static>(&self, rows: &Rows<A>) -> Option<usize> {
        let action = self.action.as_ref().and_then(|a| a.downcast_ref::<A>());
        let is = |i: usize| rows.actions[i].as_ref() == action;
        let (at, n) = (self.at.get(), rows.actions.len());
        let found = match (at < n && is(at), action) {
            (true, _) => Some(at),
            (false, Some(_)) => (0..n).find(|&i| is(i)),
            (false, None) => None,
        };
        let nearest = || {
            let mut near = (at..n).chain((0..at.min(n)).rev());
            near.find(|&i| rows.choosable[i])
        };
        let found = found.or_else(nearest)?;
        self.at.set(found);
        Some(found)
    }
}

/// `change` the highlight, which is on `lit` now, among `rows`.
pub(super) fn change<A: Clone + PartialEq + 'static>(
    lit: &mut Option<Lit>,
    rows: &Rows<A>,
    change: impl FnOnce(&mut MenuModel),
) {
    let mut model = MenuModel::on(lit.as_ref().and_then(|lit| lit.among(rows)));
    change(&mut model);
    *lit = model.highlighted().map(|at| Lit::new(at, rows));
}
