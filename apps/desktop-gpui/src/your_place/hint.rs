//! Told once: your friends, your messages and the rest of what's yours are behind your picture.
//! A community's sidebar had them until 0.0.14, so whoever only ever looked there would find
//! nothing in their place.
//!
//! It stands beside your picture, over everything but dialogs, until you press one of its
//! buttons or go to your place. It takes no keys. That it was told is noted as it's first
//! drawn, for this device and whoever signs in on it, so it never comes again, also if the app
//! is closed under it.

use std::path::PathBuf;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Pixels, Role, StatefulInteractiveElement as _, Styled as _, div, px,
};

use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::button::{ghost_button, primary_button};

/// The file in the data folder that says it was told; what's in it means nothing.
const TOLD: &str = "your-place-told";
const TITLE: &str = "Your friends and messages are here";
const MORE: &str =
    "Press your picture for friends, messages, For you, saved messages and Settings.";
const WIDTH: f32 = 288.0;

/// Whether this device has told it, in the data folder; nowhere if there's none.
pub(super) struct Told(Option<PathBuf>);

impl Told {
    pub(super) fn on_this_device() -> Told {
        // Tests have a folder of their own (`Told::in_dir`).
        let dir = (!cfg!(test)).then(crate::bridge::data_dir);
        Told(dir.and_then(Result::ok).map(|dir| dir.join(TOLD)))
    }

    #[cfg(test)]
    pub(super) fn in_dir(dir: &std::path::Path) -> Told {
        Told(Some(dir.join(TOLD)))
    }

    fn was(&self) -> bool {
        self.0.as_ref().is_some_and(|file| file.exists())
    }

    /// If it can't be written it's told again in the next start, which is better than never.
    fn note(&self) {
        if let Some(file) = &self.0
            && let Err(e) = std::fs::write(file, "")
        {
            log::warn!("noting that your place was told of: {e}");
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Hint {
    /// To be told once there's nothing over the window.
    Waits,
    Shown,
    Over,
}

impl Hint {
    pub(super) fn of(told: &Told) -> Hint {
        match told.was() {
            true => Hint::Over,
            false => Hint::Waits,
        }
    }
}

impl Shell {
    /// Before each draw: it comes once you're looking at a community, and goes as you go to
    /// your place, however you do.
    pub(super) fn settle_hint(&mut self) {
        let was = self.yours.hint;
        if was == Hint::Over {
            return;
        }
        let looking = self.window_active && !self.workspaces.is_empty() && !self.covers_hint();
        self.yours.hint = match was {
            _ if self.yours.open => Hint::Over,
            Hint::Waits if looking => Hint::Shown,
            stays => stays,
        };
        if was == Hint::Waits && self.yours.hint != was {
            self.yours.told.note();
        }
    }

    /// What it waits behind: a dialog, the settings, and somebody calling, whose card it would
    /// lie over in a small window.
    fn covers_hint(&self) -> bool {
        self.window_covered()
            || self.settings_page().is_some()
            || !self.client.incoming_calls().is_empty()
    }

    fn has_hint(&self) -> bool {
        self.yours.hint == Hint::Shown && !self.covers_hint()
    }

    /// Where it ends while it's shown, for what else comes beside the rail to go under it.
    pub(crate) fn hint_ends(&self) -> Option<Pixels> {
        self.has_hint().then(|| self.yours.hint_ends.get())
    }

    /// Beside your picture, while it's shown.
    pub(crate) fn render_your_place_hint(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.has_hint() {
            return None;
        }
        let t = self.theme;
        let c = t.colors;
        let show = primary_button("hint-show", "Show me", true, &t)
            .debug_selector(|| "hint-show".into())
            .on_click(cx.listener(|this, _, window, cx| this.open_your_place(window, cx)));
        let close = ghost_button("hint-close", "Got it", &t)
            .debug_selector(|| "hint-close".into())
            .on_click(cx.listener(|this, _, _, cx| {
                this.yours.hint = Hint::Over;
                cx.notify();
            }));
        let words = div()
            .id("your-place-hint")
            .debug_selector(|| "your-place-hint".into())
            .role(Role::Status)
            .aria_label(format!("{TITLE}. {MORE}"))
            .w(px(WIDTH))
            .p(Theme::space(3))
            .flex()
            .flex_col()
            .gap(Theme::space(1))
            .rounded(px(t.radius.lg))
            .border_1()
            .border_color(c.accent)
            .bg(c.panel)
            .shadow_lg()
            .occlude()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(TITLE))
            .child(
                div()
                    .text_size(px(t.size.small))
                    .text_color(c.soft)
                    .child(MORE),
            )
            .child(
                div()
                    .pt(Theme::space(2))
                    .flex()
                    .gap(Theme::space(2))
                    .child(show)
                    .child(close),
            );
        let ends = self.yours.hint_ends.clone();
        Some(
            div()
                .on_children_prepainted(move |at, _, _| {
                    ends.set(at.first().map(|at| at.bottom()).unwrap_or_default());
                })
                .absolute()
                .left(px(t.layout.rail_width) + Theme::space(1))
                .top(Theme::space(2))
                .child(words)
                .into_any_element(),
        )
    }
}
