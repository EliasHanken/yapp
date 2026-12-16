//! What form views share: labelled fields, Tab / Shift+Tab between them, and the
//! primary button.

use gpui::{
    AnyElement, App, Div, Entity, FocusHandle, Focusable as _, FontWeight, InteractiveElement as _,
    IntoElement, KeyBinding, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, actions, div,
    prelude::FluentBuilder as _, px,
};

use yapp_domain::NewPassword;

use crate::errors;
use crate::icons::{Icon, icon};
use crate::text_input::TextInput;
use crate::theme::Theme;

actions!(yapp_form, [FocusNextField, FocusPrevField]);

/// Add this to a form's `key_context` so Tab moves between its fields.
pub const KEY_CONTEXT: &str = "Form";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", FocusNextField, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-tab", FocusPrevField, Some(KEY_CONTEXT)),
    ]);
}

/// Focus the field `by` places after the focused one (wrapping); the first field when
/// none is focused.
pub fn step_focus(fields: &[Entity<TextInput>], by: isize, window: &mut Window, cx: &mut App) {
    if fields.is_empty() {
        return;
    }
    let next = match fields
        .iter()
        .position(|f| f.focus_handle(cx).is_focused(window))
    {
        Some(current) => (current as isize + by).rem_euclid(fields.len() as isize) as usize,
        None => 0,
    };
    window.focus(&fields[next].focus_handle(cx), cx);
}

/// Tab (`forward`) or Shift+Tab inside a dialog whose root tracks `scope`: to the next
/// or previous control, wrapping round inside the dialog instead of reaching what's
/// behind it.
pub fn step_focus_within(scope: &FocusHandle, forward: bool, window: &mut Window, cx: &mut App) {
    let step = |window: &mut Window, cx: &mut App, ahead: bool| match ahead {
        true => window.focus_next(cx),
        false => window.focus_prev(cx),
    };
    step(window, cx, forward);
    if scope.contains_focused(window, cx) {
        return;
    }
    // Out of the dialog: we were on its last control (its first, going back). Walk back
    // through it to the control before it, then one step on: its first (or last).
    // GPUI has no tab groups to ask instead; each step only moves focus, which is
    // reported once, when the window next draws.
    let mut entered = false;
    for _ in 0..MAX_TAB_STOPS {
        step(window, cx, !forward);
        let inside = scope.contains_focused(window, cx);
        if entered && !inside {
            step(window, cx, forward);
            return;
        }
        entered |= inside;
    }
    // A dialog with no controls, or one this didn't find: keep focus on the dialog.
    window.focus(scope, cx);
}

/// The most tab stops [`step_focus_within`] walks through.
const MAX_TAB_STOPS: usize = 512;

/// A labelled text field. The label also names the input for assistive technology.
pub fn field(
    label: &'static str,
    input: &Entity<TextInput>,
    t: &Theme,
    window: &Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let c = t.colors;
    input.update(cx, |input, cx| input.set_label(label, cx));
    let focused = input.focus_handle(cx).is_focused(window);
    div()
        .flex()
        .flex_col()
        .gap(Theme::space(1))
        .child(
            div()
                .text_size(px(t.size.small))
                .font_weight(FontWeight::MEDIUM)
                .child(label),
        )
        .child(
            // Only the frame: the input inside is the field assistive technology sees.
            div()
                .px(Theme::space(3))
                .py(Theme::space(2))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(if focused { c.focus_ring } else { c.line })
                .bg(c.surface_base)
                .child(input.clone()),
        )
}

/// The form's main action. Add `.on_click`; a disabled button is dimmed (the handler
/// should ignore clicks while busy).
pub fn primary_button(
    id: &'static str,
    label: impl Into<SharedString>,
    enabled: bool,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    let label = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_stop(true)
        .px(Theme::space(4))
        .py(Theme::space(2))
        .rounded(px(t.radius.md))
        .bg(c.accent)
        .text_color(c.surface_base)
        .font_weight(FontWeight::SEMIBOLD)
        .flex()
        .justify_center()
        .when(!enabled, |d| d.opacity(0.6))
        .when(enabled, |d| d.cursor_pointer())
        .child(label)
}

/// A quiet button beside a primary one (Cancel, Close).
pub fn secondary_button(
    id: &'static str,
    label: impl Into<SharedString>,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    let label = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_stop(true)
        .px(Theme::space(4))
        .py(Theme::space(2))
        .rounded(px(t.radius.md))
        .border_1()
        .border_color(c.line)
        .text_color(c.ink)
        .flex()
        .justify_center()
        .cursor_pointer()
        .hover(|s| s.bg(c.surface_hover))
        .focus_visible(|s| s.border_color(c.focus_ring))
        .child(label)
}

