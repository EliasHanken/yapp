//! The Roles page by keyboard: ↑ ↓ through the roles, → opens one and ← goes back to it.
//! ⌘S (Ctrl+S) is the save bar's, for every page that has one.

use gpui::{App, Context, FocusHandle, Focusable as _, KeyBinding, Window, actions};

use super::{Open, RolesPage};

actions!(roles_page, [PreviousRole, NextRole, OpenRole, AllRoles]);

pub(super) const KEY_CONTEXT: &str = "Roles";

pub(in crate::settings) fn bind_keys(cx: &mut App) {
    let context = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("up", PreviousRole, context),
        KeyBinding::new("down", NextRole, context),
        KeyBinding::new("right", OpenRole, context),
        KeyBinding::new("left", AllRoles, context),
    ]);
}

/// Where the keys go once the page is drawn anew: what had them went with the old one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Keys {
    Page,
    /// The page too, if they were in it: what was open went by itself, and you may be
    /// typing somewhere else.
    Stay,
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
        let to = match self.keys_to.take() {
            None => return,
            Some(Keys::Stay) if !self.focus.contains_focused(window, cx) => return,
            Some(Keys::Page | Keys::Stay) => self.focus.clone(),
            Some(Keys::NewRole) => self.new_role.clone(),
            Some(Keys::Name) => {
                self.name
                    .update(cx, |name, cx| name.select_everything(window, cx));
                self.name.focus_handle(cx)
            }
            Some(Keys::Row(open)) => self.row(open).unwrap_or(&self.focus).clone(),
        };
        window.focus(&to, cx);
    }
}
