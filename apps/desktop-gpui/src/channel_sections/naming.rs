//! The dialog that names a section: a new one, perhaps with a channel to go into it, or
//! one there is.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};
use yapp_client_core::{ClientError, ClientHandle};
use yapp_domain::{ChannelId, SectionId, SectionName, WorkspaceId};

use crate::errors;
use crate::form;
use crate::icons::Icon;
use crate::shell::{ModalKind, Shell, input_colors};
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::icon_button::icon_button;
use crate::ui::problem::problem;

/// What's named.
#[derive(Clone)]
pub(super) enum Naming {
    New {
        workspace: WorkspaceId,
        workspace_name: String,
        /// A channel to go into it.
        with: Option<ChannelId>,
    },
    Rename {
        section: SectionId,
        name: String,
    },
}

pub(super) enum NamingEvent {
    Dismiss,
    /// It has its name. If its channel couldn't go into it, why.
    Named {
        not_moved: Option<String>,
    },
}

impl EventEmitter<NamingEvent> for NamingDialog {}

pub(super) struct NamingDialog {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    naming: Naming,
    name: Entity<TextInput>,
    error: Option<String>,
    busy: bool,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    _task: Option<Task<()>>,
}

impl NamingDialog {
    fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        naming: Naming,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let now = match &naming {
            Naming::New { .. } => String::new(),
            Naming::Rename { name, .. } => name.clone(),
        };
        let colors = input_colors(&theme);
        let name = cx.new(|cx| TextInput::new("Projects", colors, cx).with_text(now));
        let subs = vec![
            cx.subscribe_in(&name, window, |this, _, _: &Submit, window, cx| {
                this.submit(window, cx)
            }),
            cx.subscribe(&name, |_, _, _: &Cancel, cx| cx.emit(NamingEvent::Dismiss)),
            cx.subscribe(&name, |this, _, _: &Changed, cx| {
                this.error = None;
                cx.notify();
            }),
        ];
        NamingDialog {
            theme,
            rt,
            client,
            naming,
            name,
            error: None,
            busy: false,
            focus: cx.focus_handle(),
            _subs: subs,
            _task: None,
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let name = self.name.read(cx).text().to_owned();
        if let Err(e) = SectionName::parse(&name) {
            self.error = Some(errors::sentence(&e.to_string()));
            cx.notify();
            return;
        }
        let (client, naming) = (self.client.clone(), self.naming.clone());
        let job = self.rt.spawn(async move {
            let section = match naming {
                Naming::Rename { section, .. } => {
                    client.rename_section(section, &name).await?;
                    return Ok(None);
                }
                Naming::New {
                    workspace, with, ..
                } => (client.create_section(workspace, &name).await?, with),
            };
            // The section is made by now: to try again would make another.
            Ok::<_, ClientError>(match section {
                (section, Some(channel)) => client
                    .place_channel(channel, Some(section), None)
                    .await
                    .err(),
                (_, None) => None,
            })
        });
        self.busy = true;
        self.error = None;
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let said = |e: &ClientError| errors::user_message(e, "the server");
            let result = match job.await {
                Ok(r) => r.map_err(|e| said(&e)),
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(not_moved) => cx.emit(NamingEvent::Named {
                        not_moved: not_moved.map(|e| said(&e)),
                    }),
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Focusable for NamingDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl Render for NamingDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let (title, subtitle, action): (SharedString, &'static str, &'static str) =
            match &self.naming {
                Naming::New { workspace_name, .. } => (
                    format!("New section in {workspace_name}").into(),
                    "Channels that belong together, under one name. Everyone sees it once \
                 there's a channel in it.",
                    "Create",
                ),
                Naming::Rename { .. } => (
                    "Rename the section".into(),
                    "Everyone who sees the section sees the change.",
                    "Save",
                ),
            };
        let action = if self.busy { "Saving…" } else { action };
        form::trap_focus(div().id("name-section"), &self.focus)
            .role(Role::Dialog)
            .aria_label(title.clone())
            .w(px(400.0))
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(t.size.small))
            .child(form::dialog_header(
                title,
                Some(subtitle.into()),
                icon_button("name-section-close", Icon::Close, "Close (Esc)", &t)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(NamingEvent::Dismiss))),
                &t,
            ))
            .child(form::field("Name", &self.name, &t, window, cx))
            .children(self.error.clone().map(|e| problem(e, &t)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(Theme::space(2))
                    .child(
                        button::secondary_button("name-section-cancel", "Cancel", &t)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(NamingEvent::Dismiss))),
                    )
                    .child(
                        button::primary_button("name-section-save", action, !self.busy, &t)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

impl Shell {
    #[cfg(test)]
    pub(crate) fn name_a_new_section(
        &mut self,
        workspace: WorkspaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let naming = Naming::New {
            workspace,
            workspace_name: "Home".into(),
            with: None,
        };
        self.name_section(naming, window, cx)
    }

    pub(super) fn name_section(
        &mut self,
        naming: Naming,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let dialog = cx.new(|cx| NamingDialog::new(rt, client, theme, naming, window, cx));
        let sub = cx.subscribe_in(&dialog, window, |this, _, event, window, cx| {
            this.close_modal(window, cx);
            if let NamingEvent::Named { not_moved } = event {
                this.channels_changed(cx);
                if let Some(why) = not_moved {
                    this.show_problem(format!("Not moved: {why}"));
                }
            }
            cx.notify();
        });
        self.open_modal(ModalKind::SectionName, dialog, sub, window, cx);
    }
}
