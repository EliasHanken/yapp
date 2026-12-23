//! Settings › Account › Passkeys (`passkeys.v1`, docs/plans/2026-12-22-passkeys.md):
//! your passkeys, adding one, naming and removing them, and which ones a password change
//! keeps. Hidden on a server without them.
//!
//! **Add a passkey** asks for the password (and the two-step code, when that's on), opens
//! a page of the server's in the browser, and waits here. Back from the browser, the new
//! one gets a name. The page's address is a secret while it lasts: it's opened, never
//! shown.

mod view;

#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::future::Future;

use gpui::{App, AppContext as _, Context, Entity, EventEmitter, Focusable as _, Subscription};
use gpui::{ScrollHandle, Task, Window};
use jiff::tz::TimeZone;
use tokio::sync::broadcast::error::RecvError;
use tokio::task::AbortHandle;
use yapp_client_core::passkeys::PasskeyPage;
use yapp_client_core::{ClientError, ClientEvent, ClientHandle, ConnectionState};
use yapp_domain::PasskeyId;
use yapp_protocol::passkeys::PasskeyDto;

use super::in_view::InView;
use crate::errors;
use crate::form;
use crate::in_browser::InBrowser;
use crate::remote::Remote;
use crate::shell::input_colors;
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;

/// What the panel hears from the section.
pub(super) enum PasskeysEvent {
    /// Esc in a field: Settings closes, as from its other fields.
    Dismiss,
}

impl EventEmitter<PasskeysEvent> for PasskeysSection {}

/// What's under the list.
enum Step {
    /// The Add button.
    List,
    /// Adding: the password first, and the code.
    Password,
    /// Adding: the page is open in the browser.
    Browser(InBrowser),
    /// Naming one: just added, or named again.
    Name { id: PasskeyId, new: bool },
    /// Removing one, with the password.
    Remove(PasskeyId),
}

pub(super) struct PasskeysSection {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    tz: TimeZone,
    list: Remote<Vec<PasskeyDto>>,
    step: Step,
    /// Where the step is on the page.
    step_in_view: InView,
    /// Two-step sign-in is on (or the server asked for a code): adding asks for one.
    needs_code: bool,
    password: Entity<TextInput>,
    code: Entity<TextInput>,
    name: Entity<TextInput>,
    /// Unticked where the password is changed: these go with the old one.
    let_go: HashSet<PasskeyId>,
    /// How the last step ended: a confirmation or what went wrong.
    notice: Option<Result<String, String>>,
    busy: bool,
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

/// Words for a failed step.
fn problem_text(e: &ClientError) -> String {
    match e {
        ClientError::WrongPassword => "That password is wrong.".into(),
        ClientError::NotFound => "That passkey is gone already.".into(),
        other => errors::user_message(other, "the server"),
    }
}

/// What a passkey just added says, before it's named. `codes_needed`: the account has no
/// recovery codes, which are the way back in without the password.
fn added_note(codes_needed: bool) -> String {
    let added = "Passkey added. Next time you can sign in with it, without your password or \
        a code.";
    match codes_needed {
        true => format!(
            "{added} You have no recovery codes left: make new ones below, so you can get \
             back in if you lose your devices and forget your password."
        ),
        false => added.to_owned(),
    }
}

/// Why a password change waits.
const NOT_CONNECTED: &str = "YAPP is still connecting to the server. Try again in a moment.";
const STILL_LOADING: &str = "Your passkeys are still loading. Try again in a moment.";

/// What a removed one says.
const REMOVED: &str = "Removed: it can't sign in any more. Devices it signed in stay signed \
    in: sign out any that aren't yours in Settings › Devices. It's still in your computer's \
    password settings or on your key, where you can delete it too.";

impl PasskeysSection {
    /// The section, reading the list where the server has them.
    pub(super) fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        page: ScrollHandle,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = input_colors(&theme);
        let password = cx.new(|cx| TextInput::new("Your password", colors, cx).masked());
        let code = cx.new(|cx| TextInput::new("123456", colors, cx));
        let name = cx.new(|cx| TextInput::new("Touch ID on my laptop", colors, cx));
        let mut subs = Vec::new();
        for input in [&password, &code, &name] {
            subs.push(
                cx.subscribe_in(input, window, |this, _, _: &Submit, window, cx| {
                    this.submit(window, cx)
                }),
            );
            subs.push(cx.subscribe(input, |_, _, _: &Cancel, cx| {
                cx.emit(PasskeysEvent::Dismiss)
            }));
        }
        subs.push(cx.subscribe(&code, |_, code, _: &Changed, cx| {
            code.update(cx, |code, cx| {
                let kept = form::code_digits(code.text());
                if kept != code.text() {
                    code.set_text(kept, cx);
                }
            })
        }));
        let mut section = PasskeysSection {
            theme,
            rt,
            client,
            tz: TimeZone::system(),
            list: Remote::Loading,
            step: Step::List,
            step_in_view: InView::on(page),
            needs_code: false,
            password,
            code,
            name,
            let_go: HashSet::new(),
            notice: None,
            busy: false,
            _subs: subs,
            _tasks: Vec::new(),
        };
        section.follow_list(cx);
        section.listen(cx);
        section.load(window, cx);
        section
    }

