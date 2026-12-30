//! A GIF in an edit (M1.5 slice 6): the edited message's GIF can be swapped for another
//! (picked from the GIFs tab), removed, or added to a message without one. The change
//! is sent with the rest of the edit when it's saved.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use yapp_protocol::http::{GifChange, GifDto};

use crate::emoji_picker::EmojiTarget;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::reachable;

/// What an edit does to the message's GIF, and the GIF it had.
#[derive(Debug, Clone, PartialEq)]
pub struct EditGif {
    had: Option<GifDto>,
    change: Change,
}

#[derive(Debug, Clone, PartialEq)]
enum Change {
    Keep,
    Remove,
    Replace { gif: GifDto, query: Option<String> },
}

impl EditGif {
    pub fn new(had: Option<GifDto>) -> Self {
        EditGif {
            had,
            change: Change::Keep,
        }
    }

    /// The GIF the message will have once saved.
    pub fn shown(&self) -> Option<&GifDto> {
        match &self.change {
            Change::Keep => self.had.as_ref(),
            Change::Remove => None,
            Change::Replace { gif, .. } => Some(gif),
        }
    }

    /// Whether the message's own GIF is to be removed.
    pub fn removed(&self) -> bool {
        self.change == Change::Remove
    }

    pub fn replace(&mut self, gif: GifDto, query: Option<String>) {
        self.change = Change::Replace { gif, query };
    }

    /// Take the shown GIF away: the message's own is removed; one only just picked for a
    /// message without a GIF simply goes.
    pub fn remove(&mut self) {
        self.change = match self.had {
            Some(_) => Change::Remove,
            None => Change::Keep,
        };
    }

    /// Back to the GIF the message had.
    pub fn undo(&mut self) {
        self.change = Change::Keep;
    }

    /// What to ask the server for.
    pub fn request(&self) -> GifChange {
        match &self.change {
            Change::Keep => GifChange::Keep,
            Change::Remove => GifChange::Remove,
            Change::Replace { gif, query } => GifChange::Replace {
                gif_id: gif.id.clone(),
                query: query.clone(),
            },
        }
    }
}

impl Shell {
    /// While editing: the GIF the message will have, with ways to swap, remove or add one.
    pub(crate) fn render_edit_gif(&mut self, local_id: i64, cx: &mut Context<Self>) -> AnyElement {
        let Some(edit) = self.editing.as_ref().map(|e| e.gif.clone()) else {
            return div().into_any_element();
        };
        let t = self.theme;
        let c = t.colors;
        let action = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .role(Role::Button)
                .aria_label(label)
                .map(reachable)
                .text_color(c.accent_text)
                .cursor_pointer()
                .hover(|s| s.underline())
                .focus_visible(|s| s.underline())
                .child(label)
        };
        let swap = |label| {
            action("edit-gif-swap", label)
                .on_click(cx.listener(|this, _, window, cx| this.open_picker_for_edit(window, cx)))
        };
        let actions = div()
            .flex()
            .gap(Theme::space(3))
            .text_size(px(t.size.caption))
            .text_color(c.muted);
        let actions = match (edit.shown(), edit.removed()) {
            (Some(_), _) => actions.child(swap("Swap GIF")).child(
                action("edit-gif-remove", "Remove GIF").on_click(
                    cx.listener(|this, _, _, cx| this.change_edit_gif(EditGif::remove, cx)),
                ),
            ),
            (None, true) => {
                actions
                    .child("GIF removed")
                    .child(action("edit-gif-undo", "Undo").on_click(
                        cx.listener(|this, _, _, cx| this.change_edit_gif(EditGif::undo, cx)),
                    ))
            }
            // The edit box's GIF button adds one.
            (None, false) => return div().into_any_element(),
        };
        let shown = edit.shown().map(|g| self.render_gif(g, local_id, cx));
        div()
            // Keep focus in the edit box, so Enter still saves (a click on a row
            // focuses the message list).
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .gap(px(4.0))
            .children(shown)
            .child(actions)
            .into_any_element()
    }

    fn change_edit_gif(&mut self, change: impl FnOnce(&mut EditGif), cx: &mut Context<Self>) {
        if let Some(e) = self.editing.as_mut() {
            change(&mut e.gif);
            e.error = None;
            cx.notify();
        }
    }

    /// A GIF picked for the edit.
    pub(crate) fn edit_gif_picked(
        &mut self,
        gif: GifDto,
        query: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.change_edit_gif(|g| g.replace(gif, query), cx);
    }

    fn open_picker_for_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_gif_picker_for(EmojiTarget::Edit, window, cx);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use yapp_protocol::http::GifFileDto;

    pub(crate) fn gif(id: &str) -> GifDto {
        let file = GifFileDto {
            url: format!("https://media.example.test/{id}"),
            width: 10,
            height: 10,
            size: 1,
        };
        GifDto {
            id: id.into(),
            title: String::new(),
            preview: file.clone(),
            full: file.clone(),
            still: file,
        }
    }

    #[test]
    fn a_message_s_gif_can_be_swapped_removed_and_brought_back() {
        let mut e = EditGif::new(Some(gif("wave")));
        assert_eq!(
            (e.shown(), e.request()),
            (Some(&gif("wave")), GifChange::Keep)
        );
        e.replace(gif("dog"), Some("dog".into()));
        assert_eq!(e.shown(), Some(&gif("dog")));
        assert_eq!(
            e.request(),
            GifChange::Replace {
                gif_id: "dog".into(),
                query: Some("dog".into())
            }
        );
        e.remove();
        assert_eq!((e.shown(), e.removed()), (None, true));
        assert_eq!(e.request(), GifChange::Remove);
        e.undo();
        assert_eq!(
            (e.shown(), e.request()),
            (Some(&gif("wave")), GifChange::Keep)
        );
    }

    #[test]
    fn a_gif_added_to_a_message_without_one_can_be_taken_back() {
        let mut e = EditGif::new(None);
        assert_eq!((e.shown(), e.removed()), (None, false));
        e.replace(gif("dog"), None);
        assert_eq!(e.shown(), Some(&gif("dog")));
        e.remove();
        assert_eq!((e.shown(), e.removed()), (None, false), "nothing to undo");
        assert_eq!(e.request(), GifChange::Keep);
    }
}
