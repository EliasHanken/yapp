//! The selection bar (#165 step d): text selected in a message input (the composer,
//! a thread's, an edit) gets a small bar above it to make it bold, italic, code or a
//! link, the same as ⌘B ⌘I ⌘⇧C ⌘K (Code makes a block over several lines). Its buttons never take the focus, so the selection
//! stays where it is and the keys keep working.

use gpui::{
    Anchor, AnyElement, Context, Div, Entity, Focusable as _, InteractiveElement as _,
    IntoElement as _, MouseButton, ParentElement as _, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window, div, point, px,
};
use yapp_client_core::format::Format;

use crate::icons::Icon;
use crate::keys;
use crate::shell::Shell;
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::ui::icon_button::IconButton;
use crate::ui::menu::floating;

/// The bar's buttons: what each does, its icon, words and keys.
const BUTTONS: [(Format, Icon, &str, &str); 4] = [
    (Format::Bold, Icon::Bold, "Bold", keys::BOLD.shown()),
    (Format::Italic, Icon::Italic, "Italic", keys::ITALIC.shown()),
    (Format::Code, Icon::Code, "Code", keys::CODE.shown()),
    (Format::Link, Icon::Link, "Link", keys::LINK.shown()),
];

/// One of the bar's buttons, formatting what's selected in `input`. Pressing it leaves
/// the focus, and so the selection, in the input: it's no tab stop, and the press
/// doesn't move the focus.
fn format_button(
    (format, glyph, label, keys): (Format, Icon, &'static str, &'static str),
    input: &Entity<TextInput>,
    t: &Theme,
) -> Stateful<Div> {
    let input = input.clone();
    IconButton::new(label, glyph, label)
        .shortcut(keys)
        .build(t)
        .debug_selector(move || label.into())
        .tab_stop(false)
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_click(move |_, _, cx| input.update(cx, |i, cx| i.format(format, cx)))
}

impl Shell {
    /// The message inputs, each of which can be formatted, and those of edits that wait.
    pub(crate) fn message_inputs(&self) -> Vec<Entity<TextInput>> {
        let mut inputs = vec![self.composer.input.clone()];
        inputs.extend(self.thread.as_ref().map(|t| t.composer.input.clone()));
        let edits = self.editing.iter().chain(&self.edits_left);
        inputs.extend(edits.map(|e| e.input.clone()));
        inputs
    }

    /// The message input focused with text selected in it, if one is.
    fn selecting_in(&self, window: &Window, cx: &Context<Self>) -> Option<Entity<TextInput>> {
        self.message_inputs().into_iter().find(|input| {
            input.focus_handle(cx).is_focused(window) && !input.read(cx).selection().is_empty()
        })
    }

    /// The caret or selection moved in `input`: draw again while there's a selection,
    /// and once more when it goes, so the bar follows it.
    pub(crate) fn selection_moved(&mut self, input: &Entity<TextInput>, cx: &mut Context<Self>) {
        let selected = !input.read(cx).selection().is_empty();
        if selected || self.selection_bar {
            cx.notify();
        }
        self.selection_bar = selected;
    }

    /// The bar over the selection in the focused message input, if there is one.
    pub(crate) fn render_selection_bar(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let input = self.selecting_in(window, cx)?;
        let at = input.read(cx).selection_origin()?;
        let t = &self.theme;
        let buttons = BUTTONS.map(|button| format_button(button, &input, t));
        let bar = div()
            .id("selection-bar")
            .occlude()
            .flex()
            .gap(px(2.0))
            .p(px(3.0))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(t.colors.line)
            .bg(t.colors.panel)
            .shadow_lg()
            .children(buttons);
        Some(
            floating(
                bar,
                Anchor::BottomLeft,
                point(px(0.), -Theme::space(1)),
                Some(at),
            )
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, Modifiers, Render, TestAppContext};

    use super::*;
    use crate::rich_text::RichColors;

    struct Host {
        input: Entity<TextInput>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
            let t = Theme::load(false);
            div()
                .size_full()
                .child(self.input.clone())
                .child(format_button(BUTTONS[0], &self.input, &t))
        }
    }

    #[gpui::test]
    fn pressing_bold_formats_the_selection_and_keeps_the_focus(cx: &mut TestAppContext) {
        cx.update(crate::keys::bind_keys);
        let t = Theme::load(false);
        let colors = crate::shell::input_colors(&t);
        let rich = RichColors::of(&t, t.colors.text);
        let (host, cx) = cx.add_window_view(|_, cx| Host {
            input: cx.new(|cx| {
                TextInput::new("Message", colors, cx)
                    .multiline(5)
                    .formatted(rich)
                    .with_text("make it big")
            }),
        });
        let input = host.read_with(cx, |h, _| h.input.clone());
        cx.update(|window, cx| window.focus(&input.focus_handle(cx), cx));
        cx.simulate_keystrokes("shift-left shift-left shift-left");
        cx.run_until_parked();

        let bold = cx.debug_bounds("Bold").expect("drawn");
        cx.simulate_click(bold.center(), Modifiers::none());
        input.read_with(cx, |i, _| assert_eq!(i.text(), "make it **big**"));
        let focused = cx.update(|window, cx| input.focus_handle(cx).is_focused(window));
        assert!(focused, "the input keeps the focus");
        input.read_with(cx, |i, _| assert_eq!(&i.text()[i.selection()], "big"));
    }
}
