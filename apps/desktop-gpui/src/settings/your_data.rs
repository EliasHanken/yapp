//! Settings › Account › Your data (beta slice 7): ask for an export with your password,
//! see it being built (the server says when it's ready, even with Settings closed and
//! opened again), and Download it straight to the Downloads folder, then show it there.

use std::path::{Path, PathBuf};

use gpui::{
    AppContext as _, Context, Entity, FontWeight, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _,
};
use jiff::tz::TimeZone;
use yapp_client_core::{ClientError, ClientEvent, ConnectionState};
use yapp_protocol::account::ExportDto;

use super::{SettingsPanel, section};
use crate::errors;
use crate::form;
use crate::remote::Remote;
use crate::shell::input_colors;
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::note::note;
use crate::ui::problem::problem;

pub(super) struct ExportSection {
    export: Remote<Option<ExportDto>>,
    pub(super) password: Entity<TextInput>,
    /// Asking or downloading.
    busy: bool,
    /// Why the last step didn't work.
    problem: Option<String>,
    /// Where this device saved it, this time Settings is open.
    saved: Option<PathBuf>,
}

impl ExportSection {
    pub(super) fn new(theme: &Theme, cx: &mut Context<SettingsPanel>) -> ExportSection {
        let colors = input_colors(theme);
        ExportSection {
            export: Remote::Loading,
            password: cx.new(|cx| TextInput::new("Your password", colors, cx).masked()),
            busy: false,
            problem: None,
            saved: None,
        }
    }
}

/// What Settings says about your export: where it is, in plain words. With `docs` the server has
/// Docs, and what you wrote there is in it too.
pub(super) fn export_line(
    export: Option<&ExportDto>,
    saved: Option<&Path>,
    docs: bool,
    tz: &TimeZone,
) -> String {
    if let Some(path) = saved {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let folder = path
            .parent()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        return format!("Saved to {folder} as {name}.");
    }
    match export {
        None | Some(ExportDto::Unknown) => {
            let docs = if docs {
                " the pages you wrote in and your comments on pages,"
            } else {
                ""
            };
            format!(
                "A copy of what you've written and shared here: your messages, both sides of your \
                 conversations,{docs} your files and settings, as a zip of JSON and Markdown. \
                 One a day."
            )
        }
        Some(ExportDto::Building { .. }) => {
            "Building your export. It can take a few minutes; you can close Settings meanwhile."
                .into()
        }
        Some(ExportDto::Ready {
            size, expires_at, ..
        }) => format!(
            "Your export is ready ({}). You can download it until {}.",
            crate::attachments::format_size(*size),
            day_and_time(*expires_at, tz)
        ),
        Some(ExportDto::Failed { .. }) => {
            "Building your export failed. Ask again; a failed one doesn't count.".into()
        }
    }
}

