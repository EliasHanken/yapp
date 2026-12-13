//! Account panel (⌘, or click your name): change your password, see and sign out the
//! devices signed in to your account, and, for instance admins, invite people.

use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, Task, Window, div, px,
};
use jiff::tz::TimeZone;
use yapp_client_core::{ClientError, ClientHandle};
use yapp_domain::{InviteId, SessionId, WorkspaceId};
use yapp_protocol::http::{InviteDto, SessionDto};

use crate::errors;
use crate::form::{self, FocusNextField, FocusPrevField};
use crate::shell::input_colors;
use crate::text_input::{Cancel, Submit, TextInput};
use crate::theme::Theme;

pub enum AccountEvent {
    Dismiss,
}

impl EventEmitter<AccountEvent> for AccountPanel {}

/// Something fetched from the server for the panel.
enum Remote<T> {
    Loading,
    Loaded(T),
    Failed(String),
}

impl<T> Remote<T> {
    fn from_result(r: Result<Result<T, ClientError>, tokio::task::JoinError>) -> Self {
        match r {
            Ok(Ok(v)) => Remote::Loaded(v),
            Ok(Err(e)) => Remote::Failed(errors::user_message(&e, "the server")),
            Err(e) => Remote::Failed(e.to_string()),
        }
    }
}

/// How long a new invite link works, and for how many people.
const INVITE_HOURS: u32 = 7 * 24;
const INVITE_USES: u32 = 1;

pub struct AccountPanel {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    tz: TimeZone,
    /// The workspace invites made here join (the one open in the chat).
    workspace: Option<(WorkspaceId, String)>,
    sessions: Remote<Vec<SessionDto>>,
    /// Usable invites; `None` unless this user is an instance admin.
    invites: Option<Remote<Vec<InviteDto>>>,
    /// Outcome of the last invite action. The link itself is never kept: it goes
    /// straight to the clipboard.
    invite_result: Option<Result<String, String>>,
    current: Entity<TextInput>,
    new: Entity<TextInput>,
    confirm: Entity<TextInput>,
    /// Outcome of the last password change: a confirmation or an error.
    password_result: Option<Result<String, String>>,
    changing: bool,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

impl AccountPanel {
    pub fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        workspace: Option<(WorkspaceId, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = input_colors(&theme);
        let current = cx.new(|cx| TextInput::new("Current password", colors, cx).masked());
        let new = cx.new(|cx| TextInput::new("At least 8 characters", colors, cx).masked());
        let confirm = cx.new(|cx| TextInput::new("Repeat the new password", colors, cx).masked());
        let mut subs = Vec::new();
        for input in [&current, &new, &confirm] {
            subs.push(
                cx.subscribe_in(input, window, |this, _, _: &Submit, window, cx| {
                    this.change_password(window, cx)
                }),
            );
            subs.push(cx.subscribe(input, |_, _, _: &Cancel, cx| cx.emit(AccountEvent::Dismiss)));
        }
        let mut panel = AccountPanel {
            theme,
            rt,
            client,
            tz: TimeZone::system(),
            workspace,
            sessions: Remote::Loading,
            invites: None,
            invite_result: None,
            current,
            new,
            confirm,
            password_result: None,
            changing: false,
            focus: cx.focus_handle(),
            _subs: subs,
            _tasks: Vec::new(),
        };
        panel.load_sessions(cx);
        panel.load_invites_if_admin(cx);
        panel
    }

    /// `unix_seconds` as a date and time in the system time zone.
    fn local_time(&self, unix_seconds: i64) -> String {
        jiff::Timestamp::from_second(unix_seconds)
            .map(|ts| {
                ts.to_zoned(self.tz.clone())
                    .strftime("%-d %b %Y, %H:%M")
                    .to_string()
            })
            .unwrap_or_default()
    }

