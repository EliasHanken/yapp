//! Settings › This workspace › AI tools, for its owner and admins: one paragraph on what
//! the switch allows, the switch, and members' live tokens (who, the token's name, what
//! it reads, made, ends, last used) with Revoke. Never a token itself, and never what
//! anyone asked. Turning it off is confirmed: it ends every member's token here for good.

use gpui::{
    AnyElement, Context, Div, EventEmitter, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    Task, Window, div, px,
};
use jiff::tz::TimeZone;
use yapp_client_core::{ClientError, ClientHandle};
use yapp_domain::{AccessTokenId, Power, Role as WorkspaceRole, WorkspaceId};
use yapp_protocol::ai_tokens::{AiToolsResponse, MemberAiTokenDto};

use super::{card, day, last_used, loading, notice_line, what_it_reads, when};
use crate::confirm::{Ask, Confirmation};
use crate::icons::Icon;
use crate::remote::Remote;
use crate::settings::helper_text;
use crate::theme::Theme;
use crate::ui::button::danger_button;
use crate::ui::check_box::check_row;
use crate::ui::empty_state::empty_state;
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::property_row::{property_list, property_row};
use crate::ui::section_label::section_label;

/// What the switch allows, said once on the page.
pub const WHAT_IT_ALLOWS: &str = "Members can let their own AI tools read channels they can \
    read in this workspace. Nothing can post. Direct messages are never included.";

/// What the list says while no member has a token.
const NO_TOKENS: &str = "No member has made a token yet";

/// Whether this person gets the page: owners and admins (`ManageSettings`), on a server
/// that has AI tools. The server checks again.
pub fn offered(role: Option<WorkspaceRole>, server_has_ai_tools: bool) -> bool {
    server_has_ai_tools && role.is_some_and(|r| r.may(Power::ManageSettings))
}

/// What the page asks of the settings panel around it.
pub enum WorkspaceAiToolsEvent {
    /// Ask this before doing it.
    Confirm(Confirmation),
}

impl EventEmitter<WorkspaceAiToolsEvent> for WorkspaceAiToolsPage {}

pub struct WorkspaceAiToolsPage {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    pub(super) tz: TimeZone,
    workspace: WorkspaceId,
    workspace_name: String,
    /// The switch and members' tokens.
    pub(super) tools: Remote<AiToolsResponse>,
    /// The outcome of the last action.
    pub(super) notice: Option<Result<String, String>>,
    /// An action is under way: others wait for it.
    busy: bool,
    /// Counts fetches and changes, so an older answer never replaces a newer one.
    reloads: u64,
    _tasks: Vec<Task<()>>,
}

impl WorkspaceAiToolsPage {
    /// The page for `workspace`. Nothing is fetched until it's shown ([`Self::reload`]).
    pub fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        workspace: (WorkspaceId, String),
    ) -> Self {
        WorkspaceAiToolsPage {
            theme,
            rt,
            client,
            tz: TimeZone::system(),
            workspace: workspace.0,
            workspace_name: workspace.1,
            tools: Remote::Loading,
            notice: None,
            busy: false,
            reloads: 0,
            _tasks: Vec::new(),
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    /// Fetch the switch and the tokens.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let (client, workspace) = (self.client.clone(), self.workspace);
        let job = self
            .rt
            .spawn(async move { client.workspace_ai_tools(workspace).await });
        self.after(job, None, cx);
    }

    /// Settings showed another tab: the last notice goes.
    pub fn left(&mut self) {
        self.notice = None;
    }

    /// When `job` answers with the page as it is now, show it, and `said` if given; or
    /// what went wrong.
    fn after(
        &mut self,
        job: tokio::task::JoinHandle<Result<AiToolsResponse, ClientError>>,
        said: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.reloads += 1;
        let this_reload = self.reloads;
        let changing = said.is_some();
        self._tasks.push(cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| {
                if changing {
                    this.busy = false;
                }
                if this_reload != this.reloads {
                    return;
                }
                match (Remote::from_result(answer), changing) {
                    (Remote::Failed(why), true) => this.notice = Some(Err(why)),
                    (page, _) => {
                        if matches!(page, Remote::Loaded(_)) && changing {
                            this.notice = said.map(Ok);
                        }
                        this.tools = page;
                    }
                }
                cx.notify();
            });
        }));
    }

    // ---- the switch ----------------------------------------------------------------

    pub(super) fn flip(&mut self, cx: &mut Context<Self>) {
        let Remote::Loaded(tools) = &self.tools else {
            return;
        };
        match tools.enabled {
            false => self.set_enabled(true, cx),
            true => {
                let ask = Ask {
                    title: format!("Turn AI tools off in {}?", self.workspace_name),
                    detail: "Every member's AI token for this workspace ends at once, for good. \
                             Turning AI tools on again starts with none."
                        .into(),
                    action: "Turn off",
                };
                let confirmation = Confirmation::new(ask, cx, |this: &mut Self, _, cx| {
                    this.set_enabled(false, cx)
                });
                cx.emit(WorkspaceAiToolsEvent::Confirm(confirmation));
            }
        }
    }

    fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.notice = None;
        let (client, workspace) = (self.client.clone(), self.workspace);
        let job = self
            .rt
            .spawn(async move { client.set_workspace_ai_tools(workspace, enabled).await });
        let said = match enabled {
            true => "AI tools are on. Members can make tokens in Settings › You › AI tools.",
            false => "AI tools are off, and every member's token here has ended.",
        };
        self.after(job, Some(said.into()), cx);
        cx.notify();
    }

    // ---- revoking ------------------------------------------------------------------

    pub(super) fn ask_to_revoke(&mut self, member: &MemberAiTokenDto, cx: &mut Context<Self>) {
        let id = member.token.id;
        let ask = Ask {
            title: format!(
                "Revoke {}'s token “{}”?",
                member.user.display_name, member.token.name
            ),
            detail: format!(
                "Their AI tool can't read {} with it any more, from its next request. They can \
                 make another while AI tools are on.",
                self.workspace_name
            ),
            action: "Revoke",
        };
        let confirmation =
            Confirmation::new(ask, cx, move |this: &mut Self, _, cx| this.revoke(id, cx));
        cx.emit(WorkspaceAiToolsEvent::Confirm(confirmation));
    }

    fn revoke(&mut self, id: AccessTokenId, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.notice = None;
        let (client, workspace) = (self.client.clone(), self.workspace);
        let job = self.rt.spawn(async move {
            client.revoke_member_ai_token(workspace, id).await?;
            client.workspace_ai_tools(workspace).await
        });
        self.after(job, Some("Revoked.".into()), cx);
        cx.notify();
    }
}

