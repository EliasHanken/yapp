//! A workspace's welcome page (beta slice 6, docs/plans/2026-12-18-beta-slice6.md): what
//! the workspace is, its rules and where to start, in a sheet with a heading structure.
//! Where rules wait for you, it ends with "I agree to the rules of …", a real button that
//! says what it agrees to; the composer stays closed until then, and in a call there you
//! listen without being heard. The sheet opens by itself once per run when you open a
//! workspace whose rules wait for you, and from the workspace's menu and the palette at any
//! time. Everything in it is plain text: no links,
//! mentions or formatting.

use std::collections::HashSet;

use gpui::{
    AnyElement, App, AppContext as _, Context, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div, prelude::FluentBuilder as _,
    px,
};
use yapp_client_core::ClientHandle;
use yapp_domain::{ChannelId, WorkspaceId};
use yapp_protocol::welcome::WelcomeDto;

use crate::form;
use crate::icons::{Icon, icon};
use crate::remote::Remote;
use crate::shell::{ModalKind, Shell};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::problem::problem;

/// What the sheet asks of the shell.
pub(crate) enum WelcomeEvent {
    Close,
    /// Open this suggested channel (the sheet closes).
    OpenChannel(ChannelId),
    /// You agreed to the rules: the composer opens.
    Agreed,
}

pub(crate) struct WelcomeSheet {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    workspace: WorkspaceId,
    workspace_name: String,
    page: Remote<WelcomeDto>,
    busy: bool,
    error: Option<String>,
    focus: FocusHandle,
    _task: Option<Task<()>>,
}

impl EventEmitter<WelcomeEvent> for WelcomeSheet {}

impl Focusable for WelcomeSheet {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl WelcomeSheet {
    pub(crate) fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        workspace: WorkspaceId,
        workspace_name: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut sheet = WelcomeSheet {
            theme,
            rt,
            client,
            workspace,
            workspace_name,
            page: Remote::Loading,
            busy: false,
            error: None,
            focus: cx.focus_handle(),
            _task: None,
        };
        sheet.load(cx);
        sheet
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let (client, ws) = (self.client.clone(), self.workspace);
        let job = self.rt.spawn(async move { client.welcome(ws).await });
        self._task = Some(cx.spawn(async move |this, cx| {
            let page = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                this.page = page;
                cx.notify();
            });
        }));
    }

    /// Agree to the version shown. If it changed meanwhile, the server says so: the
    /// page is read again, with what it said.
    fn agree(&mut self, cx: &mut Context<Self>) {
        let Remote::Loaded(page) = &self.page else {
            return;
        };
        if self.busy {
            return;
        }
        let (client, ws, version) = (self.client.clone(), self.workspace, page.rules_version);
        let job = self
            .rt
            .spawn(async move { client.accept_rules(ws, version).await });
        self.busy = true;
        self.error = None;
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match Remote::from_result(result) {
                    Remote::Loaded(()) => cx.emit(WelcomeEvent::Agreed),
                    // Most likely the rules changed meanwhile: show what's current.
                    Remote::Failed(why) => {
                        this.error = Some(why);
                        this.page = Remote::Loading;
                        this.load(cx);
                    }
                    Remote::Loading => {}
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

/// Whether a page has anything to show.
pub(crate) fn has_content(page: &WelcomeDto) -> bool {
    !page.description.is_empty() || !page.rules.is_empty() || !page.suggested.is_empty()
}

/// "I agree to the rules of {workspace}": the button's words and its name.
pub(crate) fn agree_label(workspace: &str) -> String {
    format!("I agree to the rules of {workspace}")
}

/// When the rules last changed, as "Updated 18 Dec".
fn updated(page: &WelcomeDto) -> Option<String> {
    let at = crate::local_time::wall_clock(page.rules_changed_at?);
    let day = at
        .format(time::macros::format_description!(
            "[day padding:none] [month repr:short]"
        ))
        .ok()?;
    Some(format!("Updated {day}"))
}

/// A heading of `level` (1 for the page's title, 2 for its parts).
fn heading(id: &'static str, text: impl Into<SharedString>, level: usize, t: &Theme) -> AnyElement {
    let text = text.into();
    div()
        .id(id)
        .role(Role::Heading)
        .aria_level(level)
        .aria_label(text.clone())
        .text_color(t.colors.text)
        .font_weight(FontWeight::SEMIBOLD)
        .when(level == 1, |d| d.text_size(px(t.size.title)))
        .child(text)
        .into_any_element()
}

/// Plain text, one paragraph per line.
fn paragraphs(id: &'static str, text: &str, t: &Theme) -> AnyElement {
    div()
        .id(id)
        .flex()
        .flex_col()
        .gap(Theme::space(1))
        .text_color(t.colors.text)
        .children(
            text.lines()
                .map(|line| div().min_h(px(t.size.small)).child(line.to_owned())),
        )
        .into_any_element()
}

/// The page's parts, under the title: About, Rules and Where to start.
pub(crate) fn render_page(
    page: &WelcomeDto,
    t: &Theme,
    open: impl Fn(ChannelId) -> Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut App)>,
) -> Vec<AnyElement> {
    let c = t.colors;
    let mut parts = Vec::new();
    if !has_content(page) {
        parts.push(
            div()
                .text_color(c.muted)
                .child("There's no welcome page here yet.")
                .into_any_element(),
        );
        return parts;
    }
    if !page.description.is_empty() {
        parts.push(heading("welcome-about", "About", 2, t));
        parts.push(paragraphs("welcome-description", &page.description, t));
    }
    if !page.rules.is_empty() {
        parts.push(heading("welcome-rules", "Rules", 2, t));
        parts.push(paragraphs("welcome-rules-text", &page.rules, t));
        if let Some(updated) = updated(page) {
            parts.push(
                div()
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .child(updated)
                    .into_any_element(),
            );
        }
    }
    if !page.suggested.is_empty() {
        parts.push(heading("welcome-start", "Where to start", 2, t));
        parts.push(
            div()
                .flex()
                .flex_col()
                .gap(Theme::space(1))
                .children(page.suggested.iter().enumerate().map(|(i, s)| {
                    let label = format!("Open #{}", s.name);
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div().flex().child(
                                button::ghost_button(("welcome-open", i), label, t)
                                    .on_click(open(s.channel_id)),
                            ),
                        )
                        .when(!s.topic.is_empty(), |d| {
                            d.child(
                                div()
                                    .px(Theme::space(2))
                                    .text_size(px(t.size.caption))
                                    .text_color(c.muted)
                                    .child(s.topic.clone()),
                            )
                        })
                }))
                .into_any_element(),
        );
    }
    parts
}

