//! "New workspace", "Join a workspace" and "New channel" dialogs: a name (for channels,
//! public or private) or an invite link. On success the shell opens the result.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder, px,
};
use yapp_client_core::ClientHandle;
use yapp_domain::{ChannelId, ChannelKind, ChannelName, WorkspaceId};

use crate::errors;
use crate::form;
use crate::shell::input_colors;
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;

/// What the dialog creates.
#[derive(Clone)]
pub enum NewItem {
    Workspace,
    /// Join an existing workspace with an invite link.
    Join,
    Channel {
        workspace: WorkspaceId,
        workspace_name: String,
    },
}

pub enum NewItemEvent {
    Dismiss,
    /// Created or joined: open it.
    OpenWorkspace(WorkspaceId),
    CreatedChannel(ChannelId),
    /// Show this dialog instead (e.g. from New workspace to Join).
    SwitchTo(NewItem),
}

impl EventEmitter<NewItemEvent> for NewItemDialog {}

pub struct NewItemDialog {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    item: NewItem,
    name: Entity<TextInput>,
    private: bool,
    error: Option<String>,
    busy: bool,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    _task: Option<Task<()>>,
}

impl NewItemDialog {
    pub fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        item: NewItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = match item {
            NewItem::Workspace => "Board game club",
            NewItem::Join => "https://chat.example.org/i/yapp_i_…",
            NewItem::Channel { .. } => "game-night",
        };
        let name = cx.new(|cx| TextInput::new(placeholder, input_colors(&theme), cx));
        let subs = vec![
            cx.subscribe_in(&name, window, |this, _, _: &Submit, window, cx| {
                this.submit(window, cx)
            }),
            cx.subscribe(&name, |_, _, _: &Cancel, cx| cx.emit(NewItemEvent::Dismiss)),
            // Re-render the channel name preview as it is typed.
            cx.subscribe(&name, |this, _, _: &Changed, cx| {
                this.error = None;
                cx.notify();
            }),
        ];
        window.focus(&name.focus_handle(cx), cx);
        NewItemDialog {
            theme,
            rt,
            client,
            item,
            name,
            private: false,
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
        let client = self.client.clone();
        let kind = if self.private {
            ChannelKind::Private
        } else {
            ChannelKind::Public
        };
        let job = match self.item.clone() {
            NewItem::Workspace => self.rt.spawn(async move {
                client
                    .create_workspace(&name)
                    .await
                    .map(NewItemEvent::OpenWorkspace)
            }),
            NewItem::Join => self.rt.spawn(async move {
                client
                    .join_workspace(&name)
                    .await
                    .map(NewItemEvent::OpenWorkspace)
            }),
            NewItem::Channel { workspace, .. } => self.rt.spawn(async move {
                client
                    .create_channel(workspace, &name, kind)
                    .await
                    .map(NewItemEvent::CreatedChannel)
            }),
        };
        self.busy = true;
        self.error = None;
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = match job.await {
                Ok(r) => r.map_err(|e| errors::user_message(&e, "the server")),
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(created) => cx.emit(created),
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// For channels: the name as it will be saved, or why it can't be.
    fn channel_preview(&self, cx: &App) -> Option<Result<String, String>> {
        let NewItem::Channel { .. } = self.item else {
            return None;
        };
        let text = self.name.read(cx).text();
        if text.trim().is_empty() {
            return None;
        }
        Some(
            ChannelName::parse(text)
                .map(|n| format!("#{}", n.as_str()))
                .map_err(|e| errors::sentence(&e.to_string())),
        )
    }
}

impl Focusable for NewItemDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl Render for NewItemDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let title: SharedString = match &self.item {
            NewItem::Workspace => "New workspace".into(),
            NewItem::Join => "Join a workspace".into(),
            NewItem::Channel { workspace_name, .. } => {
                format!("New channel in {workspace_name}").into()
            }
        };
        let is_channel = matches!(self.item, NewItem::Channel { .. });
        let joining = matches!(self.item, NewItem::Join);
        let button: SharedString = match (joining, self.busy) {
            (true, true) => "Joining…",
            (true, false) => "Join",
            (false, true) => "Creating…",
            (false, false) => "Create",
        }
        .into();
        let field_label = if joining { "Invite link" } else { "Name" };
        let preview = self.channel_preview(cx).map(|p| match p {
            Ok(name) => div().text_color(c.ink_muted).child(name),
            Err(why) => div().text_color(c.danger).child(why),
        });
        let private = self.private;
        div()
            .id("new-item")
            .track_focus(&self.focus)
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
            .bg(c.surface_base)
            .text_color(c.ink)
            .text_size(px(t.size.small))
            .child(
                div()
                    .text_size(px(t.size.title))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(form::field(field_label, &self.name, &t, window, cx))
            .when(joining, |d| {
                d.child(
                    div()
                        .text_color(c.ink_muted)
                        .child("Paste the link someone in the workspace sent you."),
                )
            })
            .children(preview)
            .when(is_channel, |d| {
                d.child(
                    div()
                        .id("private-toggle")
                        .role(Role::CheckBox)
                        .aria_label("Private channel")
                        .tab_stop(true)
                        .flex()
                        .items_center()
                        .gap(Theme::space(2))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.private = !this.private;
                            cx.notify();
                        }))
                        .child(
                            div()
                                .size(px(14.0))
                                .rounded(px(3.0))
                                .border_1()
                                .border_color(if private { c.accent } else { c.line })
                                .when(private, |d| d.bg(c.accent)),
                        )
                        .child(div().child(if private {
                            "Private: only people in it can see it (starts with just you)"
                        } else {
                            "Public: everyone in the workspace can see it"
                        })),
                )
            })
            .when_some(self.error.clone(), |d, e| {
                d.child(
                    div()
                        .id("new-item-error")
                        .role(Role::Alert)
                        .text_color(c.danger)
                        .font_weight(FontWeight::MEDIUM)
                        .child(e),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(Theme::space(2))
                    .when(matches!(self.item, NewItem::Workspace), |d| {
                        d.child(
                            div()
                                .id("switch-to-join")
                                .role(Role::Button)
                                .tab_stop(true)
                                .flex_1()
                                .text_color(c.accent)
                                .cursor_pointer()
                                .hover(|s| s.underline())
                                .focus_visible(|s| s.underline())
                                .on_click(cx.listener(|_, _, _, cx| {
                                    cx.emit(NewItemEvent::SwitchTo(NewItem::Join))
                                }))
                                .child("Have an invite link? Join instead"),
                        )
                    })
                    .child(
                        form::secondary_button("new-item-cancel", "Cancel", &t)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(NewItemEvent::Dismiss))),
                    )
                    .child(
                        form::primary_button("new-item-create", button, !self.busy, &t)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}
