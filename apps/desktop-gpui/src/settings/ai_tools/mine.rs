//! Settings › You › AI tools: your personal AI tokens. **Make a token** asks which
//! workspace it reads, a name, what it may read (messages, members, your private
//! channels), how long it lasts, and your password (and two-step code). The box that
//! follows hands the token over once, as configs to copy for an HTTP or a stdio AI tool;
//! the list shows each token and when it was last used, with Revoke and Revoke all.
//!
//! The token lives only in [`AiToolsPage::shown`] while its box is open: never drawn,
//! only copied, and dropped on Done, on leaving the tab ([`AiToolsPage::left`]) and with
//! Settings. Each visit to the tab is numbered: an answer that comes back on a later
//! visit (or after Settings closed) never shows its token, and says it was made.

use gpui::{AppContext as _, ClipboardItem, Context, Entity, EventEmitter, Subscription, Task};
use jiff::tz::TimeZone;
use yapp_client_core::ai_tokens::{NewAiToken, config_name};
use yapp_client_core::{ClientError, ClientHandle, two_factor};
use yapp_domain::{AccessTokenId, DisplayName, DisplayNameError, WorkspaceId};
use yapp_protocol::ai_tokens::{
    AiScope, AiTokenDto, AiTokensResponse, CreateAiTokenRequest, DEFAULT_EXPIRY_DAYS,
    MAX_NAME_CHARS,
};

use crate::confirm::{Ask, Confirmation};
use crate::dropdown::{Dropdown, DropdownOption, Picked};
use crate::errors;
use crate::remote::Remote;
use crate::shell::input_colors;
use crate::text_input::{Changed, Submit, TextInput};
use crate::theme::Theme;

/// What making a token says when a server that listed `mcp.v1` no longer takes it, or a
/// change is refused as by a server without AI tools.
pub const SWITCHED_OFF_OR_OLD: &str = "This server's AI tools may have been switched off \
    since you connected, or it may be older than this app.";

/// What the page asks of the settings panel around it.
pub enum AiToolsEvent {
    /// Ask this before doing it.
    Confirm(Confirmation),
}

impl EventEmitter<AiToolsEvent> for AiToolsPage {}

/// A token just made, while its box is open.
#[derive(Debug)]
pub struct Shown {
    /// Its `Debug` hides the token.
    pub new: NewAiToken,
    /// The workspace it reads, by name.
    pub workspace: String,
}

/// What a Copy button copies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Copyable {
    HttpConfig,
    StdioConfig,
    Token,
}

/// What the form holds when Make token is pressed.
pub struct TokenForm<'a> {
    pub workspace: Option<WorkspaceId>,
    pub name: &'a str,
    pub messages: bool,
    pub members: bool,
    pub private_channels: bool,
    pub expires_in_days: u16,
    pub password: &'a str,
    /// What's typed in the code field, when two-step sign-in is on.
    pub code: Option<&'a str>,
}

/// What Make token sends, or why it can't yet: by the server's rules for a name, and
/// with the password (and a code that looks like one when it's asked for).
pub fn new_token(form: &TokenForm<'_>) -> Result<CreateAiTokenRequest, String> {
    let workspace = form
        .workspace
        .ok_or_else(|| "Pick the workspace it reads.".to_owned())?;
    let name = DisplayName::parse(form.name).map_err(|e| match e {
        DisplayNameError::Empty => "Give the token a name.".to_owned(),
        DisplayNameError::TooLong => format!("Keep the name to {MAX_NAME_CHARS} characters."),
        DisplayNameError::Control => "The name can't hold hidden characters.".to_owned(),
    })?;
    if name.as_str().chars().count() > MAX_NAME_CHARS {
        return Err(format!("Keep the name to {MAX_NAME_CHARS} characters."));
    }
    if form.password.is_empty() {
        return Err("Enter your password.".to_owned());
    }
    let code = match form.code {
        None => None,
        Some(typed) => {
            Some(two_factor::code(typed).ok_or_else(|| two_factor::NOT_A_CODE.to_owned())?)
        }
    };
    let mut scopes = Vec::new();
    if form.messages {
        scopes.push(AiScope::MessagesRead);
    }
    if form.members {
        scopes.push(AiScope::MembersRead);
    }
    Ok(CreateAiTokenRequest {
        workspace_id: workspace,
        name: name.as_str().to_owned(),
        scopes,
        private_channels: form.private_channels,
        expires_in_days: form.expires_in_days,
        password: form.password.to_owned(),
        code,
    })
}