impl Render for WelcomeSheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let title = format!("Welcome to {}", self.workspace_name);
        let entity = cx.entity().downgrade();
        let body: Vec<AnyElement> = match &self.page {
            Remote::Loading => vec![
                div()
                    .text_color(c.muted)
                    .child("Loading…")
                    .into_any_element(),
            ],
            Remote::Failed(why) => {
                vec![problem(why.clone(), &t).into_any_element()]
            }
            Remote::Loaded(page) => render_page(page, &t, |channel| {
                let entity = entity.clone();
                Box::new(move |_, _, cx| {
                    let _ = entity.update(cx, |_, cx| cx.emit(WelcomeEvent::OpenChannel(channel)));
                })
            }),
        };
        let must_accept = matches!(&self.page, Remote::Loaded(p) if p.must_accept);
        let agreed = matches!(&self.page, Remote::Loaded(p)
            if !p.must_accept && !p.rules.is_empty() && p.accepted_version == p.rules_version);
        let agree = agree_label(&self.workspace_name);
        form::trap_focus(div().id("welcome-page"), &self.focus)
            .role(Role::Dialog)
            .aria_label(SharedString::from(title.clone()))
            .w(px(480.0))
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
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(icon(Icon::Info, t.layout.icon, c.accent_text))
                    .child(heading("welcome-title", title, 1, &t)),
            )
            .child(
                div()
                    .id("welcome-body")
                    .flex()
                    .flex_col()
                    .gap(Theme::space(2))
                    .max_h(px(420.0))
                    .overflow_y_scroll()
                    .children(body),
            )
            .when_some(self.error.clone(), |d, e| d.child(problem(e, &t)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(Theme::space(2))
                    .when(agreed, |d| {
                        d.child(
                            div()
                                .flex_1()
                                .text_color(c.muted)
                                .child("You agreed to these rules."),
                        )
                    })
                    .child(
                        button::secondary_button(
                            "welcome-close",
                            if must_accept { "Not now" } else { "Close" },
                            &t,
                        )
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(WelcomeEvent::Close))),
                    )
                    .when(must_accept, |d| {
                        d.child(
                            button::primary_button("welcome-agree", agree, !self.busy, &t)
                                .on_click(cx.listener(|this, _, _, cx| this.agree(cx))),
                        )
                    }),
            )
    }
}

