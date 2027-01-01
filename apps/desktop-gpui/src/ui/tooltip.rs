//! The hint that appears while the pointer rests on a control: what it does and, if it
//! has one, its shortcut. An inverted chip (the `toast` colours), so it reads apart
//! from the page in both themes. Use it on every control that shows only an icon.

use gpui::{
    AnyView, App, AppContext as _, Context, Div, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Window, div, px,
};

use crate::theme::Theme;
use crate::ui::shortcut;

/// Longer words than this go on to another line.
pub(crate) const WIDEST: f32 = 340.0;

pub struct Tooltip {
    text: SharedString,
    /// The shortcut in words ("⌘K").
    keys: Option<SharedString>,
    theme: Theme,
}

impl Tooltip {
    /// What `.tooltip(..)` takes: builds the tooltip view when it's shown. `keys` is
    /// the control's shortcut, as GPUI writes key bindings (see [`shortcut`]).
    pub fn with_keys(
        text: impl Into<SharedString>,
        keys: Option<&str>,
        theme: Theme,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        let text = text.into();
        let keys: Option<SharedString> = keys.map(|k| shortcut::label(k).into());
        move |_, cx| {
            let (text, keys) = (text.clone(), keys.clone());
            cx.new(|_| Tooltip { text, keys, theme }).into()
        }
    }

    /// A tooltip with words only.
    pub fn builder(
        text: impl Into<SharedString>,
        theme: Theme,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        Self::with_keys(text, None, theme)
    }
}

/// A shortcut drawn as a small framed hint ("⌘Z"), its frame and its words in these colours.
pub fn framed_keys(
    keys: SharedString,
    (frame, words): (Hsla, Hsla),
    t: &Theme,
) -> impl IntoElement {
    let shown = keys.clone();
    div()
        .debug_selector(move || format!("keys: {shown}"))
        .flex_none()
        .px(px(4.0))
        .rounded(px(t.radius.xs))
        .border_1()
        .border_color(frame)
        .text_size(px(t.size.caption))
        .text_color(words)
        .child(keys)
}

/// The chip a hint is written on.
pub(crate) fn chip(t: &Theme) -> Div {
    let c = t.colors;
    div()
        .debug_selector(|| "tooltip".into())
        .flex()
        .px(Theme::space(2))
        .py(px(4.0))
        .rounded(px(t.radius.sm))
        .bg(c.toast)
        .text_size(px(t.size.small))
        .font_weight(FontWeight::MEDIUM)
        .text_color(c.toast_text)
        .shadow_md()
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        chip(&t)
            .items_center()
            .gap(Theme::space(2))
            .child(
                div()
                    .debug_selector(|| format!("tooltip: {}", self.text))
                    .min_w_0()
                    .max_w(px(WIDEST))
                    .child(self.text.clone()),
            )
            .children((self.keys.clone()).map(|keys| {
                let on_chip = (t.colors.toast_line, t.colors.toast_muted);
                framed_keys(keys, on_chip, &t)
            }))
    }
}
