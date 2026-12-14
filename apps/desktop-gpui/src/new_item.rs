//! "New workspace", "Join a workspace" and "New channel" dialogs: a name (for channels,
//! public or private, text or voice) or an invite link. On success the shell opens the result.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder, px,
};
use yapp_client_core::ClientHandle;
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, ChannelName, WorkspaceId};

use crate::errors;
use crate::form;
use crate::icons::{Icon, icon, icon_button};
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
    /// A voice channel (it also has a text chat).
    voice: bool,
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
            voice: false,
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
        let medium = if self.voice {
            ChannelMedium::Voice
        } else {
            ChannelMedium::Text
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
                    .create_channel(workspace, &name, kind, medium)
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
        let audience = match &self.item {
            NewItem::Channel { workspace_name, .. } => Some(workspace_name.clone()),
            _ => None,
        };
        let joining = matches!(self.item, NewItem::Join);
        let button: SharedString = match (joining, self.busy) {
            (true, true) => "Joining…",
            (true, false) => "Join",
            (false, true) => "Creating…",
            (false, false) => "Create",
        }
        .into();
        let field_label = if joining { "Invite link" } else { "Name" };
        let subtitle = match self.item {
            NewItem::Workspace => "A home for your group, with its own channels and members.",
            NewItem::Join => "Paste the link someone in the workspace sent you.",
            NewItem::Channel { .. } => "A place to talk about one thing.",
        };
        let private = self.private;
        let voice = self.voice;
        let preview = self.channel_preview(cx).map(|p| match p {
            Ok(name) => div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .text_color(c.ink_muted)
                .child(icon(
                    match (voice, private) {
                        (true, _) => Icon::Voice,
                        (false, true) => Icon::PrivateChannel,
                        (false, false) => Icon::Channel,
                    },
                    12.0,
                    c.ink_muted,
                ))
                .child(name.trim_start_matches('#').to_owned()),
            Err(why) => div().text_color(c.danger).child(why),
        });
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
                    .flex()
                    .items_start()
                    .gap(Theme::space(2))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(t.size.title))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(div().text_color(c.ink_muted).child(subtitle)),
                    )
                    .child(
                        icon_button("new-item-close", Icon::Close, "Close (Esc)", &t)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(NewItemEvent::Dismiss))),
                    ),
            )
            .child(form::field(field_label, &self.name, &t, window, cx))
            .children(preview)
            .when_some(audience, |d, workspace_name| {
                let choose = |private: bool| {
                    cx.listener(move |this: &mut Self, _, _, cx| {
                        this.private = private;
                        cx.notify();
                    })
                };
                let choose_medium = |voice: bool| {
                    cx.listener(move |this: &mut Self, _, _, cx| {
                        this.voice = voice;
                        cx.notify();
                    })
                };
                d.child(
                    div()
                        .id("channel-medium")
                        .role(Role::RadioGroup)
                        .aria_label("What it's for")
                        .flex()
                        .gap(Theme::space(2))
                        .child(
                            form::choice_card(
                                "medium-text",
                                Icon::Channel,
                                "Text",
                                "Messages and files".into(),
                                !voice,
                                &t,
                            )
                            .on_click(choose_medium(false)),
                        )
                        .child(
                            form::choice_card(
                                "medium-voice",
                                Icon::Voice,
                                "Voice",
                                "Talk, with a text chat".into(),
                                voice,
                                &t,
                            )
                            .on_click(choose_medium(true)),
                        ),
                )
                .child(
                    div()
                        .id("channel-access")
                        .role(Role::RadioGroup)
                        .aria_label("Who can see it")
                        .flex()
                        .gap(Theme::space(2))
                        .child(
                            form::choice_card(
                                "access-public",
                                Icon::Channel,
                                "Public",
                                format!("Everyone in {workspace_name}").into(),
                                !private,
                                &t,
                            )
                            .on_click(choose(false)),
                        )
                        .child(
                            form::choice_card(
                                "access-private",
                                Icon::PrivateChannel,
                                "Private",
                                "Only people you add".into(),
                                private,
                                &t,
                            )
                            .on_click(choose(true)),
                        ),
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
