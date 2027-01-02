//! Screen sharing on this device (M2b slice 3): what it can share, how you choose, and
//! whether its sound can go along, as the call engine gives the platform's abilities; and
//! whether YAPP's own windows are in a whole screen, which is yours to set where the system
//! can leave them out. On Windows also whether the graphics chip may encode it.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Role, StatefulInteractiveElement as _, Styled as _, div, px,
};
use yapp_client_core::call::{AppInShare, SharePicking, ShareSupport};

use super::check::Check;
use super::find::{CHIP, HIDE_YAPP, available};
use super::{SettingsPanel, SettingsTab, helper_text, section};
use crate::form;
use crate::paged::find::Findable as _;
use crate::segmented::{segment, segmented};
use crate::share_sound::{but_ours, no_sound_here};
use crate::theme::Theme;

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
    let mut lines = vec![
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
    ];
    // Where they can be left out, the switch says it.
    if !support.leaves_app_out {
        let why = match os {
            "macos" => "Hiding them needs macOS 15.2 or later.",
            "windows" => "Hiding them needs Windows 10 version 2004 or later.",
            "linux" => "Linux has no way to hide them.",
            _ => "They can't be hidden here.",
        };
        lines.push((
            "A whole screen",
            format!("Everything on it is shared, YAPP's own windows too. {why}"),
        ));
    }
    lines
}

/// What the switch covers on `os`, and what it doesn't.
fn hide_detail(os: &str) -> &'static str {
    match os {
        // Windows hides a window from every program or from none (`leave_out.rs`).
        "windows" => {
            "Others don't see your chats or names by accident. Notifications and game windows \
             still show. While you share, your own screenshots are without YAPP too. Goes for \
             your next share, or when you switch what you share."
        }
        _ => {
            "Others don't see your chats or names by accident. Notifications and game windows \
             still show. Goes for your next share, or when you switch what you share."
        }
    }
}

/// Said under the switch while what you share now isn't as it says: `hides` is the choice,
/// `now` how it is.
fn not_yet(hides: bool, now: Option<AppInShare>) -> Option<&'static str> {
    match (hides, now?) {
        (true, AppInShare::Seen) => Some(
            "Others can still see YAPP in what you share now. To hide it, stop and share your \
             screen again.",
        ),
        (false, AppInShare::LeftOut) => Some(
            "YAPP is still hidden in what you share now. To show it, stop and share your screen \
             again.",
        ),
        (true, AppInShare::LeftOut) | (false, AppInShare::Seen) => None,
    }
}

impl SettingsPanel {
    pub(super) fn render_sharing(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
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
            .chain(self.render_hide_yapp(cx))
            .chain(self.render_chip(cx))
            .collect();
        section(&t, "Screen sharing").children(form::with_dividers(sections, &t))
    }

    /// The switch; `None` where the system can't leave YAPP out ([`support_lines`] says so).
    fn render_hide_yapp(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !available(&self.client, SettingsTab::Sharing, HIDE_YAPP) {
            return None;
        }
        let c = self.theme.colors;
        let hides = self.client.hides_app_in_shares();
        let row = self.check_row(
            Check {
                id: "sharing-hide-yapp",
                label: HIDE_YAPP,
                detail: hide_detail(std::env::consts::OS),
                checked: hides,
                enabled: true,
            },
            |this, on, cx| {
                this.client.set_hides_app_in_shares(on);
                cx.notify();
            },
            cx,
        );
        let not_yet = not_yet(hides, self.client.app_in_your_shares()).map(|words| {
            helper_text(words, &self.theme)
                .id("sharing-not-yet")
                .role(Role::Status)
                .aria_label(words)
                .px(Theme::space(2))
                .text_color(c.warning)
        });
        let both = div().flex().flex_col().gap(px(2.0));
        Some(both.child(row).children(not_yet).into_any_element())
    }
}

impl SettingsPanel {
    /// Automatic, or off; `None` where there's no choice.
    fn render_chip(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !available(&self.client, SettingsTab::Sharing, CHIP) {
            return None;
        }
        let t = self.theme;
        let on = self.client.shares_on_chip();
        let choices = [("Automatic", true), ("Off", false)].map(|(label, choice)| {
            segment(
                ("sharing-chip", usize::from(choice)),
                label,
                on == choice,
                &t,
            )
            .debug_selector(move || format!("sharing-chip-{label}"))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.client.set_shares_on_chip(choice);
                cx.notify();
            }))
        });
        let row = div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .findable(CHIP)
            .child(
                div()
                    .text_color(t.colors.text)
                    .font_weight(FontWeight::MEDIUM)
                    .child(CHIP),
            )
            .child(
                div()
                    .max_w(px(360.0))
                    .child(segmented("sharing-chip", CHIP, &t).children(choices)),
            )
            .child(helper_text(CHIP_DETAIL, &t));
        Some(row.into_any_element())
    }
}

