//! Screen sharing on this device (M2b slice 3): what it can share, how you choose, and
//! whether its sound can go along. Nothing to
//! set: it reports the platform's abilities as the call engine gives them.

use gpui::{
    AnyElement, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use yapp_client_core::call::{SharePicking, ShareSupport};

use super::{SettingsPanel, helper_text, section};
use crate::form;
use crate::share_sound::{but_ours, no_sound_here};

/// The page's lines: a heading and what it says, for `support` on `os`
/// (`std::env::consts::OS`).
pub(super) fn support_lines(support: &ShareSupport, os: &str) -> Vec<(&'static str, String)> {
    let how = match (&support.picking, os) {
        (SharePicking::Unavailable(why), _) => {
            return vec![("What you can share", why.clone())];
        }
        (SharePicking::System, "macos") => "In macOS's own picker. Sharing in a call needs no \
            Screen Recording permission: only what you pick there is shared. Sending part of \
            your screen to a chat does need it."
            .to_owned(),
        (SharePicking::System, "linux") => {
            "In your desktop's own picker (the screen sharing portal).".to_owned()
        }
        (SharePicking::System, _) => "In the system's own picker.".to_owned(),
        (SharePicking::List, _) => "From YAPP's list of your screens and windows.".to_owned(),
    };
    let sound = match support.system_audio {
        true => format!(
            "Off with every share, until you turn it on: as you pick what to share where \
             that's YAPP's own list, or in the bar at the top while you share. A window's is \
             all its app plays; a whole screen's is all this computer plays, {}.",
            but_ours(os)
        ),
        false => format!(
            "{} Others hear your microphone as usual.",
            no_sound_here(os)
        ),
    };
    vec![
        (
            "What you can share",
            "One window, or a whole screen.".to_owned(),
        ),
        ("How you choose", how),
        (
            "Picture",
            // As the engine sends it (media-livekit's share/encoding.rs).
            "Up to 1080p at 60 frames a second. On a slow connection the frame rate drops \
             first, so text stays sharp."
                .to_owned(),
        ),
        ("Sound", sound),
        (
            "A whole screen",
            match support.leaves_app_out {
                true => "Everything on it is shared, except YAPP's own windows.".to_owned(),
                false => "Everything on it is shared, YAPP's own windows too.".to_owned(),
            },
        ),
    ]
}

impl SettingsPanel {
    pub(super) fn render_sharing(&self) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let lines = support_lines(&self.client.share_support(), std::env::consts::OS);
        let sections: Vec<AnyElement> = lines
            .into_iter()
            .map(|(heading, text)| {
                div()
                    .id(heading)
                    .role(Role::Group)
                    .aria_label(heading)
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_color(c.text)
                            .font_weight(FontWeight::MEDIUM)
                            .child(heading),
                    )
                    .child(helper_text(text, &t))
                    .into_any_element()
            })
            .collect();
        section(&t, "Screen sharing").children(form::with_dividers(sections, &t))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn support(picking: SharePicking) -> ShareSupport {
        ShareSupport {
            picking,
            system_audio: false,
            picker_closes: true,
            leaves_app_out: false,
        }
    }

    fn headings(lines: &[(&'static str, String)]) -> Vec<&'static str> {
        lines.iter().map(|(h, _)| *h).collect()
    }

    fn said<'a>(lines: &'a [(&'static str, String)], heading: &str) -> &'a str {
        let found = lines.iter().find(|(h, _)| *h == heading);
        found.map(|(_, text)| text.as_str()).unwrap_or_default()
    }

    #[test]
    fn macos_shares_through_its_own_picker_without_a_permission() {
        let lines = support_lines(&support(SharePicking::System), "macos");
        assert_eq!(
            headings(&lines),
            [
                "What you can share",
                "How you choose",
                "Picture",
                "Sound",
                "A whole screen"
            ]
        );
        assert_eq!(
            said(&lines, "What you can share"),
            "One window, or a whole screen."
        );
        assert!(said(&lines, "How you choose").starts_with("In macOS's own picker."));
        assert!(said(&lines, "How you choose").contains("no Screen Recording permission"));
    }

    #[test]
    fn the_sound_of_a_share_is_off_until_you_turn_it_on_or_says_why_it_cant_go_along() {
        for (os, why) in [
            ("linux", "on Linux yet"),
            ("windows", "Windows 10 version 2004"),
        ] {
            let lines = support_lines(&support(SharePicking::List), os);
            assert!(said(&lines, "Sound").contains(why), "{lines:?}");
        }
        let later = ShareSupport {
            system_audio: true,
            ..support(SharePicking::List)
        };
        for os in ["macos", "windows"] {
            let lines = support_lines(&later, os);
            let sound = said(&lines, "Sound");
            assert!(sound.starts_with("Off with every share"), "{sound}");
            assert!(sound.ends_with(&format!("{}.", but_ours(os))), "{sound}");
        }
    }

    #[test]
    fn a_whole_screen_says_whether_yapps_own_windows_go_out_with_it() {
        let shown = support(SharePicking::List);
        let left_out = ShareSupport {
            leaves_app_out: true,
            ..shown.clone()
        };
        assert_eq!(
            said(&support_lines(&shown, "linux"), "A whole screen"),
            "Everything on it is shared, YAPP's own windows too."
        );
        assert_eq!(
            said(&support_lines(&left_out, "windows"), "A whole screen"),
            "Everything on it is shared, except YAPP's own windows."
        );
    }

    #[test]
    fn each_platform_says_how_you_choose() {
        let how =
            |picking, os| said(&support_lines(&support(picking), os), "How you choose").to_owned();
        assert_eq!(
            how(SharePicking::List, "windows"),
            "From YAPP's list of your screens and windows."
        );
        assert_eq!(
            how(SharePicking::System, "linux"),
            "In your desktop's own picker (the screen sharing portal)."
        );
    }

    #[test]
    fn a_device_that_cant_share_says_why_and_nothing_else() {
        let lines = support_lines(
            &support(SharePicking::Unavailable(
                "Sharing needs macOS 14.4 or later.".into(),
            )),
            "macos",
        );
        assert_eq!(
            lines,
            [(
                "What you can share",
                "Sharing needs macOS 14.4 or later.".to_owned()
            )]
        );
    }
}
