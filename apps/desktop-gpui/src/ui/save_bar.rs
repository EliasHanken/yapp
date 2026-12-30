//! The bar that appears once something on a page changed: what, with Undo and Save. It
//! goes away with its buttons, so whoever draws it puts the keyboard back on the page.

use gpui::{
    App, ClickEvent, Div, FontWeight, InteractiveElement as _, ParentElement as _, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};

use crate::theme::Theme;
use crate::ui::focus::{reachable, says_disabled};

/// The ids of its Undo and Save.
pub struct SaveBarIds {
    pub undo: &'static str,
    pub save: &'static str,
}

/// `summary` says what changed; while `saving` its buttons are quiet.
pub fn save_bar(
    ids: SaveBarIds,
    summary: String,
    saving: bool,
    on_undo: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_save: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    let radius = t.radius.md;
    let action = |id: &'static str, label: &'static str| -> Stateful<Div> {
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .map(reachable)
            .debug_selector(move || id.to_owned())
            .px(Theme::space(3))
            .py(px(6.0))
            .rounded(px(radius))
            .border_1()
            .border_color(gpui::transparent_black())
            .cursor_pointer()
            .focus_visible(|s| s.border_color(c.focus_ring))
            .when(saving, |d| says_disabled(d).opacity(0.6).cursor_default())
            .child(label)
    };
    div()
        .id("save-bar")
        .role(Role::Status)
        .aria_label(SharedString::from(summary.clone()))
        .flex()
        .items_center()
        .gap(Theme::space(2))
        .pl(Theme::space(4))
        .pr(px(6.0))
        .py(px(6.0))
        .rounded(px(t.radius.xl))
        .bg(c.toast)
        .text_color(c.toast_text)
        .shadow_md()
        .child(div().flex_1().min_w_0().child(summary))
        .child(
            action(ids.undo, "Undo")
                .text_color(c.toast_action)
                .hover(|s| s.bg(c.toast_line))
                .on_click(on_undo),
        )
        .child(
            action(ids.save, if saving { "Saving…" } else { "Save" })
                .bg(c.toast_text)
                .text_color(c.toast)
                .font_weight(FontWeight::SEMIBOLD)
                .hover(|s| s.opacity(0.9))
                .on_click(on_save),
        )
}

#[cfg(test)]
mod tests {
    use gpui::{Context, IntoElement, Render, TestAppContext};

    use super::*;

    struct Bar(bool);

    impl Render for Bar {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let ids = SaveBarIds {
                undo: "undo",
                save: "save",
            };
            let changed = "Not saved yet".to_owned();
            save_bar(
                ids,
                changed,
                self.0,
                |_, _, _| {},
                |_, _, _| {},
                &Theme::load(false),
            )
        }
    }

    #[gpui::test]
    fn while_it_saves_its_buttons_say_they_wait(cx: &mut TestAppContext) {
        for (saving, save) in [(false, "Save"), (true, "Saving…")] {
            let (_, cx) = cx.add_window_view(|_, _| Bar(saving));
            let tree = crate::a11y_tree::tree(cx);
            for name in ["Undo", save] {
                assert_eq!(tree.labelled(name).disabled, saving, "{name}");
            }
        }
    }
}