impl Render for WorkspaceAiToolsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let body: AnyElement = match &self.tools {
            Remote::Loading => loading("workspace-ai-loading", "Loading AI tools…", &t),
            Remote::Failed(why) => load_failed(
                why.clone(),
                retry_button("workspace-ai-retry", &t).on_click(cx.listener(|this, _, _, cx| {
                    if this.tools.retry() {
                        this.reload(cx);
                    }
                })),
                &t,
            )
            .into_any_element(),
            Remote::Loaded(tools) => {
                let tools = tools.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(5))
                    .child(self.render_switch(tools.enabled, cx))
                    .children(notice_line("workspace-ai-notice", self.notice.clone(), &t))
                    .children(tools.enabled.then(|| self.render_tokens(&tools.tokens, cx)))
                    .into_any_element()
            }
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(5))
            .text_size(px(t.size.small))
            .child(
                div()
                    .id("workspace-ai-allows")
                    .role(Role::Note)
                    .aria_label(WHAT_IT_ALLOWS)
                    .text_color(c.muted)
                    .child(WHAT_IT_ALLOWS),
            )
            .child(body)
    }
}

impl WorkspaceAiToolsPage {
    fn render_switch(&self, enabled: bool, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let label = format!("Let members' AI tools read {}", self.workspace_name);
        let state = match enabled {
            true => "On. Turning it off ends every member's token here.".to_owned(),
            false => format!("Off: no member's AI tool can read {}.", self.workspace_name),
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(1))
            .child(
                check_row("workspace-ai-switch", label, enabled, &t)
                    .on_click(cx.listener(|this, _, _, cx| this.flip(cx))),
            )
            .child(helper_text(state, &t))
    }

    fn render_tokens(&self, tokens: &[MemberAiTokenDto], cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let body: AnyElement = if tokens.is_empty() {
            div()
                .id("workspace-ai-empty")
                .role(Role::Note)
                .aria_label(NO_TOKENS)
                .flex()
                .child(empty_state(
                    Icon::Actions,
                    NO_TOKENS,
                    Some("Members make them in Settings › You › AI tools.".into()),
                    &t,
                ))
                .into_any_element()
        } else {
            div()
                .id("workspace-ai-tokens")
                .role(Role::List)
                .aria_label("Members' tokens")
                .flex()
                .flex_col()
                .gap(Theme::space(3))
                .children(
                    tokens
                        .iter()
                        .enumerate()
                        .map(|(ix, m)| self.render_token(ix, m, cx)),
                )
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(section_label("Members' tokens", &t))
            .child(body)
    }

    fn render_token(
        &self,
        ix: usize,
        member: &MemberAiTokenDto,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let token = &member.token;
        let used = last_used(&self.tz, token);
        let revoke = member.clone();
        card(&t)
            .id(("workspace-ai-token", ix))
            .role(Role::ListItem)
            .aria_label(SharedString::from(format!(
                "{}'s token “{}”, last used {used}",
                member.user.display_name, token.name
            )))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(
                        div()
                            .text_size(px(t.size.body))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(token.name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(c.muted)
                            .child(format!(
                                "{} (@{})",
                                member.user.display_name, member.user.username
                            )),
                    ),
            )
            .child(
                property_list(&t)
                    .text_size(px(t.size.small))
                    .child(property_row("Reads", what_it_reads(token), &t))
                    .child(property_row("Last used", used, &t))
                    .child(property_row("Made", when(&self.tz, token.created_at), &t))
                    .child(property_row("Ends", day(&self.tz, token.expires_at), &t)),
            )
            .child(
                div().flex().justify_end().child(
                    danger_button(("workspace-ai-revoke", ix), "Revoke", &t).on_click(
                        cx.listener(move |this, _, _, cx| this.ask_to_revoke(&revoke, cx)),
                    ),
                ),
            )
    }
}
