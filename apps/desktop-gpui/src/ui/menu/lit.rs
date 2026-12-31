//! Which item an open menu's keys are on, kept as the item itself (its action): items come
//! and go while a menu is open (a scheduled message is sent, a channel gets something to
//! mark as read), and what's lit must never become another one by that.

use std::cell::Cell;

use gpui::{Pixels, px};

use super::model::MenuModel;
use super::owner::Action;
use super::slider::Mover;
use super::{Entry, Menu};

/// The entries of one draw, as far as the keys and the pointer need them.
pub(super) struct Rows {
    /// What each does; none for the way back, a line or words.
    pub(super) actions: Vec<Option<Action>>,
    pub(super) choosable: Vec<bool>,
    /// The submenu it opens, if any.
    pub(super) opens: Vec<Option<Submenu>>,
    /// How it's moved, for a slider.
    pub(super) sliders: Vec<Option<Mover>>,
    /// It starts with the way back.
    pub(super) inside: bool,
    /// The row this menu was opened from, in the one before.
    pub(super) opener: Option<usize>,
}

/// What's to know of a submenu before it opens.
pub(super) struct Submenu {
    pub(super) width: Pixels,
    /// Its first choice, if there is one now.
    pub(super) first: Option<Lit>,
}

impl Submenu {
    fn of(menu: &Menu<Action>) -> Self {
        let rows = Rows::of(menu, None);
        let first = rows.choosable.iter().position(|&c| c);
        Submenu {
            width: px(menu.width),
            first: first.map(|i| Lit::new(i, &rows)),
        }
    }
}

impl Rows {
    /// Those of `menu`, opened from row `opener` of the one before.
    pub(super) fn of(menu: &Menu<Action>, opener: Option<usize>) -> Self {
        let entries = &menu.entries;
        let actions = entries.iter().map(|e| match e {
            Entry::Item(item) => Some(item.action.clone()),
            Entry::Slider(slider) => Some(slider.entered()),
            Entry::Back
            | Entry::Separator
            | Entry::Note(..)
            | Entry::Title(..)
            | Entry::Picture(_) => None,
        });
        let choosable = entries.iter().map(|e| match e {
            Entry::Item(item) => item.enabled,
            Entry::Back | Entry::Slider(_) => true,
            Entry::Separator | Entry::Note(..) | Entry::Title(..) | Entry::Picture(_) => false,
        });
        let opens = entries.iter().map(|e| match e {
            Entry::Item(item) if item.enabled => item.submenu.as_deref().map(Submenu::of),
            _ => None,
        });
        let sliders = entries.iter().map(|e| match e {
            Entry::Slider(slider) => Some(slider.mover()),
            _ => None,
        });
        Rows {
            actions: actions.collect(),
            choosable: choosable.collect(),
            opens: opens.collect(),
            sliders: sliders.collect(),
            inside: matches!(entries.first(), Some(Entry::Back)),
            opener,
        }
    }
}

/// The item the keys are on.
#[derive(Clone)]
pub(super) struct Lit {
    /// Its action, if it has one.
    action: Option<Action>,
    /// Where it was drawn last.
    at: Cell<usize>,
}

impl Lit {
    pub(super) fn new(at: usize, rows: &Rows) -> Self {
        Lit {
            action: rows.actions[at].clone(),
            at: Cell::new(at),
        }
    }

    /// Where it is among `rows`, unless it's gone.
    pub(super) fn itself(&self, rows: &Rows) -> Option<usize> {
        let action = &self.action;
        let is = |i: usize| rows.actions[i] == *action;
        let (at, n) = (self.at.get(), rows.actions.len());
        let found = match (at < n && is(at), action) {
            (true, _) => Some(at),
            (false, Some(_)) => (0..n).find(|&i| is(i)),
            (false, None) => None,
        }?;
        self.at.set(found);
        Some(found)
    }

    /// Where it is among `rows`: itself, or once it's gone the nearest that can be chosen.
    pub(super) fn among(&self, rows: &Rows) -> Option<usize> {
        let (at, n) = (self.at.get(), rows.actions.len());
        let nearest = || {
            let mut near = (at..n).chain((0..at.min(n)).rev());
            near.find(|&i| rows.choosable[i])
        };
        let found = self.itself(rows).or_else(nearest)?;
        self.at.set(found);
        Some(found)
    }
}

/// `change` the highlight, which is on `lit` now, among `rows`.
pub(super) fn change(lit: &mut Option<Lit>, rows: &Rows, change: impl FnOnce(&mut MenuModel)) {
    let mut model = MenuModel::on(lit.as_ref().and_then(|lit| lit.among(rows)));
    change(&mut model);
    *lit = model.highlighted().map(|at| Lit::new(at, rows));
}