/// As the engine does it (media-livekit's share/chip).
const CHIP_DETAIL: &str = "Automatic: a GeForce encodes your shared screen, which takes much less \
    of your processor. Without one, your processor does it, as it always did. Turn it off if others \
    see your screen badly. Off works right away, Automatic from your next share.";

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
    fn a_whole_screen_says_why_yapps_own_windows_go_out_with_it_where_they_cant_be_hidden() {
        let shown = support(SharePicking::List);
        let left_out = ShareSupport {
            leaves_app_out: true,
            ..shown.clone()
        };
        for (os, why) in [
            ("linux", "Linux has no way"),
            ("macos", "macOS 15.2"),
            ("windows", "Windows 10 version 2004"),
        ] {
            let lines = support_lines(&shown, os);
            let said = said(&lines, "A whole screen");
            assert!(said.contains("YAPP's own windows too"), "{said}");
            assert!(said.contains(why), "{said}");
            let lines = support_lines(&left_out, os);
            assert!(!headings(&lines).contains(&"A whole screen"), "the switch");
        }
    }

    #[test]
    fn what_you_share_now_is_said_only_where_it_isnt_as_the_switch_says() {
        use AppInShare::{LeftOut, Seen};
        assert!(not_yet(true, Some(Seen)).is_some_and(|w| w.contains("can still see YAPP")));
        assert!(not_yet(false, Some(LeftOut)).is_some_and(|w| w.contains("still hidden")));
        for (hides, now) in [
            (true, Some(LeftOut)),
            (false, Some(Seen)),
            (true, None),
            (false, None),
        ] {
            assert_eq!(not_yet(hides, now), None);
        }
    }

    /// The switch as a screen reader has it, and what is said under it.
    fn switch(cx: &mut gpui::VisualTestContext) -> (Option<String>, bool) {
        let tree = crate::a11y_tree::tree(cx);
        let boxes = tree.with_role("CheckBox").into_iter();
        let mut its = boxes.filter(|n| n.label.as_ref().is_some_and(|l| l.starts_with(HIDE_YAPP)));
        let said = tree.nodes.iter().any(|n| {
            let label = n.label.as_deref().unwrap_or_default();
            n.role == "Status" && label.starts_with("Others can still see YAPP")
        });
        (its.next().and_then(|n| n.toggled.clone()), said)
    }

    #[gpui::test]
    fn its_on_until_you_turn_it_off_and_says_what_isnt_so_yet(cx: &mut gpui::TestAppContext) {
        use yapp_client_core::call::{ShareStarted, ShareTarget};

        use crate::settings::tests::{everything_on, panel};

        let (view, cx, rt, client) = panel(cx, SettingsTab::Sharing);
        assert_eq!(switch(cx), (None, false), "not where it does nothing");
        everything_on(&view, cx, &rt, &client);
        assert_eq!(switch(cx), (Some("True".into()), false));
        let press = |cx: &mut gpui::VisualTestContext| {
            let at = cx.debug_bounds("sharing-hide-yapp").expect("its row");
            cx.simulate_click(at.center(), gpui::Modifiers::none());
            cx.run_until_parked();
        };
        press(cx);
        assert!(!client.hides_app_in_shares());
        assert_eq!(switch(cx), (Some("False".into()), false));

        let started = ShareStarted {
            shows_this_app: true,
            ..ShareStarted::default()
        };
        client.pretend_sharing(ShareTarget::Screen(1), started);
        press(cx);
        assert!(client.hides_app_in_shares());
        assert_eq!(switch(cx), (Some("True".into()), true), "not in this share");
    }

    #[gpui::test]
    fn the_graphics_chip_is_automatic_until_you_turn_it_off(cx: &mut gpui::TestAppContext) {
        use crate::settings::tests::{everything_on, panel};

        /// Which of the two is chosen, if there's a choice.
        fn chosen(cx: &mut gpui::VisualTestContext) -> Vec<String> {
            let tree = crate::a11y_tree::tree(cx);
            let ours = |label: &str| ["Automatic", "Off"].contains(&label);
            let radios = tree.with_role("RadioButton").into_iter();
            let on = radios.filter(|n| n.toggled.as_deref() == Some("True"));
            on.filter_map(|n| n.label.clone())
                .filter(|label| ours(label))
                .collect()
        }

        let (view, cx, rt, client) = panel(cx, SettingsTab::Sharing);
        assert!(chosen(cx).is_empty(), "not where there's no choice");
        everything_on(&view, cx, &rt, &client);
        assert_eq!(chosen(cx), ["Automatic"]);
        for (label, on) in [("Off", false), ("Automatic", true)] {
            let selector: &'static str = match on {
                true => "sharing-chip-Automatic",
                false => "sharing-chip-Off",
            };
            let at = cx.debug_bounds(selector).expect("its choice");
            cx.simulate_click(at.center(), gpui::Modifiers::none());
            cx.run_until_parked();
            assert_eq!(client.shares_on_chip(), on);
            assert_eq!(chosen(cx), [label]);
        }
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
