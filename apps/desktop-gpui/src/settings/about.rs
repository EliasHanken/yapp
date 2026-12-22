//! Settings → About (beta slice 0): which app this is and which server it talks to, so
//! a bug report can say both, with "What's new" to see this version's notes again (beta
//! slice 9); and updates (beta slice 3): their state, "Check now" or "Restart to
//! update", and the channel followed.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::ConnectionState;
use yapp_client_core::updater::Channel;
use yapp_client_core::updater::Platform;
use yapp_client_core::updater::swap::CodeRequirement;

use super::{SettingsEvent, SettingsPanel};
use crate::form;
use crate::segmented::{segment, segmented};
use crate::settings::find::Findable as _;
use crate::theme::Theme;
use crate::ui::button::{primary_button, secondary_button};
use crate::ui::section_label::section_label;
use crate::updates::{self, UpdateAction};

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
        ("YAPP", format!("Version {app_version}")),
        ("Server", server_address.to_owned()),
        ("Server version", server_version),
    ]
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
        let mut sections: Vec<AnyElement> = lines
            .into_iter()
            .map(|(heading, text)| {
                div()
                    .id(heading)
                    .role(Role::Group)
                    .aria_label(heading)
                    .findable(heading)
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(section_label(heading, &t))
                    .child(div().text_color(c.text).child(text))
                    .when(heading == "YAPP", |d| {
                        d.child(div().pt(Theme::space(1)).child(
                            secondary_button("whats-new", "What's new", &t).on_click(
                                cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::WhatsNew)),
                            ),
                        ))
                    })
                    .into_any_element()
            })
            .collect();
        sections.push(self.render_updates(cx).into_any_element());
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .children(form::with_dividers(sections, &t))
    }

    /// The updates section: the state and what to do, and the channel.
    fn render_updates(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let (line, channel, restart_failed) = match &self.updates {
            Some(u) => {
                let u = u.read(cx);
                (u.line(), u.channel(), u.restart_error().map(str::to_owned))
            }
            None => (updates::no_updates_line(), None, None),
        };
        let blocked =
            updates::restart_blocked(self.client.call_state(), &self.client.screen_share());
        let action = line.action.map(|action| {
            let button = match action {
                UpdateAction::CheckNow => secondary_button("update-check", "Check now", &t),
                UpdateAction::Download => secondary_button("update-download", "Download", &t),
                UpdateAction::Restart => {
                    primary_button("update-restart", "Restart to update", blocked.is_none(), &t)
                }
            };
            button.on_click(cx.listener(move |this, _, _, cx| this.update_action(action, cx)))
        });
        let restart_note = (line.action == Some(UpdateAction::Restart))
            .then_some(blocked)
            .flatten();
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
                .child(
                    div()
                        .text_size(px(t.size.small))
                        .text_color(c.muted)
                        .child("Beta gets new versions first. Kept on this device only."),
                )
        });
        div()
            .id("updates")
            .role(Role::Group)
            .aria_label("Updates")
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
                    .child(div().flex_1().min_w_0().text_color(c.text).child(line.text))
                    .children(action),
            )
            .children(restart_note.map(|note| {
                div()
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .child(note)
            }))
            .children(restart_failed.map(|e| {
                div()
                    .text_size(px(t.size.small))
                    .text_color(c.danger)
                    .child(e)
            }))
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
            UpdateAction::Restart => {
                let blocked =
                    updates::restart_blocked(self.client.call_state(), &self.client.screen_share());
                if blocked.is_none() {
                    cx.emit(SettingsEvent::RestartToUpdate);
                }
            }
        }
    }

    fn choose_channel(&mut self, channel: Channel, cx: &mut Context<Self>) {
        if let Some(u) = &self.updates {
            u.update(cx, |u, _| u.set_channel(channel));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                ("YAPP", "Version 0.0.1 (abc1234)".to_owned()),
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