    fn load_invites_if_admin(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            if !client.account().await?.instance_admin {
                return Ok(None);
            }
            client.invites().await.map(Some)
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let invites = match job.await {
                Ok(Ok(None)) => None,
                Ok(Ok(Some(list))) => Some(Remote::Loaded(list)),
                Ok(Err(e)) => Some(Remote::Failed(errors::user_message(&e, "the server"))),
                Err(e) => Some(Remote::Failed(e.to_string())),
            };
            let _ = this.update(cx, |this, cx| {
                this.invites = invites;
                cx.notify();
            });
        }));
    }

    fn create_invite(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let workspace = self.workspace.as_ref().map(|(id, _)| *id);
        let job = self.rt.spawn(async move {
            client
                .create_invite(workspace, INVITE_USES, INVITE_HOURS)
                .await
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let created = job.await;
            let _ = this.update(cx, |this, cx| {
                this.invite_result = Some(match created {
                    Ok(Ok(created)) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(created.link));
                        Ok(
                            "Invite link copied. Send it to the person you're inviting: it \
                            works once, for 7 days, and isn't shown again."
                                .into(),
                        )
                    }
                    Ok(Err(e)) => Err(errors::user_message(&e, "the server")),
                    Err(e) => Err(e.to_string()),
                });
                this.load_invites_if_admin(cx);
                cx.notify();
            });
        }));
    }

    fn revoke_invite(&mut self, id: InviteId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.revoke_invite(id).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.invite_result = Some(match done {
                    Ok(Ok(())) => Ok("Invite revoked.".into()),
                    Ok(Err(e)) => Err(errors::user_message(&e, "the server")),
                    Err(e) => Err(e.to_string()),
                });
                this.load_invites_if_admin(cx);
                cx.notify();
            });
        }));
    }

    fn fields(&self) -> [Entity<TextInput>; 3] {
        [self.current.clone(), self.new.clone(), self.confirm.clone()]
    }

    fn load_sessions(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.sessions().await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let sessions = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                this.sessions = sessions;
                cx.notify();
            });
        }));
    }

    fn revoke(&mut self, id: SessionId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.revoke_session(id).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let failed = match job.await {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(errors::user_message(&e, "the server")),
                Err(e) => Some(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| match failed {
                None => this.load_sessions(cx),
                Some(e) => {
                    this.sessions = Remote::Failed(e);
                    cx.notify();
                }
            });
        }));
    }

    fn change_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.changing {
            return;
        }
        let current = self.current.read(cx).text().to_owned();
        let new = self.new.read(cx).text().to_owned();
        let confirm = self.confirm.read(cx).text().to_owned();
        if current.is_empty() {
            self.password_result = Some(Err("Enter your current password.".into()));
            cx.notify();
            return;
        }
        if let Err(problem) = form::check_new_password(&new, &confirm) {
            self.password_result = Some(Err(problem));
            cx.notify();
            return;
        }
        self.changing = true;
        self.password_result = None;
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.change_password(&current, &new).await });
        self._tasks.push(cx.spawn_in(window, async move |this, cx| {
            let result = match job.await {
                Ok(r) => r.map_err(|e| errors::user_message(&e, "the server")),
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.changing = false;
                match result {
                    Ok(()) => {
                        for f in this.fields() {
                            f.update(cx, |f, cx| f.clear(window, cx));
                        }
                        this.password_result = Some(Ok(
                            "Password changed. Your other devices were signed out.".into(),
                        ));
                        this.load_sessions(cx);
                    }
                    Err(e) => this.password_result = Some(Err(e)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn render_sessions(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let body =
            match &self.sessions {
                Remote::Loading => div().text_color(c.ink_muted).child("Loading…"),
                Remote::Failed(e) => div().text_color(c.danger).child(e.clone()),
                Remote::Loaded(list) => div().flex().flex_col().gap(Theme::space(2)).children(
                    list.iter().enumerate().map(|(i, s)| {
                        let id = s.id;
                        let signed_in = jiff::Timestamp::from_second(s.created_at.unix_timestamp())
                            .map(|ts| {
                                ts.to_zoned(self.tz.clone())
                                    .strftime("%-d %b %Y, %H:%M")
                                    .to_string()
                            })
                            .unwrap_or_default();
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(Theme::space(3))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(session_title(s)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(t.size.caption))
                                            .text_color(c.ink_muted)
                                            .child(format!("Signed in {signed_in}")),
                                    ),
                            )
                            .child(if s.current {
                                div()
                                    .id(("session", i))
                                    .text_size(px(t.size.caption))
                                    .text_color(c.ink_muted)
                                    .child("This device")
                            } else {
                                div()
                                    .id(("session", i))
                                    .role(Role::Button)
                                    .tab_stop(true)
                                    .text_size(px(t.size.small))
                                    .text_color(c.danger)
                                    .cursor_pointer()
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| this.revoke(id, cx)),
                                    )
                                    .child("Sign out")
                            })
                    }),
                ),
            };
        section(&t, "Signed-in devices").child(body)
    }
}

impl AccountPanel {
    /// Shown to instance admins only.
    fn render_invites(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let invites = self.invites.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        let joins = match &self.workspace {
            Some((_, name)) => format!(" New invites join {name}."),
            None => String::new(),
        };
        let list =
            match invites {
                Remote::Loading => div().text_color(c.ink_muted).child("Loading…"),
                Remote::Failed(e) => div().text_color(c.danger).child(e.clone()),
                Remote::Loaded(list) if list.is_empty() => {
                    div().text_color(c.ink_muted).child("No open invites.")
                }
                Remote::Loaded(list) => {
                    div().flex().flex_col().gap(Theme::space(2)).children(
                        list.iter().enumerate().map(|(i, inv)| {
                            let id = inv.id;
                            let place = inv.workspace_name.clone().unwrap_or("No workspace".into());
                            let detail = format!(
                                "{}/{} used · expires {}",
                                inv.uses,
                                inv.max_uses,
                                self.local_time(inv.expires_at.unix_timestamp())
                            );
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(Theme::space(3))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .child(div().font_weight(FontWeight::MEDIUM).child(place))
                                        .child(
                                            div()
                                                .text_size(px(t.size.caption))
                                                .text_color(c.ink_muted)
                                                .child(detail),
                                        ),
                                )
                                .child(
                                    div()
                                        .id(("revoke-invite", i))
                                        .role(Role::Button)
                                        .tab_stop(true)
                                        .text_size(px(t.size.small))
                                        .text_color(c.danger)
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.revoke_invite(id, cx)
                                        }))
                                        .child("Revoke"),
                                )
                        }),
                    )
                }
            };
        let result = self.invite_result.clone().map(|r| match r {
            Ok(msg) => div().text_color(c.ink_muted).child(msg),
            Err(e) => div()
                .text_color(c.danger)
                .font_weight(FontWeight::MEDIUM)
                .child(e),
        });
        Some(
            section(&t, "Invites")
                .child(
                    div()
                        .text_color(c.ink_muted)
                        .child(format!("People can only join with an invite link.{joins}")),
                )
                .child(
                    div().flex().child(
                        form::primary_button("create-invite", "Copy a new invite link", true, &t)
                            .on_click(cx.listener(|this, _, _, cx| this.create_invite(cx))),
                    ),
                )
                .children(result)
                .child(list),
        )
    }
}

