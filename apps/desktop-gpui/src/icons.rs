//! The app's icons: Lucide SVGs (assets/icons, ISC/MIT), compiled into the binary and
//! served to GPUI as assets. GPUI paints an SVG as a mask, so an icon takes the colour
//! it's given.

use std::borrow::Cow;

use gpui::{
    AnyView, App, AppContext as _, AssetSource, Context, Div, FontWeight, Hsla, InteractiveElement,
    IntoElement, ParentElement, Render, Result, SharedString, Stateful, StatefulInteractiveElement,
    Styled, Svg, Window, div, px, svg,
};

use crate::theme::Theme;

/// Lists every icon once: its name in code and its file in assets/icons.
macro_rules! icons {
    ($($icon:ident => $file:literal,)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Icon {
            $($icon,)*
        }

        impl Icon {
            #[cfg(test)]
            pub const ALL: &[Icon] = &[$(Icon::$icon,)*];

            /// The asset path GPUI loads it by.
            pub fn path(self) -> &'static str {
                match self {
                    $(Icon::$icon => concat!("icons/", $file, ".svg"),)*
                }
            }
        }

        /// The SVG behind an asset path, if it's one of ours.
        fn bundled(path: &str) -> Option<&'static [u8]> {
            match path {
                $(concat!("icons/", $file, ".svg") => {
                    Some(include_bytes!(concat!("../assets/icons/", $file, ".svg")))
                })*
                _ => None,
            }
        }

        const PATHS: &[&str] = &[$(concat!("icons/", $file, ".svg"),)*];
    };
}

icons! {
    Account => "key-round",
    Add => "plus",
    AtSign => "at-sign",
    Attach => "paperclip",
    Appearance => "sun-moon",
    Ban => "ban",
    Block => "user-x",
    Unblock => "user-check",
    RemovePerson => "user-minus",
    MakeAdmin => "shield-plus",
    MakeMember => "shield-minus",
    Save => "bookmark",
    Saved => "bookmark-check",
    Pin => "pin",
    ChannelMuted => "bell-off",
    ChannelUnmuted => "bell",
    Unpin => "pin-off",
    Channel => "hash",
    Check => "check",
    Fold => "chevron-up",
    Unfold => "chevron-down",
    Disclose => "chevron-right",
    Close => "x",
    Deafen => "headphone-off",
    Delete => "trash-2",
    Devices => "monitor-smartphone",
    Download => "arrow-down-to-line",
    Edit => "pencil",
    Failed => "circle-alert",
    File => "file",
    Invites => "ticket",
    Call => "phone",
    LeaveVoice => "phone-off",
    Listening => "headphones",
    Members => "users",
    Mic => "mic",
    Muted => "mic-off",
    NewMessage => "message-circle-plus",
    Pending => "clock",
    Limited => "timer",
    PrivateChannel => "lock",
    RateLimits => "gauge",
    Profile => "user",
    React => "smile-plus",
    Emoji => "smile",
    Sticker => "sticker",
    Gif => "gif",
    Reply => "reply",
    Thread => "messages-square",
    Retry => "rotate-cw",
    Search => "search",
    Send => "send-horizontal",
    Settings => "settings",
    SignOut => "log-out",
    Voice => "volume-2",
    NoiseSuppression => "audio-lines",
    Share => "screen-share",
    StopSharing => "screen-share-off",
    Enlarge => "maximize-2",
    Shrink => "minimize-2",
    StopWatching => "eye-off",
    ShowYourShare => "eye",
    Window => "app-window",
    Screen => "monitor",
}

/// Serves the bundled icons to GPUI (`Application::with_assets`).
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(bundled(path).map(Cow::Borrowed))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(PATHS
            .iter()
            .filter(|p| p.starts_with(path))
            .map(|p| SharedString::new_static(p))
            .collect())
    }
}

/// An icon `size` pixels square, painted in `color`.
pub fn icon(icon: Icon, size: f32, color: Hsla) -> Svg {
    svg()
        .path(icon.path())
        .flex_none()
        .size(px(size))
        .text_color(color)
}

/// An SVG takes its own colour, not its parent's: the button brightens it on hover
/// through this group.
const BUTTON_GROUP: &str = "icon-button";

/// A square button showing only an icon: `label` names it for screen readers and in a
/// tooltip. Quiet until hovered; add `.on_click`.
pub fn icon_button(
    id: impl Into<gpui::ElementId>,
    glyph: Icon,
    label: &'static str,
    t: &Theme,
) -> Stateful<Div> {
    quiet_button(id, glyph, label, t.colors.ink, t)
}

/// An [`icon_button`] for something that removes, bans or ends: its icon turns the
/// danger colour on hover, so a row's quiet icons say which ones bite.
pub fn danger_icon_button(
    id: impl Into<gpui::ElementId>,
    glyph: Icon,
    label: &'static str,
    t: &Theme,
) -> Stateful<Div> {
    quiet_button(id, glyph, label, t.colors.danger, t)
}

/// An icon button whose icon takes `hover` on hover.
fn quiet_button(
    id: impl Into<gpui::ElementId>,
    glyph: Icon,
    label: &'static str,
    hover: Hsla,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label)
        .tab_stop(true)
        .size(px(28.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(t.radius.sm))
        .border_1()
        .border_color(gpui::transparent_black())
        .group(BUTTON_GROUP)
        .hover(|s| s.bg(c.surface_hover))
        .focus_visible(|s| s.border_color(c.focus_ring))
        .cursor_pointer()
        .tooltip(Tooltip::builder(label, *t))
        .child(
            icon(glyph, 16.0, c.ink_muted).group_hover(BUTTON_GROUP, move |s| s.text_color(hover)),
        )
}

/// A small dark label that appears on hover.
pub struct Tooltip {
    text: SharedString,
    theme: Theme,
}

impl Tooltip {
    /// What `.tooltip(..)` takes: builds the tooltip view when it's shown.
    pub fn builder(
        text: impl Into<SharedString>,
        theme: Theme,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        let text = text.into();
        move |_, cx| {
            let text = text.clone();
            cx.new(|_| Tooltip { text, theme }).into()
        }
    }
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        div()
            .px(Theme::space(2))
            .py(px(3.0))
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(c.line)
            .bg(c.surface_rail)
            .text_size(px(t.size.caption))
            .font_weight(FontWeight::MEDIUM)
            .text_color(c.ink)
            .shadow_md()
            .child(self.text.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_bundled_as_an_svg() {
        for icon in Icon::ALL {
            let bytes = Assets.load(icon.path()).unwrap();
            let bytes = bytes.unwrap_or_else(|| panic!("{} is not bundled", icon.path()));
            let text = std::str::from_utf8(&bytes).unwrap();
            assert!(text.contains("<svg") && text.contains("viewBox=\"0 0 24 24\""));
        }
        assert_eq!(Assets.list("icons/").unwrap().len(), Icon::ALL.len());
    }

    #[test]
    fn unknown_paths_are_not_found() {
        assert!(Assets.load("icons/nope.svg").unwrap().is_none());
        assert!(Assets.load("../Cargo.toml").unwrap().is_none());
    }
}