/// Why something is closed to you while rules wait: `to` is what agreeing opens.
fn rules_line(workspace: &str, to: &str) -> String {
    format!("Agree to the rules of {workspace} to {to}.")
}

/// The button that opens the rules, wherever they hold you back.
const READ_THE_RULES: &str = "Read the rules";

/// Under the voice bar's lines: why you aren't heard, and the way to the rules (`read`).
fn call_rules_note(
    workspace: &str,
    t: &Theme,
    read: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let c = t.colors;
    div()
        .id("call-rules-note")
        .role(Role::Group)
        .aria_label("Rules to agree to")
        .flex()
        .flex_wrap()
        .gap(Theme::space(2))
        .pt(px(2.0))
        .text_size(px(t.size.caption))
        .child(
            div()
                .text_color(c.warning)
                .child(rules_line(workspace, "speak")),
        )
        .child(form::link("call-read-the-rules", READ_THE_RULES, c.accent_text, t).on_click(read))
        .into_any_element()
}

/// Which workspaces' welcome pages opened by themselves this run.
#[derive(Default)]
pub(crate) struct ShownThisRun(HashSet<WorkspaceId>);

impl Shell {
    /// The open workspace, its id and name.
    fn open_workspace(&self) -> Option<(WorkspaceId, String)> {
        self.workspaces
            .get(self.ws_ix)
            .map(|w| (w.id, w.name.clone()))
    }

    /// Whether the open channel's workspace has rules waiting for you.
    pub(crate) fn rules_wait_here(&self) -> bool {
        self.channel
            .and_then(|ch| self.workspace_of(ch))
            .is_some_and(|ws| self.client.rules_pending(ws))
    }