    /// The list as the client pretends it, for tests without a server.
    #[cfg(test)]
    pub(super) fn pretend_read(&mut self, cx: &mut Context<Self>) {
        self.follow_list(cx);
    }

    pub(super) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        let colors = input_colors(&theme);
        for input in [&self.password, &self.code, &self.name] {
            input.update(cx, |i, cx| i.set_colors(colors, cx));
        }
        cx.notify();
    }

    /// Run `job` on the runtime, then `then` with its answer; not if it was stopped.
    fn run<T: Send + 'static>(
        &mut self,
        job: impl Future<Output = Result<T, ClientError>> + Send + 'static,
        window: &Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<T, ClientError>, &mut Window, &mut Context<Self>) + 'static,
    ) -> AbortHandle {
        let job = self.rt.spawn(job);
        let stop = job.abort_handle();
        self._tasks.push(cx.spawn_in(window, async move |this, cx| {
            let answer = match job.await {
                Ok(answer) => answer,
                Err(e) if e.is_cancelled() => return,
                Err(e) => Err(ClientError::Server(e.to_string())),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                then(this, answer, window, cx);
                cx.notify();
            });
        }));
        stop
    }

    /// Read the list, and whether adding asks for a two-step code.
    fn load(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.client.server_has_passkeys() {
            return;
        }
        let client = self.client.clone();
        let read = async move { client.refresh_passkeys().await };
        self.run(read, window, cx, |this, list, _, cx| match list {
            Ok(_) => this.follow_list(cx),
            // One read before still shows.
            Err(e) => this.list.fail_if_loading(&problem_text(&e)),
        });
        if self.client.server_has_two_factor() {
            let client = self.client.clone();
            let status = async move { client.two_factor_status().await };
            self.run(status, window, cx, |this, since, _, _| {
                // Unknown stays as it was: the server asks for a code if it needs one.
                if let Ok(since) = since {
                    this.needs_code = since.is_some();
                }
            });
        }
    }

    fn retry(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.list.retry() {
            self.load(window, cx);
            cx.notify();
        }
    }

    /// Show the list as the client holds it. One being named or removed that's gone,
    /// removed on another device, ends that.
    fn follow_list(&mut self, cx: &mut Context<Self>) {
        let Some(list) = self.client.passkeys() else {
            return;
        };
        let there = |id: &PasskeyId| list.iter().any(|p| p.id == *id);
        self.let_go.retain(there);
        if let Step::Name { id, .. } | Step::Remove(id) = &self.step
            && !there(id)
        {
            self.step = Step::List;
        }
        self.list = Remote::Loaded(list);
        cx.notify();
    }

    /// Follow the list while Settings is open: one added, named or removed anywhere.
    fn listen(&mut self, cx: &mut Context<Self>) {
        let mut events = self.client.events();
        self._tasks.push(cx.spawn(async move |this, cx| {
            loop {
                match events.recv().await {
                    Ok(
                        ClientEvent::PasskeysChanged
                        | ClientEvent::Connection(ConnectionState::Online),
                    )
                    | Err(RecvError::Lagged(_)) => {}
                    Ok(_) => continue,
                    Err(RecvError::Closed) => return,
                }
                if this.update(cx, |this, cx| this.follow_list(cx)).is_err() {
                    return;
                }
            }
        }));
    }

    /// The name of the passkey `id`.
    fn name_of(&self, id: PasskeyId) -> String {
        (self.list.loaded().into_iter().flatten())
            .find(|p| p.id == id)
            .map_or_else(|| "this passkey".into(), |p| p.name.clone())
    }

    // ---- the steps -----------------------------------------------------------------

    /// Go to `step`, all of it in view, with nothing left in its fields and the first one
    /// ready to type in.
    fn go(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        self.step = step;
        for input in [&self.password, &self.code, &self.name] {
            input.update(cx, |i, cx| i.clear(window, cx));
        }
        let first = match self.step {
            Step::Password | Step::Remove(_) => Some(&self.password),
            Step::Name { .. } => Some(&self.name),
            Step::List | Step::Browser(_) => None,
        };
        if !matches!(self.step, Step::List) {
            self.step_in_view.ask();
        }
        if let Some(input) = first {
            window.focus(&input.focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// Open `step` from the list, or go back to it. Not while an answer is on its way.
    fn open(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.notice = None;
        self.go(step, window, cx);
    }

    /// Give the passkey `id` another name, starting from the one it has.
    fn open_rename(&mut self, id: PasskeyId, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.open(Step::Name { id, new: false }, window, cx);
        let name = self.name_of(id);
        self.name.update(cx, |i, cx| i.set_text(name, cx));
    }

    /// Enter in a field, or the step's main button.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.notice = None;
        match self.step {
            Step::Password => self.start_adding(window, cx),
            Step::Name { id, .. } => self.rename(id, window, cx),
            Step::Remove(id) => self.remove(id, window, cx),
            Step::List | Step::Browser(_) => {}
        }
        cx.notify();
    }

    /// The password typed, or a word that there's none.
    fn typed_password(&mut self, cx: &App) -> Option<String> {
        let password = self.password.read(cx).text().to_owned();
        if password.is_empty() {
            self.notice = Some(Err("Enter your password.".into()));
            return None;
        }
        Some(password)
    }

    /// Something typed didn't work: say why, and empty the field that has to be typed
    /// again. A code works once, so always that one.
    fn failed(&mut self, e: &ClientError, window: &Window, cx: &mut Context<Self>) {
        self.notice = Some(Err(problem_text(e)));
        self.code.update(cx, |c, cx| c.clear(window, cx));
        if matches!(e, ClientError::WrongPassword) {
            self.password.update(cx, |p, cx| p.clear(window, cx));
        }
    }

    fn start_adding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(password) = self.typed_password(cx) else {
            return;
        };
        let code = (self.needs_code).then(|| self.code.read(cx).text().to_owned());
        self.busy = true;
        let client = self.client.clone();
        let start = async move {
            client
                .start_adding_passkey(&password, code.as_deref())
                .await
        };
        self.run(start, window, cx, |this, adding, window, cx| {
            this.busy = false;
            match adding {
                Ok(adding) => this.wait_for_browser(adding, window, cx),
                Err(e) => {
                    this.needs_code |= matches!(e, ClientError::TwoFactorRequired);
                    this.failed(&e, window, cx);
                }
            }
        });
    }

    /// Open the page, and wait for what it hands back.
    fn wait_for_browser(
        &mut self,
        adding: PasskeyPage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let address = adding.address().to_owned();
        let client = self.client.clone();
        let finish = async move {
            let made = client.finish_adding_passkey(adding).await?;
            let all = client.passkeys().unwrap_or_default();
            let first = all.iter().filter(|p| p.works).count() == 1;
            let codes_needed = first && client.recovery_codes_needed().await == Some(true);
            Ok((made, codes_needed))
        };
        let waiting = self.run(finish, window, cx, |this, made, window, cx| {
            let made = made.map(|(made, codes_needed)| (made.id, codes_needed));
            this.browser_answered(made, window, cx)
        });
        let page = InBrowser::open(address, waiting, cx);
        self.go(Step::Browser(page), window, cx);
    }

    /// Back from the browser: the passkey added, and whether recovery codes are needed.
    fn browser_answered(
        &mut self,
        made: Result<(PasskeyId, bool), ClientError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.follow_list(cx);
        let here = matches!(self.step, Step::Browser(_));
        match made {
            Ok((id, codes_needed)) => {
                self.notice = Some(Ok(added_note(codes_needed)));
                if here {
                    self.go(Step::Name { id, new: true }, window, cx);
                    // They're looking at the browser: come back to the front.
                    window.activate_window();
                    cx.activate(true);
                }
            }
            Err(e) if here => {
                self.notice = Some(Err(problem_text(&e)));
                self.go(Step::List, window, cx);
            }
            Err(_) => {}
        }
    }

    fn open_page_again(&self, cx: &App) {
        if let Step::Browser(page) = &self.step {
            page.open_again(cx);
        }
    }

    fn rename(&mut self, id: PasskeyId, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().to_owned();
        self.busy = true;
        let client = self.client.clone();
        let rename = async move { client.rename_passkey(id, &name).await };
        self.run(rename, window, cx, |this, named, window, cx| {
            this.busy = false;
            match named {
                Ok(_) => this.go(Step::List, window, cx),
                Err(e) => this.failed(&e, window, cx),
            }
        });
    }

    fn remove(&mut self, id: PasskeyId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(password) = self.typed_password(cx) else {
            return;
        };
        self.busy = true;
        let client = self.client.clone();
        let remove = async move { client.remove_passkey(id, &password).await };
        self.run(remove, window, cx, |this, removed, window, cx| {
            this.busy = false;
            match removed {
                Ok(()) => {
                    this.notice = Some(Ok(REMOVED.into()));
                    this.go(Step::List, window, cx);
                }
                Err(e) => this.failed(&e, window, cx),
            }
        });
    }

    // ---- a password change ---------------------------------------------------------

    /// Keep the passkey `id` when the password changes, or let it go with the old one.
    pub(super) fn keep(&mut self, id: PasskeyId, keep: bool, cx: &mut Context<Self>) {
        match keep {
            true => self.let_go.remove(&id),
            false => self.let_go.insert(id),
        };
        cx.notify();
    }

    /// The passkeys a password change keeps, or why it waits: while it isn't known which
    /// there are, or whether, changing it would remove them all unseen.
    pub(super) fn kept(&self) -> Result<Vec<PasskeyId>, &'static str> {
        match self.client.server_said_passkeys() {
            None => return Err(NOT_CONNECTED),
            Some(false) => return Ok(Vec::new()),
            Some(true) => {}
        }
        match &self.list {
            Remote::Loading => Err(STILL_LOADING),
            Remote::Failed(_) => Ok(Vec::new()),
            Remote::Loaded(list) => Ok((list.iter().map(|p| p.id))
                .filter(|id| !self.let_go.contains(id))
                .collect()),
        }
    }
}