/// The button that does something that can't be undone (Delete, Ban, Sign out), in
/// the danger colour.
pub fn danger_button(id: &'static str, label: impl Into<SharedString>, t: &Theme) -> Stateful<Div> {
    let c = t.colors;
    let label = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_stop(true)
        .px(Theme::space(4))
        .py(Theme::space(2))
        .rounded(px(t.radius.md))
        .border_1()
        .border_color(c.danger)
        .bg(c.danger)
        .text_color(c.surface_base)
        .font_weight(FontWeight::SEMIBOLD)
        .flex()
        .justify_center()
        .cursor_pointer()
        .hover(|s| s.opacity(0.9))
        .focus_visible(|s| s.border_color(c.focus_ring))
        .child(label)
}

/// Why `password` can't be chosen as a password (`confirm` is the second entry), checked
/// before asking the server.
pub fn check_new_password(password: &str, confirm: &str) -> Result<(), String> {
    NewPassword::parse(password).map_err(|e| errors::sentence(&e.to_string()))?;
    if password != confirm {
        return Err("The passwords don't match.".into());
    }
    Ok(())
}

/// Why `invite` can't be sent yet: nothing was pasted. Anything else is left to the
/// client, which tells a mistyped invite from one the server turns down.
pub fn check_invite(invite: &str) -> Result<(), String> {
    if invite.trim().is_empty() {
        return Err("Paste the invite link you were sent.".into());
    }
    Ok(())
}

/// A small text button. Its text names it; a symbol (like "×") needs an `.aria_label`.
pub fn link(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    color: gpui::Hsla,
    t: &Theme,
) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_stop(true)
        .text_size(px(t.size.small))
        .text_color(color)
        .cursor_pointer()
        .hover(|s| s.underline())
        .focus_visible(|s| s.underline())
        .child(label)
}

/// One option of a small choice shown as cards side by side (such as Public / Private):
/// an icon, a title and a one-line hint; the chosen one is outlined in the accent.
pub fn choice_card(
    id: &'static str,
    glyph: Icon,
    title: &'static str,
    hint: SharedString,
    chosen: bool,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    let tint = if chosen { c.accent } else { c.ink_muted };
    div()
        .id(id)
        .role(Role::RadioButton)
        .aria_label(title)
        .aria_selected(chosen)
        .tab_stop(true)
        .flex_1()
        .min_w_0()
        .flex()
        .items_start()
        .gap(Theme::space(2))
        .p(Theme::space(3))
        .rounded(px(t.radius.md))
        .border_1()
        .border_color(if chosen { c.accent } else { c.line })
        .when(chosen, |d| d.bg(c.surface_hover))
        .cursor_pointer()
        .hover(|s| s.bg(c.surface_hover))
        .focus_visible(|s| s.border_color(c.focus_ring))
        .child(div().pt(px(1.0)).child(icon(glyph, 16.0, tint)))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .min_w_0()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if chosen { c.ink } else { c.ink_muted })
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(t.size.caption))
                        .text_color(c.ink_muted)
                        .child(hint),
                ),
        )
}

/// The heading of a section in a panel or menu: small capitals, muted.
/// How far an icon button's glyph sits inside its box (a 16 px icon in 28 px).
const ICON_INSET: f32 = 6.0;

/// A dialog's top: its title with its close button (made by the caller, with its click
/// handler) on the right, and an optional line under them across the full width. The
/// button's cross, not its hover box, lines up with the content's right edge.
pub fn dialog_header(
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
    close: Stateful<Div>,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(t.size.title))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.into()),
                )
                .child(close.flex_none().mr(px(-ICON_INSET))),
        )
        .when_some(subtitle, |d, line| {
            d.child(div().text_color(t.colors.ink_muted).child(line))
        })
}

pub fn section_heading(title: impl Into<SharedString>, t: &Theme) -> Div {
    let title: SharedString = title.into();
    div()
        .text_size(px(t.size.caption))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.colors.ink_muted)
        .child(SharedString::from(title.to_uppercase()))
}