pub struct AiToolsPage {
    pub(in crate::settings) theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    pub(in crate::settings) tz: TimeZone,
    /// Your tokens, and the workspaces where you may make one.
    pub(in crate::settings) tokens: Remote<AiTokensResponse>,
    /// A workspace allowed AI tools or you held a token, as last fetched: Settings shows
    /// the tab. It stays while Settings is open, so revoking your last token doesn't take
    /// the page away from under you.
    seen_in_use: bool,
    /// The server lists `mcp.v1`: making a token is offered. Without it, your tokens can
    /// still be listed and revoked, so none is stranded when the operator switches AI
    /// tools off.
    pub(in crate::settings) can_make: bool,
    /// The server has no AI token routes at all: the page is never shown.
    unsupported: bool,
    /// Two-step sign-in is on (or the server asked for a code): the form asks for one.
    pub(in crate::settings) needs_code: bool,
    /// The New token form is open.
    pub(in crate::settings) form_open: bool,
    pub(in crate::settings) name: Entity<TextInput>,
    pub(in crate::settings) password: Entity<TextInput>,
    pub(in crate::settings) code: Entity<TextInput>,
    pub(in crate::settings) workspace_picker: Entity<Dropdown>,
    /// The workspaces a new token may read, by name.
    pub(in crate::settings) choices: Vec<(WorkspaceId, String)>,
    /// The one picked.
    pub(in crate::settings) workspace: Option<WorkspaceId>,
    pub(in crate::settings) messages: bool,
    pub(in crate::settings) members: bool,
    pub(in crate::settings) private_channels: bool,
    pub(in crate::settings) expires_in_days: u16,
    /// A token just made, to copy, this once.
    pub(in crate::settings) shown: Option<Shown>,
    /// The outcome of the last action: a confirmation or what went wrong.
    pub(in crate::settings) notice: Option<Result<String, String>>,
    /// An action is under way: others wait for it.
    pub(in crate::settings) busy: bool,
    /// Counts fetches, so an older answer never replaces a newer one.
    pub(in crate::settings) reloads: u64,
    /// Counts visits to the tab. An action's answer acts on the page only on the visit
    /// it was asked on.
    pub(in crate::settings) visit: u64,
    _subs: Vec<Subscription>,
    /// Fetches and actions. An action runs to its answer even after you leave the tab,
    /// so while Settings is open a token the server made is never lost without a word.
    /// Settings closing drops the page and these with it: an answer still on its way is
    /// dropped unseen, and its token shows in the list the next time.
    _tasks: Vec<Task<()>>,
}

impl AiToolsPage {
    /// The page. Nothing is fetched until [`Self::reload`].
    pub fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = input_colors(&theme);
        let name = cx.new(|cx| TextInput::new("Claude on my laptop", colors, cx));
        let password = cx.new(|cx| TextInput::new("Your password", colors, cx).masked());
        let code = cx.new(|cx| TextInput::new("123 456", colors, cx));
        let workspace_picker =
            cx.new(|cx| Dropdown::new("ai-token-workspace", "Workspace", theme, cx));
        let mut subs = Vec::new();
        for input in [&name, &password, &code] {
            subs.push(cx.subscribe(input, |this, _, _: &Submit, cx| this.create(cx)));
            // Typing clears what went wrong; the page emptying a field (a wrong password
            // cleared) doesn't.
            subs.push(cx.subscribe(input, |this, input, _: &Changed, cx| {
                if matches!(this.notice, Some(Err(_))) && !input.read(cx).text().is_empty() {
                    this.notice = None;
                    cx.notify();
                }
            }));
        }
        subs.push(
            cx.subscribe(&workspace_picker, |this, _, Picked(i): &Picked, cx| {
                this.workspace = this.choices.get(*i).map(|(id, _)| *id);
                cx.notify();
            }),
        );
        let can_make = client.server_has_ai_tools();
        AiToolsPage {
            theme,
            rt,
            client,
            tz: TimeZone::system(),
            tokens: Remote::Loading,
            seen_in_use: false,
            can_make,
            unsupported: false,
            needs_code: false,
            form_open: false,
            name,
            password,
            code,
            workspace_picker,
            choices: Vec::new(),
            workspace: None,
            messages: true,
            members: false,
            private_channels: false,
            expires_in_days: DEFAULT_EXPIRY_DAYS,
            shown: None,
            notice: None,
            busy: false,
            reloads: 0,
            visit: 0,
            _subs: subs,
            _tasks: Vec::new(),
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        let colors = input_colors(&theme);
        for input in [&self.name, &self.password, &self.code] {
            input.update(cx, |i, cx| i.set_colors(colors, cx));
        }
        self.workspace_picker
            .update(cx, |d, cx| d.set_theme(theme, cx));
        cx.notify();
    }