    /// The welcome page of the open workspace (its menu, the Welcome page, the palette, the composer).
    pub(crate) fn open_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((ws, name)) = self.open_workspace() {
            self.open_welcome_of(ws, name, window, cx);
        }
    }

    /// The welcome page of the workspace at `ix`.
    pub(crate) fn open_welcome_in(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ws) = self.workspaces.get(ix) {
            self.open_welcome_of(ws.id, ws.name.clone(), window, cx);
        }
    }

    fn open_welcome_of(
        &mut self,
        ws: WorkspaceId,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let sheet = cx.new(|cx| WelcomeSheet::new(rt, client, theme, ws, name, cx));
        let sub = cx.subscribe_in(
            &sheet,
            window,
            |this, _, event: &WelcomeEvent, window, cx| match event {
                WelcomeEvent::Close | WelcomeEvent::Agreed => this.close_modal(window, cx),
                WelcomeEvent::OpenChannel(channel) => {
                    this.close_modal(window, cx);
                    this.select_channel(*channel, cx);
                }
            },
        );
        self.open_modal(ModalKind::Welcome, sheet, sub, window, cx);
    }

    /// While drawing: if rules wait for you in the open workspace and its page hasn't
    /// opened by itself this run, open it, once nothing else is open.
    pub(crate) fn welcome_when_due(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_modal() || !self.client.server_has_welcome() || !self.rules_wait_here() {
            return;
        }
        let Some((ws, _)) = self.open_workspace() else {
            return;
        };
        if !self.welcome_shown.0.insert(ws) {
            return;
        }
        cx.defer_in(window, |this, window, cx| this.open_welcome(window, cx));
    }

    /// In place of the composer while rules wait for you: what to do, and the way there.
    pub(crate) fn render_rules_note(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.rules_wait_here() {
            return None;
        }
        let (_, name) = self.open_workspace()?;
        let t = self.theme;
        Some(
            div()
                .id("rules-note")
                .role(Role::Group)
                .aria_label("Rules to agree to")
                .flex_none()
                .flex()
                .items_center()
                .gap(Theme::space(3))
                .px(Theme::space(4))
                .py(Theme::space(3))
                .border_t_1()
                .border_color(t.colors.line)
                .text_size(px(t.size.small))
                .text_color(t.colors.muted)
                .child(div().flex_1().min_w_0().child(rules_line(&name, "post")))
                .child(
                    button::primary_button("read-the-rules", READ_THE_RULES, true, &t)
                        .on_click(cx.listener(|this, _, window, cx| this.open_welcome(window, cx))),
                )
                .into_any_element(),
        )
    }

    /// Why you can't speak in `call`, if it's that rules wait for you there.
    pub(crate) fn rules_before_speaking(&self, call: ChannelId) -> Option<String> {
        let ws = self.workspace_of(call)?;
        let name = &self.workspaces.iter().find(|w| w.id == ws)?.name;
        (self.client.rules_pending(ws)).then(|| rules_line(name, "speak"))
    }

    /// In the voice bar while rules wait for you in the workspace of the call you're in:
    /// why you're muted, and the way there, whichever workspace is open.
    pub(crate) fn render_call_rules_note(
        &self,
        call: ChannelId,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let ws = self.workspace_of(call)?;
        if !self.client.rules_pending(ws) {
            return None;
        }
        let name = self.workspaces.iter().find(|w| w.id == ws)?.name.clone();
        let of = name.clone();
        let read = cx.listener(move |this, _, window, cx| {
            this.open_welcome_of(ws, of.clone(), window, cx);
        });
        Some(call_rules_note(&name, &self.theme, read))
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use yapp_protocol::welcome::SuggestedChannelDto;

    use super::*;
    use crate::a11y_tree;

    fn page() -> WelcomeDto {
        WelcomeDto {
            description: "A place for board games.".into(),
            rules: "Be kind.\nNo spam.".into(),
            rules_version: 2,
            rules_changed_at: None,
            accepted_version: 1,
            must_accept: true,
            suggested: vec![SuggestedChannelDto {
                channel_id: ChannelId::new(),
                name: "help".into(),
                topic: "Ask anything".into(),
            }],
        }
    }

    struct Page(WelcomeDto);

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(true);
            div()
                .child(heading("welcome-title", "Welcome to Games", 1, &t))
                .children(render_page(&self.0, &t, |_| Box::new(|_, _, _| {})))
                .child(button::primary_button(
                    "welcome-agree",
                    agree_label("Games"),
                    true,
                    &t,
                ))
        }
    }

    #[gpui::test]
    fn the_welcome_page_has_headings(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Page(page()));
        let tree = a11y_tree::tree(cx);
        let headings: Vec<&str> = tree
            .with_role("Heading")
            .iter()
            .filter_map(|h| h.label.as_deref())
            .collect();
        assert_eq!(
            headings,
            ["Welcome to Games", "About", "Rules", "Where to start"]
        );
        assert_eq!(
            tree.labelled("Open #help").role,
            "Button",
            "a suggestion is a button that says where it goes"
        );
    }

    #[gpui::test]
    fn the_agree_button_names_the_workspace(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Page(page()));
        let tree = a11y_tree::tree(cx);
        let agree = tree.labelled("I agree to the rules of Games");
        assert_eq!(agree.role, "Button");
    }

    #[test]
    fn rules_hold_you_back_in_the_same_words_everywhere() {
        assert_eq!(
            rules_line("Games", "post"),
            "Agree to the rules of Games to post."
        );
        assert_eq!(
            rules_line("Games", "speak"),
            "Agree to the rules of Games to speak."
        );
    }

    struct Silenced;

    impl Render for Silenced {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            call_rules_note("Games", &Theme::load(true), |_, _, _| {})
        }
    }

    #[gpui::test]
    fn someone_silenced_by_rules_can_read_them_from_the_call(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Silenced);
        let tree = a11y_tree::tree(cx);
        tree.labelled("Rules to agree to");
        tree.labelled("Read the rules");
    }

    #[test]
    fn an_empty_page_has_nothing_to_show() {
        let empty = WelcomeDto {
            description: String::new(),
            rules: String::new(),
            suggested: Vec::new(),
            ..page()
        };
        assert!(!has_content(&empty));
        assert!(has_content(&page()));
    }
}
