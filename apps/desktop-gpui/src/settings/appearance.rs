//! Appearance for this device (#149): light, dark or the system's, applied at once. A
//! preview of a few messages on top shows the look (the page re-themes with the app),
//! and each theme is a small drawn tile of the app in its colours.

use gpui::{
    Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use yapp_client_core::{Appearance, LooksShown};
use yapp_domain::{ProfileColour, Tone};

use super::check::Check;
use super::{SettingsPanel, choice_card, helper_text, preview_frame};
use crate::appearance;
use crate::avatar::Paint;
use crate::errors;
use crate::segmented::{segment, segmented};
use crate::settings::find::Findable as _;
use crate::theme::Theme;
use crate::tone;
use crate::ui::focus::reachable;
use crate::ui::problem::problem;
use crate::ui::section_label::section_label;

pub(super) const SHOW_BANNERS: &str = "Show banners";
pub(super) const SHOW_COLOURS: &str = "Show community colours";

/// What each choice is called here, and what it does.
fn choice_text(choice: Appearance) -> (&'static str, &'static str) {
    match choice {
        Appearance::System => (
            "System",
            "Light or dark as your computer is set, changing when it does.",
        ),
        Appearance::Light => ("Light", "Always light, whatever your computer is set to."),
        Appearance::Dark => ("Dark", "Always dark, whatever your computer is set to."),
    }
}

/// Which halves of a theme's tile are drawn dark, left then right: the System tile is
/// half light, half dark.
fn tile_halves(choice: Appearance) -> [bool; 2] {
    match choice {
        Appearance::System => [false, true],
        Appearance::Light => [false, false],
        Appearance::Dark => [true, true],
    }
}

/// The preview's messages: who, their colour, when, and what they said.
const SAMPLE: [(&str, ProfileColour, &str, &str); 3] = [
    (
        "Mira",
        ProfileColour::Blue,
        "18:02",
        "Anyone up for a game tonight?",
    ),
    (
        "Jonas",
        ProfileColour::Amber,
        "18:03",
        "I'm in after dinner. Voice at eight?",
    ),
    (
        "Mira",
        ProfileColour::Blue,
        "18:03",
        "Perfect, see you in the lounge.",
    ),
];

/// A few messages as the chat draws them, in `t`'s colours.
fn preview(t: &Theme) -> impl IntoElement + use<> {
    let c = t.colors;
    let face = |name: &str, colour: ProfileColour| {
        let size = t.layout.avatar_size;
        div()
            .flex_none()
            .size(px(size))
            .rounded(px(crate::avatar::corner(size)))
            .bg(Paint::chosen(Some(colour)).map_or(c.raised, Paint::fill))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(crate::avatar::initials_size(size)))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(gpui::white())
            .child(crate::avatar::initials(name))
    };
    preview_frame("appearance-preview", "Preview of messages", t)
        .bg(c.bg)
        .children(SAMPLE.map(|(name, colour, time, text)| {
            div()
                .flex()
                .gap(Theme::space(3))
                .child(face(name, colour))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap(Theme::space(2))
                                .child(
                                    div()
                                        .text_size(px(t.size.body))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(name),
                                )
                                .child(
                                    div()
                                        .text_size(px(t.size.caption))
                                        .text_color(c.muted)
                                        .child(time),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(t.size.body))
                                .text_color(c.text)
                                .child(text),
                        ),
                )
        }))
}

/// `drawn` with the tile's own corners where it's at the tile's left or right end: GPUI clips
/// children to a rectangle, not to round corners.
fn in_the_corners(drawn: Div, [left, right]: [bool; 2], t: &Theme) -> Div {
    // Inside the 1 px border.
    let round = px(t.radius.md - 1.0);
    drawn
        .when(left, |d| d.rounded_l(round))
        .when(right, |d| d.rounded_r(round))
}

