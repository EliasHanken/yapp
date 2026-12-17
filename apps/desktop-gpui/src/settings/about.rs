//! Settings → About (beta slice 0): which app this is and which server it talks to, so
//! a bug report can say both. Nothing to set.

use gpui::{
    AnyElement, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use yapp_client_core::ConnectionState;

use super::SettingsPanel;
use crate::form;
use crate::theme::Theme;
use crate::ui::section_label::section_label;

/// This app's release: its version, and its commit when the build named one.
pub(super) fn app_version() -> String {
    yapp_domain::release_label(env!("CARGO_PKG_VERSION"), option_env!("YAPP_BUILD_COMMIT"))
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
    pub(super) fn render_about(&self) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let lines = about_lines(
            &app_version(),
            &self.client.server_address(),
            self.client.server_version().as_deref(),
            &self.client.connection(),
        );
        let sections: Vec<AnyElement> = lines
            .into_iter()
            .map(|(heading, text)| {
                div()
                    .id(heading)
                    .role(Role::Group)
                    .aria_label(heading)
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(section_label(heading, &t))
                    .child(div().text_color(c.text).child(text))
                    .into_any_element()
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .children(form::with_dividers(sections, &t))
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
    fn the_app_version_starts_with_the_package_version() {
        assert!(app_version().starts_with(env!("CARGO_PKG_VERSION")));
    }
}
