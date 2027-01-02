//! Settings › About and updates. Updates first (beta slice 3): their state, "Check now" or
//! "Restart to update", when the last check was, and the channel followed. Then which app
//! this is (beta slice 0), with "What's new" to see this version's notes again (beta slice
//! 9), and which server it talks to, so a bug report can say both. Last, the licences of what
//! YAPP is built with (`licences.rs`).

use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use jiff::tz::TimeZone;
use time::OffsetDateTime;
use yapp_client_core::ConnectionState;
use yapp_client_core::updater::Channel;
use yapp_client_core::updater::Platform;
use yapp_client_core::updater::swap::CodeRequirement;

use super::{SettingsEvent, SettingsPanel, helper_text};
use crate::form;
use crate::segmented::{segment, segmented};
use crate::settings::find::Findable as _;
use crate::theme::Theme;
use crate::ui::button::secondary_button;
use crate::ui::note::note;
use crate::ui::problem::problem;
use crate::ui::section_label::section_label;
use crate::update_notice::{meant, restart_button};
use crate::updates::{self, RestartOffer, RestartPress, TAKE_BACK, UpdateAction};

/// This app's release: its version, and its commit when the build named one; on macOS,
/// "unsigned build" when it isn't a signed release.
pub(super) fn app_version() -> String {
    let label =
        yapp_domain::release_label(env!("CARGO_PKG_VERSION"), option_env!("YAPP_BUILD_COMMIT"));
    with_note(
        label,
        updates::signing_note(Platform::this(), &CodeRequirement::of_this_build()),
    )
}

fn with_note(label: String, note: Option<&str>) -> String {
    match note {
        Some(note) => format!("{label}, {note}"),
        None => label,
    }
}

/// The page's lines, a heading and what it says: the app's version, the server's
/// address, and the server's version as it said on connecting (`server_version`), which
/// is kept after a disconnect.
pub(super) fn about_lines(
    app_version: &str,
    server_address: &str,
    server_version: Option<&str>,
    connection: &ConnectionState,
) -> Vec<(&'static str, String)> {
    let online = *connection == ConnectionState::Online;
    let server_version = match (server_version, online) {
        (Some(v), true) => v.to_owned(),
        (Some(v), false) => format!("{v}, when last connected"),
        (None, true) => "Not given: the server is older than this app.".to_owned(),
        (None, false) => "Not known until the app connects.".to_owned(),
    };
    vec![
        ("Version", format!("YAPP {app_version}")),
        ("Server", server_address.to_owned()),
        ("Server version", server_version),
    ]
}

/// When the update server last answered, in `tz`.
fn last_checked(tz: &TimeZone, at: OffsetDateTime) -> String {
    format!("Last checked {}.", super::ai_tools::when(tz, at))
}

