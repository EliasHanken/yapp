//! Settings › Profile beside the card, on a server with profile extras
//! (`profile_extras.v1`): your status sentence and when it clears, your colour, and
//! whether your card shows your local time; and the chips the card shows from them.

use gpui::{
    Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_domain::{ProfileColour, UserId};
use yapp_protocol::http::ProfileDto;

use super::ProfileEditor;
use crate::avatar::{self, Paint};
use crate::form;
use crate::icons::{Icon, icon};
use crate::settings::find::Findable as _;
use crate::status_sentence;
use crate::theme::Theme;
use crate::ui::focus::reachable;

impl ProfileEditor {
    /// The local-time and here-since chips as others will see them.
    pub(super) fn render_chips(&self, profile: &ProfileDto) -> Option<Div> {
        if !self.has_extras() {
            return None;
        }
        let t = self.theme;
        let now = time::OffsetDateTime::now_utc();
        let name = match profile.user.display_name.is_empty() {
            true => profile.user.username.as_str(),
            false => profile.user.display_name.as_str(),
        };
        let local_time = self.local_time.unwrap_or(self.saved_local_time).then(|| {
            let offset = yapp_client_core::profile_extras::device_utc_offset();
            crate::profile_card::local_time_chip(name, offset.minutes(), now)
        });
        let here_since = profile.here_since.map(crate::profile_card::here_since_chip);
        let chips: Vec<_> = [
            ("editor-local-time", local_time),
            ("editor-here-since", here_since),
        ]
        .into_iter()
        .filter_map(|(id, text)| text.map(|text| crate::profile_card::fact_chip(id, text, &t)))
        .collect();
        (!chips.is_empty()).then(|| div().flex().flex_wrap().gap(px(6.0)).children(chips))
    }

    /// Beside the card: your status sentence and when it clears, your colour, and what
    /// your card shows.
    pub(super) fn render_extras(
        &self,
        profile: &ProfileDto,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if !self.has_extras() {
            return None;
        }
        let t = self.theme;
        let c = t.colors;
        let heading = |text: &'static str| {
            div()
                .text_size(px(t.size.body))
                .font_weight(FontWeight::SEMIBOLD)
                .child(text)
        };
        let typed = self.status.read(cx).text().to_owned();
        let saved_end = self
            .saved_status
            .as_ref()
            .and_then(|s| s.clear_at)
            .filter(|_| self.status_end.is_none() && !typed.trim().is_empty());
        let now = time::OffsetDateTime::now_utc();
        let status = div()
            .id("profile-status")
            .role(Role::Group)
            .aria_label("Status")
            .findable("Status")
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(heading("Status"))
            .child(form::field(
                "What you're up to",
                &self.status,
                &t,
                window,
                cx,
            ))
            .child(status_sentence::counter_label(
                "profile-status-counter",
                &typed,
                &t,
            ))
            .child(div().font_weight(FontWeight::MEDIUM).child("Clear it"))
            .child(status_sentence::end_strip(
                "status-end",
                self.status_end,
                &t,
                cx,
                Self::choose_status_end,
            ))
            .children(
                saved_end
                    .map(|at| status_sentence::clears_note("profile-status-clears", at, now, &t)),
            );
        let chosen = self.shown_colour(profile);
        let swatches = std::iter::once(None)
            .chain(ProfileColour::ALL.into_iter().map(Some))
            .map(|colour| self.render_swatch(profile.user.id, colour, chosen == colour, cx));
        let colour = div()
            .findable("Your colour")
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(heading("Your colour"))
            .child(div().flex().flex_wrap().gap(px(6.0)).children(swatches))
            .child(
                div()
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .child("Your card's band, and your picture when you have none, take it on."),
            );
        let on = self.local_time.unwrap_or(self.saved_local_time);
        let detail = "Shows the time where you are, which tells people roughly where you live.";
        let local_time = div()
            .id("local-time-toggle")
            .findable("Show my local time")
            .debug_selector(|| "local-time-toggle".to_owned())
            .role(Role::CheckBox)
            .aria_label(SharedString::from(format!("Show my local time: {detail}")))
            .aria_toggled(if on {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .map(reachable)
            .flex()
            .items_start()
            .gap(Theme::space(3))
            .px(Theme::space(2))
            .py(px(6.0))
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(gpui::transparent_black())
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_local_time(cx)))
            .child(crate::ui::check_box::check_box(&t, on).mt(px(2.0)))
            .child(
                // `flex_1` and `min_w_0` let the explanation wrap inside the panel.
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().child("Show my local time"))
                    .child(
                        div()
                            .text_size(px(t.size.caption))
                            .text_color(c.muted)
                            .child(detail),
                    ),
            );
        let card = div()
            .flex()
            .flex_col()
            .gap(Theme::space(1))
            .child(heading("On your card"))
            .child(local_time);
        Some(
            div()
                .flex_1()
                .min_w(px(260.0))
                .max_w(px(380.0))
                .flex()
                .flex_col()
                .gap(Theme::space(5))
                .text_size(px(t.size.small))
                .child(status)
                .child(colour)
                .child(card),
        )
    }

    /// One colour to pick (`None`: the app's own, from your id), a ring round the chosen
    /// one, which its name also says.
    fn render_swatch(
        &self,
        me: UserId,
        colour: Option<ProfileColour>,
        chosen: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let name = colour.map_or("None", avatar::colour_name);
        let said = match chosen {
            true => format!("{name}, chosen"),
            false => name.to_owned(),
        };
        let hint = match colour {
            Some(_) => name.to_owned(),
            None => "None: the colour the app picks for you".to_owned(),
        };
        let key = name.to_lowercase();
        let selector = format!("swatch-{key}");
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .role(Role::Button)
            .aria_label(SharedString::from(said))
            .map(reachable)
            .tooltip(crate::ui::tooltip::Tooltip::builder(hint, t))
            .flex_none()
            .p(px(2.0))
            .rounded_full()
            .border_2()
            .border_color(if chosen {
                c.text
            } else {
                gpui::transparent_black()
            })
            .cursor_pointer()
            .focus_visible(|s| s.border_color(c.focus_ring))
            .on_click(cx.listener(move |this, _, _, cx| this.pick_colour(colour, cx)))
            .child(
                div()
                    .size(px(24.0))
                    .rounded_full()
                    .bg(Paint::of(me, colour).fill())
                    .when(colour.is_none(), |d| {
                        // The app's own colour, marked so it doesn't read as one of the eight.
                        d.flex().items_center().justify_center().child(icon(
                            Icon::Profile,
                            12.0,
                            gpui::white(),
                        ))
                    }),
            )
    }
}
