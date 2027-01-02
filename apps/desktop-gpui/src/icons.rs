//! The app's icons: Lucide SVGs (assets/icons, ISC/MIT), compiled into the binary and
//! served to GPUI as assets. GPUI paints an SVG as a mask, so an icon takes the colour
//! it's given.

use std::borrow::Cow;

use gpui::{AssetSource, Hsla, Result, SharedString, Styled, Svg, px, svg};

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
    HowHard => "gauge",
    Bolt => "bolt",
    Stack => "stack",
    Add => "plus",
    AtSign => "at-sign",
    Actions => "sparkles",
    Info => "info",
    Attach => "paperclip",
    Appearance => "sun-moon",
    Apps => "blocks",
    Ban => "ban",
    Block => "user-x",
    Unblock => "user-check",
    RemovePerson => "user-minus",
    AddFriend => "user-plus",
    Friends => "user-check",
    MakeAdmin => "shield-plus",
    MakeMember => "shield-minus",
    Save => "bookmark",
    Saved => "bookmark-check",
    Pin => "pin",
    BellOff => "bell-off",
    Bell => "bell",
    Unpin => "pin-off",
    Calendar => "calendar",
    Channel => "hash",
    Check => "check",
    FoldCall => "panel-top-close",
    ShowCall => "panel-top-open",
    Fold => "chevron-up",
    Unfold => "chevron-down",
    Up => "arrow-up",
    Disclose => "chevron-right",
    Close => "x",
    Deafen => "headphone-off",
    Delete => "trash-2",
    Devices => "monitor-smartphone",
    Download => "arrow-down-to-line",
    Edit => "pencil",
    Failed => "circle-alert",
    Report => "circle-alert",
    Unsure => "circle-help",
    Tool => "wrench",
    File => "file",
    Invites => "ticket",
    Call => "phone",
    LeaveVoice => "phone-off",
    Listening => "headphones",
    Members => "users",
    TalkAside => "talk-aside",
    Details => "panel-right",
    Sidebar => "panel-left",
    Mic => "mic",
    Play => "play",
    Pause => "pause",
    Stop => "square",
    Muted => "mic-off",
    NewMessage => "message-circle-plus",
    Pending => "clock",
    Limited => "timer",
    PrivateChannel => "lock",
    Place => "map-pin",
    Home => "house",
    Car => "car",
    Food => "utensils",
    Game => "gamepad",
    Trophy => "trophy",
    Book => "book-open",
    Money => "banknote",
    Package => "box",
    Star => "star",
    RateLimits => "gauge",
    Profile => "user",
    React => "smile-plus",
    Emoji => "smile",
    Sticker => "sticker",
    Gif => "gif",
    Reply => "reply",
    Forward => "forward",
    Thread => "messages-square",
    Retry => "rotate-cw",
    PutBack => "rotate-ccw",
    Search => "search",
    Settings => "settings",
    SignOut => "log-out",
    Voice => "volume-2",
    Quieter => "volume-1",
    Silent => "volume-x",
    Sounds => "music",
    NoiseSuppression => "audio-lines",
    Share => "screen-share",
    Terminal => "terminal-window",
    TerminalShared => "terminal-window-solid",
    Sharing => "screen-share-solid",
    StopSharing => "screen-share-off",
    Switch => "arrow-left-right",
    Camera => "video",
    CameraOn => "video-solid",
    Enlarge => "maximize-2",
    Shrink => "minimize-2",
    // One thing with the window to itself, and the rest around it again: corners, where
    // getting larger and smaller in place are arrows.
    FullScreen => "maximize",
    LeaveFullScreen => "minimize",
    Move => "move",
    Tidy => "layout-grid",
    ZoomIn => "zoom-in",
    ZoomOut => "zoom-out",
    StopWatching => "x",
    Show => "eye",
    Hide => "eye-off",
    ShowYourShare => "eye",
    Window => "app-window",
    Screen => "monitor",
    Offline => "wifi-off",
    Previous => "chevron-left",
    OpenExternally => "external-link",
    ShowInFolder => "folder-open",
    Folder => "folder",
    Poll => "chart-no-axes-column",
    More => "ellipsis",
    Bold => "bold",
    Strike => "strikethrough",
    HeadingOne => "heading-1",
    HeadingTwo => "heading-2",
    HeadingThree => "heading-3",
    Bullets => "list",
    Numbers => "list-ordered",
    Tasks => "list-todo",
    Quote => "text-quote",
    CodeBlock => "square-code",
    Table => "table",
    Tree => "list-tree",
    Divider => "minus",
    Picture => "image",
    Cut => "scissors",
    Paste => "clipboard-paste",
    Format => "type",
    Italic => "italic",
    Code => "code",
    Link => "link",
    Copy => "copy",
    Message => "message-circle",
    PullRequest => "git-pull-request",
    Issue => "circle-dot",
    Run => "workflow",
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