impl SettingsPanel {
    pub(super) fn render_about(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let lines = about_lines(
            &app_version(),
            &self.client.server_address(),
            self.client.server_version().as_deref(),
            &self.client.connection(),
        );
        let updates = self.render_updates(cx).into_any_element();
        let licences = self.render_licences(cx);
        let about = lines.into_iter().map(|(heading, text)| {
            div()
                .id(heading)
                .role(Role::Group)
                .aria_label(heading)
                .debug_selector(move || format!("about-{heading}"))
                .findable(heading)
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(section_label(heading, &t))
                .child(note(text, &t).text_color(c.text))
                .when(heading == "Version", |d| {
                    d.child(
                        // In a row, or it's as wide as the page.
                        div().flex().pt(Theme::space(1)).child(
                            secondary_button("whats-new", "What's new", &t)
                                .debug_selector(|| "whats-new".to_owned())
                                .track_focus(&self.whats_new)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    // A click leaves the keys where they were.
                                    window.focus(&this.whats_new, cx);
                                    cx.emit(SettingsEvent::WhatsNew)
                                })),
                        ),
                    )
                })
                .into_any_element()
        });
        let sections = std::iter::once(updates).chain(about).chain([licences]);
        let sections: Vec<AnyElement> = sections.collect();
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .children(form::with_dividers(sections, &t))
    }

    /// The updates section: the state and what to do, the last check, and the channel.
    fn render_updates(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let updates = self.updates.as_ref().map(|u| u.read(cx));
        let line = updates.map_or_else(updates::no_updates_line, |u| u.line());
        let channel = updates.and_then(|u| u.channel());
        let restart_failed = updates.and_then(|u| u.restart_error().map(str::to_owned));
        let checked =
            (updates.and_then(|u| u.checked_at())).map(|at| last_checked(&TimeZone::system(), at));
        let quiet = |text: gpui::SharedString| helper_text(text, &t);
        let restart = (line.action == Some(UpdateAction::Restart))
            .then_some(updates)
            .flatten()
            .map(|u| u.restart_offer(updates::restart_has_to_wait(&self.client)));
        let action = line.action.map(|action| {
            let button = match action {
                UpdateAction::CheckNow => secondary_button("update-check", "Check now", &t),
                UpdateAction::Download => secondary_button("update-download", "Download", &t),
                UpdateAction::Restart => {
                    return restart.map(|o| self.render_restart(o, cx).into_any_element());
                }
            };
            let pressed = cx.listener(move |this, _, _, cx| this.update_action(action, cx));
            Some(button.on_click(pressed).into_any_element())
        });
        let restart_detail = restart.and_then(|o| o.detail);
        let channels = channel.map(|chosen| {
            let choices =
                [(Channel::Stable, "Stable"), (Channel::Beta, "Beta")].map(|(ch, label)| {
                    segment(
                        gpui::SharedString::from(format!("update-channel-{label}")),
                        label,
                        ch == chosen,
                        &t,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.choose_channel(ch, cx)))
                });
            div()
                .flex()
                .flex_col()
                .gap(Theme::space(2))
                .child(section_label("Update channel", &t))
                .child(
                    div()
                        .max_w(px(360.0))
                        .child(segmented("update-channel", "Update channel", &t).children(choices)),
                )
                .child(quiet(
                    "Beta gets new versions first. Kept on this device only.".into(),
                ))
        });
        div()
            .id("updates")
            .role(Role::Group)
            .aria_label("Updates")
            .debug_selector(|| "about-Updates".to_owned())
            .findable("Updates")
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .child(section_label("Updates", &t))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(3))
                    // What a check found is said once it's known.
                    .child(
                        div()
                            .id("update-state")
                            .role(Role::Status)
                            .aria_label(line.text.clone())
                            .flex_1()
                            .min_w_0()
                            .text_color(c.text)
                            .child(line.text),
                    )
                    .children(action.flatten()),
            )
            .children(restart_detail.map(|detail| {
                quiet(detail.into())
                    .id("update-restart-detail")
                    .role(Role::Status)
                    .aria_label(detail)
            }))
            .children(restart_failed.map(|e| problem(e, &t).text_size(px(t.size.small))))
            .children(
                checked.map(|checked| {
                    quiet(checked.into()).debug_selector(|| "about-checked".to_owned())
                }),
            )
            .when_some(channels, |d, channels| d.child(channels))
    }

    fn update_action(&mut self, action: UpdateAction, cx: &mut Context<Self>) {
        match action {
            UpdateAction::CheckNow => {
                if let Some(u) = &self.updates {
                    u.update(cx, |u, _| u.check_now());
                }
            }
            UpdateAction::Download => cx.open_url(updates::DOWNLOAD_PAGE),
            // Its button says what it asks for (`render_restart`).
            UpdateAction::Restart => {}
        }
    }

    /// The restart's button, and the way back where there's one beside it.
    fn render_restart(&self, offer: RestartOffer, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let take_back = offer.may_take_back.then(|| {
            secondary_button("update-cancel", TAKE_BACK, &t)
                .debug_selector(|| "update-cancel".to_owned())
                .on_click(cx.listener(|_, _, _, cx| {
                    cx.emit(SettingsEvent::Restart(RestartPress::TakeBack));
                }))
        });
        let button =
            restart_button("update-restart", offer, &t).when_some(offer.press, |button, press| {
                button.on_click(cx.listener(move |_, click, _, cx| {
                    if meant(press, click) {
                        cx.emit(SettingsEvent::Restart(press));
                    }
                }))
            });
        div()
            .flex()
            .gap(Theme::space(2))
            .child(button)
            .children(take_back)
    }

    fn choose_channel(&mut self, channel: Channel, cx: &mut Context<Self>) {
        if let Some(u) = &self.updates {
            u.update(cx, |u, _| u.set_channel(channel));
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use yapp_client_core::updater::UpdateStatus;

    use super::*;
    use crate::a11y_tree;
    use crate::settings::SettingsTab;
    use crate::settings::tests::panel;
    use crate::updates::testing;

    const SERVER: &str = "https://chat.example.org";

    fn server_version_line(version: Option<&str>, connection: ConnectionState) -> String {
        about_lines("0.0.1", SERVER, version, &connection)
            .into_iter()
            .find(|(heading, _)| *heading == "Server version")
            .map(|(_, text)| text)
            .unwrap()
    }

    #[test]
    fn the_page_names_the_app_and_the_server() {
        let lines = about_lines(
            "0.0.1 (abc1234)",
            SERVER,
            Some("0.0.2"),
            &ConnectionState::Online,
        );
        assert_eq!(
            lines,
            vec![
                ("Version", "YAPP 0.0.1 (abc1234)".to_owned()),
                ("Server", SERVER.to_owned()),
                ("Server version", "0.0.2".to_owned()),
            ]
        );
    }

    #[test]
    fn the_server_version_says_when_it_is_old_or_unknown() {
        assert_eq!(
            server_version_line(
                Some("0.0.2"),
                ConnectionState::Offline { retry_in_ms: 1000 }
            ),
            "0.0.2, when last connected"
        );
        assert_eq!(
            server_version_line(None, ConnectionState::Online),
            "Not given: the server is older than this app."
        );
        assert_eq!(
            server_version_line(None, ConnectionState::Connecting),
            "Not known until the app connects."
        );
    }

    /// Where each section starts, from the top of the page.
    fn top_of(section: &'static str, cx: &mut gpui::VisualTestContext) -> gpui::Pixels {
        cx.debug_bounds(section).expect(section).top()
    }

    #[gpui::test]
    fn updates_come_first_and_say_when_they_were_checked(cx: &mut TestAppContext) {
        cx.update(testing::start);
        let (_view, cx, _rt, _client) = panel(cx, SettingsTab::About);
        assert!(top_of("about-Updates", cx) < top_of("about-Version", cx));
        assert!(top_of("about-Version", cx) < top_of("about-Server", cx));
        assert!(cx.debug_bounds("about-checked").is_none(), "not yet");
        cx.update(|_, cx| testing::say(UpdateStatus::UpToDate, cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("about-checked").is_some());
        let tree = a11y_tree::tree(cx);
        assert!(tree.has("Status", "YAPP is up to date."));
        tree.explains(&[&format!("YAPP {}", app_version())]);
        let notes = tree.with_role("Note").into_iter();
        let mut notes = notes.filter_map(|n| n.label.as_deref());
        assert!(notes.any(|n| n.starts_with("Last checked ")));
    }

    #[gpui::test]
    fn whats_new_is_as_wide_as_its_words_like_other_buttons(cx: &mut TestAppContext) {
        let (_view, cx, _rt, _client) = panel(cx, SettingsTab::About);
        let part = cx.debug_bounds("about-Version").expect("drawn");
        let button = cx.debug_bounds("whats-new").expect("drawn");
        assert_eq!(button.left(), part.left());
        assert!(button.size.width < part.size.width / 2.0, "{button:?}");
    }

    #[test]
    fn the_last_check_is_said_in_your_time() {
        let at = OffsetDateTime::from_unix_timestamp(1_798_030_800).unwrap();
        let checked = last_checked(&TimeZone::UTC, at);
        assert_eq!(checked, "Last checked 23 Dec, 13:00.");
    }

    #[test]
    fn an_unsigned_build_says_so_after_its_version() {
        assert_eq!(
            with_note("0.4.0 (abc1234)".into(), Some("unsigned build")),
            "0.4.0 (abc1234), unsigned build"
        );
        assert_eq!(with_note("0.4.0".into(), None), "0.4.0");
    }

    #[test]
    fn the_app_version_starts_with_the_package_version() {
        assert!(app_version().starts_with(env!("CARGO_PKG_VERSION")));
    }
}