    /// Whether Settings shows the tab: once a workspace allows AI tools or you hold a
    /// token; and on a server with `mcp.v1` while the list couldn't be fetched, so its
    /// Try again is in reach. Never on a server without the routes.
    pub fn offered(&self) -> bool {
        let failed = matches!(self.tokens, Remote::Failed(_));
        !self.unsupported && (self.seen_in_use || (self.can_make && failed))
    }

    /// Fetch your tokens, and whether two-step sign-in is on.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.reloads += 1;
        let this_reload = self.reloads;
        let job = self.rt.spawn(async move { client.ai_tokens().await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let list = job.await;
            let _ = this.update(cx, |this, cx| {
                if this_reload == this.reloads {
                    let list = list.unwrap_or_else(|e| Err(ClientError::Server(e.to_string())));
                    this.list_answered(list, cx);
                }
            });
        }));
        if self.client.server_has_two_factor() {
            let client = self.client.clone();
            let job = self
                .rt
                .spawn(async move { client.two_factor_status().await });
            self._tasks.push(cx.spawn(async move |this, cx| {
                // Unknown stays as it was: the server asks for a code if it needs one.
                if let Ok(Ok(on)) = job.await {
                    let _ = this.update(cx, |this, cx| {
                        this.needs_code = on.is_some();
                        cx.notify();
                    });
                }
            }));
        }
    }

    /// The server's answer to fetching the list. One without the routes hides the page.
    pub(in crate::settings) fn list_answered(
        &mut self,
        list: Result<AiTokensResponse, ClientError>,
        cx: &mut Context<Self>,
    ) {
        match list {
            Ok(r) => self.loaded(Remote::Loaded(r), cx),
            Err(e) => {
                self.unsupported = matches!(e, ClientError::ServerOutdated);
                self.loaded(Remote::Failed(errors::user_message(&e, "the server")), cx);
            }
        }
    }

    /// The list as fetched.
    pub(in crate::settings) fn loaded(
        &mut self,
        tokens: Remote<AiTokensResponse>,
        cx: &mut Context<Self>,
    ) {
        if let Remote::Loaded(r) = &tokens {
            self.unsupported = false;
            self.seen_in_use |= !r.workspaces.is_empty() || !r.tokens.is_empty();
            let allowed = r.workspaces.clone();
            self.set_choices(&allowed, cx);
        }
        self.tokens = tokens;
        cx.notify();
    }

    /// The workspaces a new token may read, named as this app knows them; the pick stays
    /// if it's still there, else the first.
    fn set_choices(&mut self, allowed: &[WorkspaceId], cx: &mut Context<Self>) {
        self.choices = allowed
            .iter()
            .map(|id| (*id, self.workspace_name(*id)))
            .collect();
        let at = self
            .workspace
            .and_then(|w| self.choices.iter().position(|(id, _)| *id == w))
            .or((!self.choices.is_empty()).then_some(0));
        self.workspace = at.map(|i| self.choices[i].0);
        let options = self
            .choices
            .iter()
            .map(|(_, name)| DropdownOption::new(name.clone()))
            .collect();
        self.workspace_picker
            .update(cx, |d, cx| d.set_options(options, at, cx));
    }

    /// `workspace`'s name, as this app knows it.
    pub(in crate::settings) fn workspace_name(&self, workspace: WorkspaceId) -> String {
        self.client
            .workspaces()
            .ok()
            .and_then(|all| all.into_iter().find(|w| w.id == workspace))
            .map_or_else(|| "a workspace".to_owned(), |w| w.name)
    }

    // ---- leaving -------------------------------------------------------------------

    /// Settings showed another tab: the token on screen, what was typed, and the last
    /// notice are forgotten, and answers still on their way act only on the list.
    pub fn left(&mut self, cx: &mut Context<Self>) {
        self.visit += 1;
        self.shown = None;
        self.notice = None;
        self.close_form(cx);
    }

    /// Done: the token's box closes, and the token is forgotten.
    pub(in crate::settings) fn forget_shown(&mut self, cx: &mut Context<Self>) {
        self.shown = None;
        self.notice = None;
        cx.notify();
    }

    // ---- making one ----------------------------------------------------------------

    pub(in crate::settings) fn open_form(&mut self, cx: &mut Context<Self>) {
        self.form_open = true;
        self.notice = None;
        cx.notify();
    }

    /// Cancel: the form closes, and its complaint (a missing name, a wrong password)
    /// goes with it.
    pub(in crate::settings) fn cancel_form(&mut self, cx: &mut Context<Self>) {
        self.notice = None;
        self.close_form(cx);
    }

    /// Close the form and forget what was typed in it.
    pub(in crate::settings) fn close_form(&mut self, cx: &mut Context<Self>) {
        self.form_open = false;
        for input in [&self.name, &self.password, &self.code] {
            input.update(cx, |i, cx| i.set_text("", cx));
        }
        self.messages = true;
        self.members = false;
        self.private_channels = false;
        self.expires_in_days = DEFAULT_EXPIRY_DAYS;
        cx.notify();
    }

    pub(in crate::settings) fn create(&mut self, cx: &mut Context<Self>) {
        if self.busy || !self.form_open || !self.can_make {
            return;
        }
        let req = {
            let code = self.code.read(cx).text();
            new_token(&TokenForm {
                workspace: self.workspace,
                name: self.name.read(cx).text(),
                messages: self.messages,
                members: self.members,
                private_channels: self.private_channels,
                expires_in_days: self.expires_in_days,
                password: self.password.read(cx).text(),
                code: self.needs_code.then_some(code),
            })
        };
        let req = match req {
            Ok(req) => req,
            Err(why) => {
                self.notice = Some(Err(why));
                cx.notify();
                return;
            }
        };
        let workspace = self.workspace_name(req.workspace_id);
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.create_ai_token(req).await });
        let visit = self.visit;
        self.busy = true;
        self.notice = None;
        self._tasks.push(cx.spawn(async move |this, cx| {
            let made = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                let made = made.unwrap_or_else(|e| Err(ClientError::Server(e.to_string())));
                this.token_answered(visit, workspace, made, cx);
            });
        }));
        cx.notify();
    }

    /// The answer to Make token, asked on `visit`, for `workspace`. The token is shown
    /// only on that visit; otherwise it's dropped, and the page says it was made.
    pub(in crate::settings) fn token_answered(
        &mut self,
        visit: u64,
        workspace: String,
        made: Result<NewAiToken, ClientError>,
        cx: &mut Context<Self>,
    ) {
        let here = visit == self.visit;
        match made {
            Ok(new) if here => {
                self.close_form(cx);
                self.notice = Some(Ok(format!(
                    "“{}” is ready. Copy it now: it's shown only once.",
                    new.token.name
                )));
                self.shown = Some(Shown { new, workspace });
                self.reload(cx);
            }
            Ok(new) => {
                self.notice = Some(Err(format!(
                    "Your token “{}” was made after you left this page, so it isn't shown. \
                     Revoke it below and make another.",
                    new.token.name
                )));
                self.reload(cx);
            }
            Err(e) if here => {
                // Typed again for each try: the code is used up or wrong either way.
                for input in [&self.password, &self.code] {
                    input.update(cx, |i, cx| i.set_text("", cx));
                }
                if matches!(e, ClientError::TwoFactorRequired) {
                    self.needs_code = true;
                }
                let why = failure(&e);
                self.notice = Some(Err(match refused(&e) {
                    true => why,
                    false => {
                        // The answer was lost, not a no: the token may exist.
                        self.reload(cx);
                        format!("{why} It may have been made anyway: check Your tokens below.")
                    }
                }));
            }
            Err(e) => {
                if !refused(&e) {
                    self.reload(cx);
                }
            }
        }
        cx.notify();
    }

    // ---- revoking ------------------------------------------------------------------

    pub(in crate::settings) fn ask_to_revoke(
        &mut self,
        token: &AiTokenDto,
        cx: &mut Context<Self>,
    ) {
        let (id, name) = (token.id, token.name.clone());
        let workspace = self.workspace_name(token.workspace_id);
        let ask = Ask {
            title: format!("Revoke “{name}”?"),
            detail: format!(
                "Whatever AI tool uses it can't read {workspace} any more, from its next \
                 request. You can make another."
            ),
            action: "Revoke",
        };
        let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
            this.revoke(Some(id), cx)
        });
        cx.emit(AiToolsEvent::Confirm(confirmation));
    }

    pub(in crate::settings) fn ask_to_revoke_all(&mut self, cx: &mut Context<Self>) {
        let ask = Ask {
            title: "Revoke all your AI tokens?".into(),
            detail: "Every AI tool using one of your tokens loses its access at once, in every \
                     workspace. You can make new ones."
                .into(),
            action: "Revoke all",
        };
        let confirmation =
            Confirmation::new(ask, cx, |this: &mut Self, _, cx| this.revoke(None, cx));
        cx.emit(AiToolsEvent::Confirm(confirmation));
    }

    /// Revoke `id`, or all of yours when `None`.
    fn revoke(&mut self, id: Option<AccessTokenId>, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.notice = None;
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            match id {
                Some(id) => client.revoke_ai_token(id).await,
                None => client.revoke_all_ai_tokens().await,
            }
        });
        let visit = self.visit;
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                let done = match done {
                    Ok(Ok(())) => Ok(()),
                    Ok(Err(e)) => Err(failure(&e)),
                    Err(e) => Err(e.to_string()),
                };
                this.revoke_answered(id, visit, done, cx);
            });
        }));
        cx.notify();
    }

    /// The answer to revoking `id` (all of yours when `None`), asked on `visit`.
    pub(in crate::settings) fn revoke_answered(
        &mut self,
        id: Option<AccessTokenId>,
        visit: u64,
        done: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        // A token on screen that was just revoked is no use now; one that wasn't stays.
        let gone = id.is_none() || self.shown.as_ref().map(|s| s.new.token.id) == id;
        if done.is_ok() && gone {
            self.shown = None;
        }
        if visit == self.visit {
            self.notice = Some(match done {
                Ok(()) if id.is_some() => Ok("Revoked.".into()),
                Ok(()) => Ok("All your AI tokens are revoked.".into()),
                Err(why) => Err(why),
            });
        }
        self.reload(cx);
    }

    // ---- the token -------------------------------------------------------------------

    pub(in crate::settings) fn copy(&mut self, what: Copyable, cx: &mut Context<Self>) {
        let Some(shown) = &self.shown else {
            return;
        };
        let name = config_name(&shown.workspace);
        let (text, said) = match what {
            Copyable::HttpConfig => (shown.new.http_config(&name), "HTTP config copied."),
            Copyable::StdioConfig => (shown.new.stdio_config(&name), "stdio config copied."),
            Copyable::Token => (shown.new.secret().to_owned(), "Token copied."),
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.notice = Some(Ok(said.into()));
        cx.notify();
    }

    pub(in crate::settings) fn set_expiry(&mut self, days: u16, cx: &mut Context<Self>) {
        self.expires_in_days = days;
        cx.notify();
    }

    pub(in crate::settings) fn flip(&mut self, what: Flip, cx: &mut Context<Self>) {
        let flag = match what {
            Flip::Messages => &mut self.messages,
            Flip::Members => &mut self.members,
            Flip::PrivateChannels => &mut self.private_channels,
        };
        *flag = !*flag;
        cx.notify();
    }
}

/// A choice on the form that's on or off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flip {
    Messages,
    Members,
    PrivateChannels,
}

/// Whether `e` is the server (or this app) saying no, so nothing was made; otherwise the
/// answer was lost on the way and a token may exist.
fn refused(e: &ClientError) -> bool {
    matches!(
        e,
        ClientError::WrongPassword
            | ClientError::TwoFactorRequired
            | ClientError::Refused(_)
            | ClientError::Forbidden
            | ClientError::NotFound
            | ClientError::RateLimited { .. }
            | ClientError::ServerOutdated
            | ClientError::InvalidName(_)
    )
}

/// Why making or revoking a token failed, in the page's words.
fn failure(e: &ClientError) -> String {
    match e {
        ClientError::WrongPassword => "That password is wrong.".into(),
        ClientError::ServerOutdated => SWITCHED_OFF_OR_OLD.into(),
        ClientError::Forbidden => {
            "That workspace doesn't let AI tools read any more. Its owner or admins turned \
             them off."
                .into()
        }
        other => errors::user_message(other, "the server"),
    }
}
