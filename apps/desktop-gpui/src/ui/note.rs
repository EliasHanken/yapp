//! A sentence that explains what's on screen: why you're asked, who will see it, what a
//! setting does. Text alone isn't there for a screen reader (GPUI tells assistive technology
//! only about what has a role and a name), so such a sentence is made here: a note of its
//! own, read where it stands. What's inside something that says the sentence in its own name
//! is drawn plainly instead, or it would be read twice.

use std::panic::Location;
use std::sync::Arc;

use gpui::{
    Div, ElementId, InteractiveElement as _, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, div,
};

use crate::theme::Theme;

/// `words`, in the quiet colour. Its id is where it was made and what it says, so give it
/// another (`.id`) where one place may say the same thing twice.
#[track_caller]
pub fn note(words: impl Into<SharedString>, t: &Theme) -> Stateful<Div> {
    let words = words.into();
    let here = Arc::new(ElementId::CodeLocation(*Location::caller()));
    div()
        .id(ElementId::NamedChild(here, words.clone()))
        .role(Role::Note)
        .aria_label(words.clone())
        .text_color(t.colors.muted)
        .child(words)
}

#[cfg(test)]
mod tests {
    use gpui::{Context, IntoElement, Render, TestAppContext, Window};

    use super::*;
    use crate::a11y_tree;

    struct Page;

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(false);
            let lines = ["Everyone sees it.", "You can change it any time."];
            div().children(lines.map(|line| note(line, &t)))
        }
    }

    #[gpui::test]
    fn a_screen_reader_finds_each_sentence(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Page);
        let tree = a11y_tree::tree(cx);
        assert!(tree.has("Note", "Everyone sees it."));
        assert!(tree.has("Note", "You can change it any time."));
    }
}