/// A small drawing of the app in a theme's colours, half and half for System.
fn tile_art(choice: Appearance, t: &Theme) -> Div {
    let half = |dark: bool, [left, right]: [bool; 2]| {
        let c = Theme::load(dark).colors;
        let sidebar = div().w(px(18.0)).h_full().bg(c.sidebar);
        in_the_corners(div(), [left, right], t)
            .flex_1()
            .h_full()
            .flex()
            .bg(c.bg)
            .child(in_the_corners(sidebar, [left, false], t))
            .child(
                div()
                    .flex_1()
                    .p(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(div().h(px(5.0)).w(px(40.0)).rounded_full().bg(c.text))
                    .child(div().h(px(5.0)).w(px(28.0)).rounded_full().bg(c.muted))
                    .child(div().h(px(5.0)).w(px(34.0)).rounded_full().bg(c.accent)),
            )
    };
    let [left, right] = tile_halves(choice);
    let alike = left == right;
    div()
        .h(px(56.0))
        .w_full()
        .rounded(px(t.radius.md))
        .border_1()
        .border_color(t.colors.line)
        .overflow_hidden()
        .flex()
        .child(half(left, [true, alike]))
        .when(!alike, |d| d.child(half(right, [false, true])))
}

impl SettingsPanel {
    /// Show `choice` everywhere now, and keep it for this device.
    fn choose_appearance(&mut self, choice: Appearance, cx: &mut Context<Self>) {
        // First the look, so the change is immediate; the shell re-themes this panel.
        appearance::choose(choice, cx);
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_appearance(choice).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.appearance_result = match done {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some(errors::user_message(&e, "this device")),
                    Err(e) => Some(format!("Couldn't save that: {e}")),
                };
                cx.notify();
            });
        }));
    }

    /// Choose how lively YAPP is for you on this device; `None` goes by the workspace.
    fn choose_tone(&mut self, tone: Option<Tone>, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_own_tone(tone).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.appearance_result = match done {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some(errors::user_message(&e, "this device")),
                    Err(e) => Some(format!("Couldn't save that: {e}")),
                };
                // The messages behind this follow too.
                cx.refresh_windows();
            });
        }));
    }

    /// See how workspaces look this way from now on, the list behind this too.
    fn show_looks(&mut self, change: impl FnOnce(&mut LooksShown), cx: &mut Context<Self>) {
        let mut shown = self.client.looks_shown();
        change(&mut shown);
        let kept = self.client.set_looks_shown(shown);
        self.appearance_result = kept.err().map(|e| errors::user_message(&e, "this device"));
        cx.refresh_windows();
    }

    /// What you see of the looks people give their workspaces.
    fn render_looks_shown(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let shown = self.client.looks_shown();
        let banners = Check {
            id: "show-banners",
            label: SHOW_BANNERS,
            detail: "The picture some have under their name in the channel list.",
            checked: !shown.hides_banners,
            enabled: true,
        };
        let colours = Check {
            id: "show-community-colours",
            label: SHOW_COLOURS,
            detail: "A little of the workspace's colour on its open channel.",
            checked: !shown.hides_colours,
            enabled: true,
        };
        choice_card(&t)
            .child(section_label("How workspaces look", &t))
            .child(self.check_row(
                banners,
                |this, on, cx| this.show_looks(|shown| shown.hides_banners = !on, cx),
                cx,
            ))
            .child(self.check_row(
                colours,
                |this, on, cx| this.show_looks(|shown| shown.hides_colours = !on, cx),
                cx,
            ))
            .child(helper_text("Kept on this device only.", &t))
    }

    fn render_own_tone(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let own = self.client.own_tone();
        let by_place = segment("own-tone-by-place", "By workspace", own.is_none(), &t)
            .on_click(cx.listener(|this, _, _, cx| this.choose_tone(None, cx)));
        let choices = tone::segments("own-tone-choice", own, &t).map(|(tone, segment)| {
            segment.on_click(cx.listener(move |this, _, _, cx| this.choose_tone(Some(tone), cx)))
        });
        let says = match own {
            Some(tone) => tone::words(tone).1,
            None => "Each workspace has its own, and conversations are Mixed.",
        };
        choice_card(&t)
            .findable("Tone")
            .child(section_label("Tone", &t))
            .child(
                segmented("own-tone", "Tone", &t)
                    .child(by_place)
                    .children(choices),
            )
            .child(helper_text(format!("{says} Kept on this device only."), &t))
    }

    pub(super) fn render_appearance(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let current = appearance::chosen(cx);
        let tiles = Appearance::ALL.map(|choice| {
            let (label, _) = choice_text(choice);
            let chosen = choice == current;
            div()
                .id(SharedString::from(format!("appearance-{label}")))
                .role(Role::RadioButton)
                .aria_label(label)
                .aria_toggled(chosen.into())
                .map(reachable)
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(Theme::space(2))
                .p(Theme::space(2))
                .rounded(px(t.radius.lg))
                .border_2()
                .border_color(if chosen { c.text } else { c.line })
                .bg(c.panel)
                .when(chosen, |d| d.takes_found_keys())
                .cursor_pointer()
                .hover(|s| s.bg(c.hover))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .on_click(cx.listener(move |this, _, _, cx| this.choose_appearance(choice, cx)))
                .child(tile_art(choice, &t))
                .child(
                    div()
                        .text_size(px(t.size.small))
                        .when(chosen, |d| d.font_weight(FontWeight::SEMIBOLD))
                        .child(label),
                )
        });
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .child(preview(&t))
            .child(
                choice_card(&t)
                    .findable("Theme")
                    .child(section_label("Theme", &t))
                    .child(
                        div()
                            .id("appearance")
                            .role(Role::RadioGroup)
                            .aria_label("Theme")
                            .flex()
                            .gap(Theme::space(2))
                            .children(tiles),
                    )
                    .child(helper_text(
                        format!("{} Kept on this device only.", choice_text(current).1),
                        &t,
                    )),
            )
            .child(self.render_own_tone(cx))
            .child(self.render_looks_shown(cx))
            .children(
                self.appearance_result
                    .clone()
                    .map(|e| problem(e, &t).text_size(px(t.size.small))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_tile_is_drawn_in_its_theme() {
        assert_eq!(tile_halves(Appearance::Light), [false, false]);
        assert_eq!(tile_halves(Appearance::Dark), [true, true]);
        assert_eq!(tile_halves(Appearance::System), [false, true]);
    }

    #[test]
    fn whats_at_a_tiles_end_has_its_round_corners_itself() {
        let t = Theme::load(false);
        let round = Some(px(t.radius.md - 1.0).into());
        for ends in [[true, true], [true, false], [false, true], [false, false]] {
            let mut drawn = in_the_corners(div(), ends, &t);
            let corners = &drawn.style().corner_radii;
            let [left, right] = ends.map(|at_the_end| round.filter(|_| at_the_end));
            assert_eq!(
                [corners.top_left, corners.bottom_left],
                [left; 2],
                "{ends:?}"
            );
            assert_eq!(
                [corners.top_right, corners.bottom_right],
                [right; 2],
                "{ends:?}"
            );
        }
    }
}