fn section(t: &Theme, title: &'static str) -> gpui::Div {
    div().flex().flex_col().gap(Theme::space(3)).child(
        div()
            .text_size(px(t.size.body))
            .font_weight(FontWeight::SEMIBOLD)
            .child(title),
    )
}

fn session_title(s: &SessionDto) -> String {
    s.label.clone().unwrap_or_else(|| "Unknown device".into())
}

impl Focusable for AccountPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.current.focus_handle(cx)
    }
}

impl Render for AccountPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let button: SharedString = if self.changing {
            "Changing…".into()
        } else {
            "Change password".into()
        };
        let result = self.password_result.clone().map(|r| match r {
            Ok(msg) => div().text_color(c.ink_muted).child(msg),
            Err(e) => div()
                .text_color(c.danger)
                .font_weight(FontWeight::MEDIUM)
                .child(e),
        });
        div()
            .id("account")
            .key_context(form::KEY_CONTEXT)
            .track_focus(&self.focus)
            .role(Role::Dialog)
            .aria_label("Account")
            .on_action(cx.listener(|this, _: &FocusNextField, window, cx| {
                form::step_focus(&this.fields(), 1, window, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &FocusPrevField, window, cx| {
                form::step_focus(&this.fields(), -1, window, cx);
                cx.notify();
            }))
            .w(px(440.0))
            .max_h(px(620.0))
            .overflow_y_scroll()
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(5))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.surface_base)
            .text_color(c.ink)
            .text_size(px(t.size.small))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(t.size.title))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Account"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(Theme::space(3))
                            .child(
                                div()
                                    .text_size(px(t.size.caption))
                                    .text_color(c.ink_muted)
                                    .child(format!("@{}", self.client.user().username)),
                            )
                            .child(
                                form::secondary_button("account-close", "Close", &t).on_click(
                                    cx.listener(|_, _, _, cx| cx.emit(AccountEvent::Dismiss)),
                                ),
                            ),
                    ),
            )
            .child(
                section(&t, "Change password")
                    .child(form::field(
                        "Current password",
                        &self.current,
                        &t,
                        window,
                        cx,
                    ))
                    .child(form::field("New password", &self.new, &t, window, cx))
                    .child(form::field(
                        "Repeat new password",
                        &self.confirm,
                        &t,
                        window,
                        cx,
                    ))
                    .children(result)
                    .child(
                        div().flex().child(
                            form::primary_button("change-password", button, !self.changing, &t)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.change_password(window, cx)
                                })),
                        ),
                    ),
            )
            .child(self.render_sessions(cx))
            .children(self.render_invites(cx))
    }
}
