//! The Roles page by keyboard: ↑ ↓ through the roles, → opens one and ← goes back to it.
//! ⌘S (Ctrl+S) is the save bar's, for every page that has one.

use gpui::{App, Context, FocusHandle, Focusable as _, KeyBinding, Window, actions};

use super::{Open, RolesPage};
use crate::back_key::GoBack;
use crate::ui::keys_to::{self, KeysTo};

actions!(roles_page, [PreviousRole, NextRole, OpenRole]);

pub(super) const KEY_CONTEXT: &str = "Roles";

pub(in crate::running) fn bind_keys(cx: &mut App) {
    let context = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("up", PreviousRole, context),
        KeyBinding::new("down", NextRole, context),
        KeyBinding::new("right", OpenRole, context),
        KeyBinding::new("left", GoBack, context),
    ]);
}

/// A place on the page for the keys to go to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// The button that makes a new role.
    NewRole,
    /// The role's name, to type over.
    Name,
    Row(Open),
}

impl RolesPage {
    /// Every role in the list, as it's shown: your own, the owner's, the built-in ones.
    fn in_list(&self) -> Vec<Open> {
        let of = |built_in: bool| {
            let roles = self.roles().iter();
            roles
                .filter(move |r| r.built_in.is_some() == built_in)
                .map(|r| Open::Role(r.id))
        };
        of(false).chain([Open::Owner]).chain(of(true)).collect()
    }

    /// Each row in the list is one the keys can go to.
    pub(super) fn keep_rows(&mut self, cx: &App) {
        let listed = self.in_list();
        self.rows.retain(|open, _| listed.contains(open));
        for open in listed {
            self.rows
                .entry(open)
                .or_insert_with(|| cx.focus_handle().tab_stop(true));
        }
    }

    pub(super) fn row(&self, open: Open) -> Option<&FocusHandle> {
        self.rows.get(&open)
    }

    /// The role in the list that has the keys.
    fn row_with_keys(&self, window: &Window) -> Option<Open> {
        let mut rows = self.rows.iter();
        rows.find(|(_, row)| row.is_focused(window))
            .map(|(open, _)| *open)
    }

    /// The next role in the list, or the one before; the first if none has the keys.
    pub(super) fn step(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.is_some() {
            return;
        }
        let listed = self.in_list();
        let at = self.row_with_keys(window);
        let at = at.and_then(|open| listed.iter().position(|o| *o == open));
        let to = match (at, on) {
            (None, _) => 0,
            (Some(at), true) => (at + 1).min(listed.len() - 1),
            (Some(at), false) => at.saturating_sub(1),
        };
        if let Some(row) = self.row(listed[to]) {
            window.focus(row, cx);
        }
    }

    pub(super) fn open_row_with_keys(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.open.is_none()
            && let Some(open) = self.row_with_keys(window)
        {
            self.open_a_role(open, cx);
        }
    }

    /// Give the keys to what should have them by now, if anything.
    pub(super) fn hand_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(to) = self.keys_to.take() else {
            return;
        };
        if to == KeysTo::place(Place::Name) {
            self.name
                .update(cx, |name, cx| name.select_everything(window, cx));
        }
        let name = self.name.focus_handle(cx);
        let find = |place| match place {
            Place::NewRole => Some(self.new_role.clone()),
            Place::Name => Some(name),
            Place::Row(open) => self.row(open).cloned(),
        };
        keys_to::hand(to, &self.focus, find, window, cx);
    }
}