fn day_and_time(at: time::OffsetDateTime, tz: &TimeZone) -> String {
    jiff::Timestamp::from_second(at.unix_timestamp())
        .map(|ts| {
            ts.to_zoned(tz.clone())
                .strftime("%-d %b, %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

/// What an event means for the export shown.
#[derive(Debug, PartialEq)]
enum ExportNews {
    Changed(ExportDto),
    /// It may have changed unheard: read it again.
    MaybeMissed,
}

fn export_news(event: ClientEvent) -> Option<ExportNews> {
    match event {
        ClientEvent::ExportChanged(export) => Some(ExportNews::Changed(export)),
        // The server doesn't repeat what it said while this app was away.
        ClientEvent::Connection(ConnectionState::Online) | ClientEvent::Renewed => {
            Some(ExportNews::MaybeMissed)
        }
        _ => None,
    }
}

/// Words for a failed step of the export.
fn problem_text(e: &ClientError) -> String {
    match e {
        ClientError::WrongPassword => "That password is wrong.".into(),
        ClientError::NotFound => "There's no export to download now. Ask for a new one.".into(),
        other => errors::user_message(other, "the server"),
    }
}

impl SettingsPanel {
    pub(super) fn load_export(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.export().await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let export = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                this.your_data.export = export;
                cx.notify();
            });
        }));
    }

    /// Hear when the export is ready or failed, while Settings is open.
    pub(super) fn listen_for_export(&mut self, cx: &mut Context<Self>) {
        let mut events = self.client.events();
        self._tasks.push(cx.spawn(async move |this, cx| {
            loop {
                let news = match events.recv().await {
                    Ok(event) => export_news(event),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        Some(ExportNews::MaybeMissed)
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                };
                let Some(news) = news else { continue };
                let gone = this
                    .update(cx, |this, cx| match news {
                        ExportNews::Changed(export) => {
                            this.your_data.export = Remote::Loaded(Some(export));
                            cx.notify();
                        }
                        ExportNews::MaybeMissed => this.load_export(cx),
                    })
                    .is_err();
                if gone {
                    return;
                }
            }
        }));
    }

    pub(super) fn request_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.your_data.busy {
            return;
        }
        let password = self.your_data.password.read(cx).text().to_owned();
        if password.is_empty() {
            self.your_data.problem = Some("Enter your password to export your data.".into());
            cx.notify();
            return;
        }
        self.your_data.busy = true;
        self.your_data.problem = None;
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.request_export(&password).await });
        self._tasks.push(cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let state = &mut this.your_data;
                state.busy = false;
                state.password.update(cx, |p, cx| p.clear(window, cx));
                match result {
                    Ok(Ok(export)) => {
                        state.export = Remote::Loaded(Some(export));
                        state.saved = None;
                    }
                    Ok(Err(e)) => state.problem = Some(problem_text(&e)),
                    Err(e) => state.problem = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Save it to the Downloads folder (the home folder if there's none), then show it.
    pub(super) fn download_export(&mut self, cx: &mut Context<Self>) {
        if self.your_data.busy {
            return;
        }
        let Some(folder) = dirs::download_dir().or_else(dirs::home_dir) else {
            self.your_data.problem = Some("This computer has no Downloads folder.".into());
            cx.notify();
            return;
        };
        self.your_data.busy = true;
        self.your_data.problem = None;
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.download_export(&folder).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let state = &mut this.your_data;
                state.busy = false;
                match result {
                    Ok(Ok(path)) => {
                        cx.reveal_path(&path);
                        state.saved = Some(path);
                    }
                    Ok(Err(e)) => state.problem = Some(problem_text(&e)),
                    Err(e) => state.problem = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn render_your_data(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let state = &self.your_data;
        let line = match &state.export {
            Remote::Loading => "Loading…".to_owned(),
            Remote::Failed(e) => e.clone(),
            Remote::Loaded(export) => {
                let docs = self.client.server_has_docs();
                export_line(export.as_ref(), state.saved.as_deref(), docs, &self.tz)
            }
        };
        let line = match &state.export {
            Remote::Loading => div().text_color(c.muted).child(line).into_any_element(),
            Remote::Failed(_) => problem(line, &t).text_color(c.muted).into_any_element(),
            // Also one that failed, as it did so earlier.
            Remote::Loaded(_) => note(line, &t).into_any_element(),
        };
        let problem = state
            .problem
            .clone()
            .map(|e| problem(e, &t).font_weight(FontWeight::MEDIUM));
        let (ready, may_ask) = match &state.export {
            Remote::Loaded(Some(ExportDto::Ready { .. })) => (true, false),
            Remote::Loaded(Some(ExportDto::Building { .. })) => (false, false),
            Remote::Loaded(_) => (false, true),
            _ => (false, false),
        };
        let saved = state.saved.clone();
        section(&t, "Your data")
            .child(line)
            .when(may_ask, |d| {
                let label = if state.busy {
                    "Asking…"
                } else {
                    "Export my data"
                };
                d.child(form::field("Password", &state.password, &t, window, cx))
                    .child(div().flex().child(
                        button::secondary_button("export-data", label, &t).on_click(
                            cx.listener(|this, _, window, cx| this.request_export(window, cx)),
                        ),
                    ))
            })
            .when(ready, |d| {
                let label = if state.busy {
                    "Downloading…"
                } else {
                    "Download"
                };
                d.child(
                    div()
                        .flex()
                        .gap(crate::theme::Theme::space(2))
                        .child(
                            button::primary_button("download-export", label, !state.busy, &t)
                                .on_click(cx.listener(|this, _, _, cx| this.download_export(cx))),
                        )
                        .when_some(saved, |d, path| {
                            d.child(
                                button::ghost_button("show-export", reveal_label(), &t).on_click(
                                    cx.listener(move |_, _, _, cx| cx.reveal_path(&path)),
                                ),
                            )
                        }),
                )
            })
            .children(problem)
    }
}

/// "Show in Finder", in the words of each system's file manager.
fn reveal_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "Show in Finder"
    } else if cfg!(target_os = "windows") {
        "Show in Explorer"
    } else {
        "Show in folder"
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{everything_on, panel};
    use super::*;
    use crate::a11y_tree;
    use crate::settings::SettingsTab;
    use time::macros::datetime;

    #[gpui::test]
    fn how_the_export_stands_is_read_and_only_not_knowing_it_said_at_once(
        cx: &mut gpui::TestAppContext,
    ) {
        let (view, cx, rt, client) = panel(cx, SettingsTab::Account);
        everything_on(&view, cx, &rt, &client);
        let mut shown = |export| {
            let line = view.update(cx, |p, cx| {
                p.your_data.export = export;
                cx.notify();
                match &p.your_data.export {
                    Remote::Failed(why) => why.clone(),
                    Remote::Loaded(e) => {
                        let docs = p.client.server_has_docs();
                        export_line(e.as_ref(), None, docs, &p.tz)
                    }
                    Remote::Loading => unreachable!(),
                }
            });
            (a11y_tree::tree(cx), line)
        };
        // One that failed earlier is no news each time you open the page.
        let failed = ExportDto::Failed {
            requested_at: datetime!(2026-12-18 10:00:00 UTC),
        };
        for export in [None, Some(failed)] {
            let (tree, line) = shown(Remote::Loaded(export));
            tree.explains(&[&line]);
            let said = tree.said();
            assert!(said.iter().all(|(_, words)| *words != line), "{said:?}");
        }
        let (tree, line) = shown(Remote::Failed("Can't reach the server.".into()));
        let said = tree.said();
        assert!(said.contains(&("Assertive", &line)), "{said:?}");
        assert_eq!(tree.times_said(&line), 1);
    }

    #[test]
    fn being_back_online_reads_the_export_again() {
        let built = ExportDto::Failed {
            requested_at: datetime!(2026-12-18 10:00:00 UTC),
        };
        assert_eq!(
            export_news(ClientEvent::ExportChanged(built.clone())),
            Some(ExportNews::Changed(built))
        );
        let connection = |state| export_news(ClientEvent::Connection(state));
        assert_eq!(
            connection(ConnectionState::Online),
            Some(ExportNews::MaybeMissed)
        );
        assert_eq!(
            export_news(ClientEvent::Renewed),
            Some(ExportNews::MaybeMissed)
        );
        assert_eq!(connection(ConnectionState::Connecting), None);
    }

    #[test]
    fn the_export_line_says_where_it_is() {
        let tz = TimeZone::UTC;
        let at = datetime!(2026-12-18 10:00:00 UTC);
        assert!(export_line(None, None, false, &tz).contains("One a day"));
        // What's in it, as far as this server has it.
        for docs in [false, true] {
            let line = export_line(None, None, docs, &tz);
            assert_eq!(line.contains("the pages you wrote in"), docs, "{line}");
            assert_eq!(line.contains("your comments"), docs, "{line}");
        }
        assert!(
            export_line(
                Some(&ExportDto::Building { requested_at: at }),
                None,
                false,
                &tz
            )
            .starts_with("Building")
        );
        let ready = ExportDto::Ready {
            requested_at: at,
            ready_at: at,
            expires_at: datetime!(2026-12-25 10:02:00 UTC),
            size: 3 * 1024 * 1024,
        };
        assert_eq!(
            export_line(Some(&ready), None, false, &tz),
            "Your export is ready (3.0 MB). You can download it until 25 Dec, 10:02."
        );
        let saved = Path::new("/Users/me/Downloads/YAPP export 2026-12-18.zip");
        assert_eq!(
            export_line(Some(&ready), Some(saved), false, &tz),
            "Saved to Downloads as YAPP export 2026-12-18.zip."
        );
        assert!(
            export_line(
                Some(&ExportDto::Failed { requested_at: at }),
                None,
                false,
                &tz
            )
            .contains("failed")
        );
    }
}
