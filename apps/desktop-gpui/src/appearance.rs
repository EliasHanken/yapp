//! Light, dark or the system's (#149): this device's choice, held for the whole app, and
//! the theme it gives a window. A view that keeps a [`Theme`] takes [`theme`] again when
//! [`Chosen`] or the window's appearance changes, or each time it's drawn, as dialogs do.

use gpui::{App, Global, Window, WindowAppearance};
use yapp_client_core::Appearance;

use crate::theme::Theme;

/// The appearance chosen on this device, for every window.
#[derive(Clone, Copy, Default)]
pub struct Chosen(pub Appearance);

impl Global for Chosen {}

/// Make `choice` the app's appearance at once; observers of [`Chosen`] re-theme.
pub fn choose(choice: Appearance, cx: &mut App) {
    cx.set_global(Chosen(choice));
    // On macOS the window frame and title bar follow too; elsewhere this does nothing,
    // and our own colours are the whole of it.
    cx.set_window_appearance(match choice {
        Appearance::System => None,
        Appearance::Light => Some(WindowAppearance::Light),
        Appearance::Dark => Some(WindowAppearance::Dark),
    });
}

/// The appearance chosen on this device (the system's until one is chosen).
pub fn chosen(cx: &App) -> Appearance {
    cx.try_global::<Chosen>().map(|c| c.0).unwrap_or_default()
}

/// The theme for `window` now: the chosen appearance, or the window's when that's the
/// system's.
pub fn theme(window: &Window, cx: &App) -> Theme {
    Theme::load(is_dark(window, cx))
}

/// Whether that theme is the dark one.
pub fn is_dark(window: &Window, cx: &App) -> bool {
    let system_dark = matches!(
        window.appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    );
    chosen(cx).is_dark(system_dark)
}

#[cfg(test)]
mod tests {
    use gpui::{Context, IntoElement, Render, TestAppContext, div};

    use super::*;

    /// Remembers whether the theme it last drew with was dark, re-theming as the
    /// shell does.
    struct Themed {
        dark: bool,
        _chosen: gpui::Subscription,
    }

    impl Themed {
        fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
            Themed {
                dark: is_dark(&theme(window, cx)),
                _chosen: cx.observe_global_in::<Chosen>(window, |this, window, cx| {
                    this.dark = is_dark(&theme(window, cx));
                }),
            }
        }
    }

    impl Render for Themed {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    fn is_dark(theme: &Theme) -> bool {
        theme.colors.bg == Theme::load(true).colors.bg
    }

    #[gpui::test]
    fn a_choice_reaches_open_views_at_once_and_system_follows_the_window(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(Themed::new);
        let system_dark = cx.update(|window, _| {
            matches!(
                window.appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            )
        });
        assert_eq!(view.read_with(cx, |v, _| v.dark), system_dark);
        cx.update(|_, cx| choose(Appearance::Dark, cx));
        assert!(view.read_with(cx, |v, _| v.dark));
        cx.update(|_, cx| choose(Appearance::Light, cx));
        assert!(!view.read_with(cx, |v, _| v.dark));
        cx.update(|_, cx| choose(Appearance::System, cx));
        assert_eq!(view.read_with(cx, |v, _| v.dark), system_dark);
        assert_eq!(cx.update(|_, cx| chosen(cx)), Appearance::System);
    }
}
