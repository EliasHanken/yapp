//! Escape with the keys in one of the window's fields. A field takes the key for itself, and
//! most have nothing to leave: the window closes then, as it does from a button. In what's
//! open over the page, the emoji picker, it's that one's.

use gpui::{App, Context, Entity, Focusable as _, Stateful, Window, prelude::*};

use super::Paged;
use crate::emoji_picker::PICKER_CONTEXT;
use crate::text_input::{Escape, TextInput};

type Div = Stateful<gpui::Div>;

/// `window`, leaving its fields on Escape: a search drops what's typed first.
pub(super) fn leaves_fields<V: Paged>(window: Div, cx: &mut Context<V>) -> Div {
    window.capture_action(cx.listener(|this: &mut V, _: &Escape, window, cx| {
        if window
            .context_stack()
            .iter()
            .any(|c| c.contains(PICKER_CONTEXT))
        {
            return;
        }
        cx.stop_propagation();
        match typed_search(this, window, cx) {
            Some(search) => search.update(cx, |field, cx| field.set_text("", cx)),
            None => V::dismiss(cx),
        }
    }))
}

/// The search that has the keys, if something is typed in it.
fn typed_search<V: Paged>(view: &V, window: &Window, cx: &App) -> Option<Entity<TextInput>> {
    [Some(&view.frame().finder.input), view.search()]
        .into_iter()
        .flatten()
        .find(|field| {
            field.focus_handle(cx).is_focused(window) && !field.read(cx).text().is_empty()
        })
        .cloned()
}

#[cfg(test)]
pub(crate) mod testing {
    use std::cell::Cell;
    use std::collections::HashSet;

    use gpui::VisualTestContext;

    use crate::a11y_tree;

    /// Walks what's on screen with Tab and presses Escape in each field: their names, and
    /// those from which `closed` didn't count one more.
    pub(crate) fn escape_from_each_field(
        cx: &mut VisualTestContext,
        closed: &Cell<usize>,
    ) -> (Vec<String>, Vec<String>) {
        let (mut fields, mut kept) = (Vec::new(), Vec::new());
        let mut passed = HashSet::new();
        loop {
            cx.simulate_keystrokes("tab");
            let tree = a11y_tree::tree(cx);
            let Some(key) = tree.focus.clone().filter(|key| passed.insert(key.clone())) else {
                return (fields, kept);
            };
            let on = tree.nodes.iter().find(|n| n.key == key);
            let Some(field) = on.filter(|n| n.role.ends_with("Input")) else {
                continue;
            };
            let name = field.label.clone().unwrap_or_default();
            let before = closed.get();
            cx.simulate_keystrokes("escape");
            cx.run_until_parked();
            if closed.get() != before + 1 {
                kept.push(name.clone());
            }
            fields.push(name);
        }
    }
}