/// `sections` with a thin line between each.
pub fn with_dividers(sections: impl IntoIterator<Item = AnyElement>, t: &Theme) -> Vec<AnyElement> {
    let mut out = Vec::new();
    for (i, section) in sections.into_iter().enumerate() {
        if i > 0 {
            out.push(div().h(px(1.0)).bg(t.colors.line).into_any_element());
        }
        out.push(section);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icons::icon_button;
    use gpui::{AppContext as _, Context, Render, TestAppContext, point, size};

    struct Header;

    impl Render for Header {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            div()
                .w(px(360.))
                .debug_selector(|| "content".into())
                .child(dialog_header(
                    "New workspace",
                    Some(
                        "A home for your group, with its own channels and members, and more."
                            .into(),
                    ),
                    icon_button("close", Icon::Close, "Close", &t)
                        .debug_selector(|| "close".into()),
                    &t,
                ))
        }
    }

    struct Fields {
        username: Entity<TextInput>,
    }

    impl Render for Fields {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            div()
                .child(field("Username", &self.username, &t, window, cx))
                .child(primary_button("save", "Save", true, &t))
                .child(secondary_button("cancel", "Cancel", &t))
                .child(link("forgot", "Forgot it?", t.colors.accent, &t))
        }
    }

    fn fields(cx: &mut TestAppContext) -> crate::a11y_tree::A11yTree {
        let (_, cx) = cx.add_window_view(|_, cx| Fields {
            username: cx.new(|cx| {
                let colors = crate::shell::input_colors(&Theme::load(true));
                TextInput::new("ada", colors, cx).with_text("grace")
            }),
        });
        crate::a11y_tree::tree(cx)
    }

    #[gpui::test]
    fn a_field_is_one_text_input_named_by_its_label(cx: &mut TestAppContext) {
        let tree = fields(cx);
        let input = tree.one("TextInput");
        assert_eq!(input.label.as_deref(), Some("Username"));
        assert_eq!(input.value.as_deref(), Some("grace"));
    }

    #[gpui::test]
    fn form_buttons_are_named_by_their_text(cx: &mut TestAppContext) {
        let tree = fields(cx);
        for name in ["Save", "Cancel", "Forgot it?"] {
            assert_eq!(tree.labelled(name).role, "Button");
        }
    }

    #[gpui::test]
    fn a_long_subtitle_wraps_and_keeps_the_close_button_inside(cx: &mut TestAppContext) {
        let cx = cx.add_empty_window();
        let view = cx.new(|_| Header);
        cx.draw(
            point(px(0.), px(0.)),
            size(px(800.), px(400.)),
            move |_, _| view.into_any_element(),
        );

        let content = cx.debug_bounds("content").expect("drawn");
        let close = cx.debug_bounds("close").expect("drawn");
        assert_eq!(
            close.right() - px(ICON_INSET),
            content.right(),
            "the cross ends at the content's edge"
        );
    }

    /// Controls behind a dialog and in it, in tab order: behind, dialog (first, last),
    /// behind.
    struct Trapped {
        scope: FocusHandle,
        first: FocusHandle,
        last: FocusHandle,
        behind: [FocusHandle; 2],
    }

    impl Render for Trapped {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let stop = |id: &'static str, h: &FocusHandle| {
                div().id(id).track_focus(h).w(px(20.)).h(px(20.))
            };
            div()
                .child(stop("behind-0", &self.behind[0]))
                .child(
                    div()
                        .id("dialog")
                        .track_focus(&self.scope)
                        .child(stop("first", &self.first))
                        .child(stop("last", &self.last)),
                )
                .child(stop("behind-1", &self.behind[1]))
        }
    }

    #[gpui::test]
    fn tab_stays_inside_a_dialog(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| Trapped {
            scope: cx.focus_handle(),
            first: cx.focus_handle().tab_stop(true),
            last: cx.focus_handle().tab_stop(true),
            behind: [
                cx.focus_handle().tab_stop(true),
                cx.focus_handle().tab_stop(true),
            ],
        });
        cx.run_until_parked();
        let focused = |cx: &mut gpui::VisualTestContext, pick: fn(&Trapped) -> &FocusHandle| {
            cx.update(|window, cx| pick(view.read(cx)).is_focused(window))
        };
        cx.update(|window, cx| {
            let t = view.read(cx);
            window.focus(&t.last.clone(), cx);
        });
        cx.update(|window, cx| {
            let scope = view.read(cx).scope.clone();
            step_focus_within(&scope, true, window, cx);
        });
        assert!(
            focused(cx, |t| &t.first),
            "Tab from the last wraps to the first"
        );

        cx.update(|window, cx| {
            let scope = view.read(cx).scope.clone();
            step_focus_within(&scope, false, window, cx);
        });
        assert!(
            focused(cx, |t| &t.last),
            "Shift+Tab from the first wraps to the last"
        );

        cx.update(|window, cx| {
            let scope = view.read(cx).scope.clone();
            step_focus_within(&scope, false, window, cx);
        });
        assert!(focused(cx, |t| &t.first), "and inside, it just steps");
    }

    #[test]
    fn a_new_password_is_checked_for_length_and_typos_before_sending() {
        assert_eq!(
            check_new_password("short", "short"),
            Err("Password must be at least 8 characters.".into())
        );
        assert_eq!(
            check_new_password("long enough", "long enuogh"),
            Err("The passwords don't match.".into())
        );
        assert_eq!(check_new_password("long enough", "long enough"), Ok(()));
    }

    #[test]
    fn an_empty_invite_asks_for_the_link_before_sending() {
        assert_eq!(
            check_invite("  "),
            Err("Paste the invite link you were sent.".into())
        );
        assert_eq!(check_invite("yapp_i_abc"), Ok(()));
    }
}
