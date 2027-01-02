//! Settings › You › Developer (docs/plans/2026-12-20-connect.md, part 2): the apps you
//! made. A list, then each app's own page: its status with Pause and Resume, private or
//! shared, what it may do, the workspaces it's in (with Send test event, and Add to a
//! workspace through the same scope review as the workspace's Apps page), its delivery log with
//! Errors only and older pages, and a new webhook secret with the old one's overlap.
//!
//! Shown only when the server has `apps.dev.v1`. Secrets (a new webhook secret, a bot
//! token) live only in [`DeveloperPage::handover`] while their box is open: never drawn,
//! only copied, and dropped on Done, on leaving the app's page, or when Settings closes.
//! The server checks every step again; what the page offers is only a convenience.

use gpui::{
    AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, SharedString,
    Subscription, Task, Window,
};
use jiff::tz::TimeZone;
use time::OffsetDateTime;
use yapp_client_core::{ClientError, ClientHandle};
use yapp_domain::{AppId, InstallationId, Power, WorkspaceId};
use yapp_protocol::apps::{
    AppDto, AppLogEntryDto, AppLogResponse, DeveloperInstallationDto, WebhookSecretResponse,
};

use crate::confirm::{Confirmation, asks, first_prove};
use crate::dropdown::{Dropdown, DropdownOption, Picked};
use crate::errors;
use crate::password_sheet::Given;
use crate::remote::Remote;
use crate::running::apps::handover::Handover;
use crate::running::apps::review::Review;
use crate::theme::Theme;
use crate::ui::keys_to::{self, KeysTo};

#[cfg(test)]
mod tests;
mod view;
mod words;

use words::AppSummary;

/// What the page asks of the settings panel around it.
pub enum DeveloperEvent {
    /// Ask this before doing it.
    Confirm(Confirmation),
    /// An app's page opened: it starts at its top.
    Opened,
    /// Play a game from a file.
    TryAGame,
}

impl EventEmitter<DeveloperEvent> for DeveloperPage {}

/// The row in the list of the app whose page was open last, for the keys to go back to.
#[derive(Clone, Copy)]
struct Row;

/// Where on the page an outcome is said: in the card whose control was used, so it's
/// seen without scrolling back to the top. `Top` is under the app's header (and on the
/// list), for the app's own state and for answers that arrive after their page was left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Said {
    Top,
    Workspaces,
    Deliveries,
    Secret,
}

/// The open app's delivery log, a page at a time.
struct Log {
    rows: Remote<Vec<AppLogEntryDto>>,
    /// Where the next older page starts, when there is one.
    next_before: Option<i64>,
    errors_only: bool,
    /// An older page is on its way.
    loading_older: bool,
    /// Counts fetches, so an older answer never replaces a newer one.
    loads: u64,
}

impl Log {
    fn new() -> Log {
        Log {
            rows: Remote::Loading,
            next_before: None,
            errors_only: false,
            loading_older: false,
            loads: 0,
        }
    }
}

/// Adding the open app to a workspace you run: the one chosen, and its review once
/// asked for.
struct Adding {
    workspace: Option<WorkspaceId>,
    review: Option<(Review, WorkspaceId)>,
}

pub struct DeveloperPage {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    tz: TimeZone,
    /// The apps you made.
    apps: Remote<Vec<AppDto>>,
    /// Whether this server lets you make apps; `None` until the server says.
    may_register: Option<bool>,
    /// The app whose page is open.
    open: Option<AppId>,
    /// The app whose page was open last, and its row in the list.
    was_open: Option<AppId>,
    row: FocusHandle,
    /// The page itself, for the keys.
    focus: FocusHandle,
    keys_to: Option<KeysTo<Row>>,
    installations: Remote<Vec<DeveloperInstallationDto>>,
    log: Log,
    /// The workspaces you own or administer, to add the open app to.
    workspaces: Vec<(WorkspaceId, String)>,
    workspace_picker: Entity<Dropdown>,
    adding: Adding,
    /// Secrets just made, to copy.
    handover: Option<Handover>,
    /// When the open app's old webhook secret stops working, after a new one made here.
    overlap: Option<(AppId, OffsetDateTime)>,
    /// The outcome of the last action, and the card to say it in: a confirmation or
    /// what went wrong.
    notice: Option<(Said, Result<String, String>)>,
    /// An action is under way: others wait for it.
    busy: bool,
    /// Counts fetches of the list, so an older answer never replaces a newer one.
    reloads: u64,
    /// The same for the open app's workspaces.
    app_loads: u64,
    /// Counts visits to an app's page: opening one, leaving it, or leaving the tab. An
    /// action's answer acts on the page only on the visit it was asked on.
    visit: u64,
    /// The open app's fetches (its workspaces and log), cancelled on leaving its page.
    app_tasks: Vec<Task<()>>,
    _subs: Vec<Subscription>,
    /// The list's fetch, and actions: an action runs to its answer even after you leave,
    /// so a token or secret the server made is never lost without a word.
    _tasks: Vec<Task<()>>,
}

impl DeveloperPage {
    /// The page. Nothing is fetched until it's shown ([`Self::reload`]).
    pub fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let workspace_picker =
            cx.new(|cx| Dropdown::new("developer-workspace", "Workspace", theme, cx));
        let subs = vec![
            cx.subscribe(&workspace_picker, |this, _, Picked(i): &Picked, cx| {
                this.adding.workspace = this.workspaces.get(*i).map(|(id, _)| *id);
                cx.notify();
            }),
        ];
        DeveloperPage {
            theme,
            rt,
            client,
            tz: TimeZone::system(),
            apps: Remote::Loading,
            may_register: None,
            open: None,
            was_open: None,
            row: cx.focus_handle().tab_stop(true),
            focus: cx.focus_handle(),
            keys_to: None,
            installations: Remote::Loading,
            log: Log::new(),
            workspaces: Vec::new(),
            workspace_picker,
            adding: Adding {
                workspace: None,
                review: None,
            },
            handover: None,
            overlap: None,
            notice: None,
            busy: false,
            reloads: 0,
            app_loads: 0,
            visit: 0,
            app_tasks: Vec::new(),
            _subs: subs,
            _tasks: Vec::new(),
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        self.workspace_picker
            .update(cx, |d, cx| d.set_theme(theme, cx));
        cx.notify();
    }

    /// Fetch your apps again (and whether you may make more), and the open app's page.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.reloads += 1;
        let this_reload = self.reloads;
        let job = self.rt.spawn(async move {
            let may = client
                .account()
                .await
                .ok()
                .and_then(|a| a.may_register_apps);
            (may, client.my_apps().await)
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let (may, apps) = match job.await {
                Ok((may, apps)) => (may, Remote::from_result(Ok(apps))),
                Err(e) => (None, Remote::Failed(e.to_string())),
            };
            let _ = this.update(cx, |this, cx| {
                if this_reload != this.reloads {
                    return;
                }
                this.may_register = may.or(this.may_register);
                this.apps = apps;
                // An app deleted elsewhere closes its page.
                if let (Some(open), Remote::Loaded(list)) = (this.open, &this.apps)
                    && !list.iter().any(|a| a.id == open)
                {
                    this.go_back(cx);
                    this.keys_to = Some(KeysTo::page().if_there());
                }
                cx.notify();
            });
        }));
        if self.open.is_some() {
            self.reload_app(cx);
        }
    }

    /// The list again after it failed: its Try again.
    fn retry(&mut self, cx: &mut Context<Self>) {
        if self.apps.retry() {
            self.reload(cx);
        }
        cx.notify();
    }

    // ---- an app's page --------------------------------------------------------------

    /// The app `id`'s page: where it's installed and its log, fetched now.
    fn open_app(&mut self, id: AppId, cx: &mut Context<Self>) {
        if self.open != Some(id) {
            self.leave_app_page();
            self.installations = Remote::Loading;
            self.log = Log::new();
            self.keys_to = Some(KeysTo::page());
            cx.emit(DeveloperEvent::Opened);
        }
        self.open = Some(id);
        self.reload_app(cx);
        cx.notify();
    }

    /// The page inside this one: an app's.
    pub(super) fn inner_page(&self) -> Option<SharedString> {
        let app = self.open_app_dto()?;
        Some(AppSummary::of(app).name.into())
    }

    /// Whether a secret is on screen that would be lost by leaving: it hasn't been copied.
    pub(super) fn has_uncopied(&self) -> bool {
        self.handover.as_ref().is_some_and(|h| !h.is_copied())
    }

    /// Back to the list. The app's secrets, if still on screen, are forgotten.
    pub(super) fn go_back(&mut self, cx: &mut Context<Self>) {
        self.was_open = self.open.take();
        self.keys_to = Some(KeysTo::place(Row));
        self.leave_app_page();
        cx.notify();
    }

    /// Give the keys to what should have them by now, if anything.
    fn hand_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(to) = self.keys_to.take() {
            let row = self.row.clone();
            keys_to::hand(to, &self.focus, |Row| Some(row), window, cx);
        }
    }

    /// Settings showed another tab: secrets on screen and a review are forgotten, and
    /// the open app's fetches stop. Its page is fetched again on coming back.
    pub fn left(&mut self, cx: &mut Context<Self>) {
        self.leave_app_page();
        cx.notify();
    }

    /// What leaving an app's page, or the tab, forgets.
    fn leave_app_page(&mut self) {
        self.visit += 1;
        self.app_tasks.clear();
        self.forget_secrets();
        self.adding.review = None;
        self.notice = None;
    }

    /// Whether an answer to an action asked about `app` on `visit` belongs on the page
    /// shown now.
    fn here(&self, app: AppId, visit: u64) -> bool {
        self.open == Some(app) && self.visit == visit
    }

    fn forget_secrets(&mut self) {
        self.handover = None;
        self.overlap = None;
    }

    /// The open app, as last fetched.
    fn open_app_dto(&self) -> Option<&AppDto> {
        let (Some(open), Remote::Loaded(list)) = (self.open, &self.apps) else {
            return None;
        };
        list.iter().find(|a| a.id == open)
    }

    /// Fetch the open app's workspaces and the newest page of its log.
    fn reload_app(&mut self, cx: &mut Context<Self>) {
        self.reload_installations(cx);
        self.load_log(cx);
    }

    /// Fetch where the open app is installed.
    fn reload_installations(&mut self, cx: &mut Context<Self>) {
        let Some(app) = self.open else {
            return;
        };
        self.refresh_workspaces(cx);
        let client = self.client.clone();
        self.app_loads += 1;
        let this_load = self.app_loads;
        let job = self
            .rt
            .spawn(async move { client.app_installations(app).await });
        self.app_tasks.push(cx.spawn(async move |this, cx| {
            let list = job.await;
            let _ = this.update(cx, |this, cx| {
                if this_load != this.app_loads || this.open != Some(app) {
                    return;
                }
                this.installations = Remote::from_result(list);
                this.refresh_workspaces(cx);
                cx.notify();
            });
        }));
    }

    /// The workspaces you run that don't have the open app yet, from what this app
    /// knows; the pick stays if it's still there, else the first.
    fn refresh_workspaces(&mut self, cx: &mut Context<Self>) {
        let has: Vec<WorkspaceId> = match &self.installations {
            Remote::Loaded(list) => list.iter().map(|i| i.workspace_id).collect(),
            _ => Vec::new(),
        };
        let choices = self
            .client
            .workspaces()
            .unwrap_or_default()
            .into_iter()
            .filter(|w| w.standing.may(Power::ManageApps) && !has.contains(&w.id))
            .map(|w| (w.id, w.name))
            .collect();
        self.set_workspaces(choices, cx);
    }

    fn set_workspaces(&mut self, workspaces: Vec<(WorkspaceId, String)>, cx: &mut Context<Self>) {
        self.workspaces = workspaces;
        let at = self
            .adding
            .workspace
            .and_then(|w| self.workspaces.iter().position(|(id, _)| *id == w))
            .or((!self.workspaces.is_empty()).then_some(0));
        self.adding.workspace = at.map(|i| self.workspaces[i].0);
        let options = self
            .workspaces
            .iter()
            .map(|(_, name)| DropdownOption::new(name.clone()))
            .collect();
        self.workspace_picker
            .update(cx, |d, cx| d.set_options(options, at, cx));
    }

    // ---- the log --------------------------------------------------------------------

    /// The newest page of the open app's log, as filtered now.
    fn load_log(&mut self, cx: &mut Context<Self>) {
        let Some(app) = self.open else {
            return;
        };
        self.log.rows = Remote::Loading;
        self.log.next_before = None;
        self.log.loading_older = false;
        self.fetch_log(app, None, cx);
    }

    fn show_errors_only(&mut self, errors_only: bool, cx: &mut Context<Self>) {
        if self.log.errors_only != errors_only {
            self.log.errors_only = errors_only;
            self.load_log(cx);
        }
        cx.notify();
    }

    fn load_older(&mut self, cx: &mut Context<Self>) {
        let (Some(app), Some(before)) = (self.open, self.log.next_before) else {
            return;
        };
        if self.log.loading_older {
            return;
        }
        self.log.loading_older = true;
        self.fetch_log(app, Some(before), cx);
        cx.notify();
    }

    fn fetch_log(&mut self, app: AppId, before: Option<i64>, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let errors_only = self.log.errors_only;
        self.log.loads += 1;
        let this_load = self.log.loads;
        let job = self
            .rt
            .spawn(async move { client.app_log(app, before, errors_only).await });
        self.app_tasks.push(cx.spawn(async move |this, cx| {
            let page = job.await;
            let _ = this.update(cx, |this, cx| {
                if this_load != this.log.loads || this.open != Some(app) {
                    return;
                }
                this.log_page(before.is_some(), Remote::from_result(page), cx);
            });
        }));
    }

    /// A page of the log arrived: the newest, or (`older`) the next after what's shown.
    fn log_page(&mut self, older: bool, page: Remote<AppLogResponse>, cx: &mut Context<Self>) {
        self.log.loading_older = false;
        match (page, older, &mut self.log.rows) {
            (Remote::Loaded(page), true, Remote::Loaded(rows)) => {
                rows.extend(page.entries);
                self.log.next_before = page.next_before;
            }
            (Remote::Loaded(page), _, _) => {
                self.log.rows = Remote::Loaded(page.entries);
                self.log.next_before = page.next_before;
            }
            // An older page that failed keeps what's shown, and says why.
            (Remote::Failed(why), true, _) => self.notice = Some((Said::Deliveries, Err(why))),
            (Remote::Failed(why), false, _) => self.log.rows = Remote::Failed(why),
            (Remote::Loading, _, _) => {}
        }
        cx.notify();
    }

    // ---- changing the app -----------------------------------------------------------

    fn set_paused(&mut self, app: AppId, paused: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_app_paused(app, paused).await });
        self.after_change(app, job, cx);
    }

    fn set_shared(&mut self, app: AppId, shared: bool, cx: &mut Context<Self>) {
        let unchanged = self.open_app_dto().is_some_and(|a| a.shared == shared);
        if self.busy || unchanged {
            return;
        }
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_app_shared(app, shared).await });
        self.after_change(app, job, cx);
    }

    /// When `job` (a change to `app`) ends, show the app as it is now, or what went
    /// wrong.
    fn after_change(
        &mut self,
        app: AppId,
        job: crate::job::Answer<Result<AppDto, ClientError>>,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        self.notice = None;
        let visit = self.visit;
        self._tasks.push(cx.spawn(async move |this, cx| {
            let changed = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.change_answered(app, visit, answer(changed), cx);
            });
        }));
        cx.notify();
    }

    /// The answer to a change to `app` asked on `visit`. The list always takes the app
    /// as it is now; the page says so only if it's still that app's, on that visit.
    fn change_answered(
        &mut self,
        app: AppId,
        visit: u64,
        changed: Result<AppDto, String>,
        cx: &mut Context<Self>,
    ) {
        match changed {
            Ok(dto) if self.here(app, visit) => self.changed(dto, cx),
            Ok(dto) => self.keep_listed(dto),
            Err(why) if self.here(app, visit) => self.notice = Some((Said::Top, Err(why))),
            Err(_) => {}
        }
        cx.notify();
    }

    /// `app` as the server has it now, in the list.
    fn keep_listed(&mut self, app: AppDto) {
        if let Remote::Loaded(list) = &mut self.apps
            && let Some(held) = list.iter_mut().find(|a| a.id == app.id)
        {
            *held = app;
        }
    }

    /// The server's answer to a change: the app as it is now, said in a line.
    fn changed(&mut self, app: AppDto, cx: &mut Context<Self>) {
        let name = AppSummary::of(&app).name;
        let before = self.open_app_dto().cloned();
        let said = match before {
            Some(b) if b.paused != app.paused && app.paused => format!(
                "{name} is paused: it gets no events and its bots are refused until you \
                 resume it."
            ),
            Some(b) if b.paused != app.paused => format!("{name} is working again."),
            Some(b) if b.shared != app.shared && app.shared => format!(
                "{name} is shared: admins of other workspaces can install it, and see that \
                 you made it."
            ),
            Some(b) if b.shared != app.shared => format!(
                "{name} is private: only you can add it now. Workspaces that have it keep it."
            ),
            _ => format!("{name} is saved."),
        };
        self.keep_listed(app);
        self.notice = Some((Said::Top, Ok(said)));
        // Each workspace's copy shows the pause too; the log stays as paged in.
        self.reload_installations(cx);
    }

    // ---- a test event ---------------------------------------------------------------

    fn send_test(
        &mut self,
        installation: InstallationId,
        workspace: String,
        cx: &mut Context<Self>,
    ) {
        let Some(app) = self.open.filter(|_| !self.busy) else {
            return;
        };
        let visit = self.visit;
        self.busy = true;
        self.notice = None;
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.send_test_event(installation).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let sent = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                if !this.here(app, visit) {
                    return;
                }
                let sent = match sent {
                    Ok(Ok(())) => Ok(format!(
                        "Test event sent to {workspace}. It shows under Deliveries once it's \
                         tried: Refresh to see it."
                    )),
                    Ok(Err(e)) => Err(errors::user_message(&e, "the server")),
                    Err(e) => Err(e.to_string()),
                };
                this.notice = Some((Said::Workspaces, sent));
                cx.notify();
            });
        }));
        cx.notify();
    }

    // ---- adding it to a workspace ----------------------------------------------------

    /// Show the open app's scope review for the workspace picked.
    fn review_add(&mut self, cx: &mut Context<Self>) {
        let (Some(app), Some(workspace)) = (self.open_app_dto(), self.adding.workspace) else {
            return;
        };
        match Review::install(app, None) {
            Ok(review) => {
                self.adding.review = Some((review, workspace));
                self.notice = None;
            }
            Err(why) => self.notice = Some((Said::Workspaces, Err(why))),
        }
        cx.notify();
    }

    fn cancel_review(&mut self, cx: &mut Context<Self>) {
        self.adding.review = None;
        cx.notify();
    }

    /// What the workspace is called.
    fn name_of(&self, workspace: WorkspaceId) -> String {
        (self.workspaces.iter())
            .find(|(id, _)| *id == workspace)
            .map_or_else(|| "the workspace".to_owned(), |(_, name)| name.clone())
    }

    /// Install the open app where its review was for, with your password if the server takes it.
    fn approve(&mut self, cx: &mut Context<Self>) {
        let Some((review, workspace)) = self.adding.review.as_ref().filter(|_| !self.busy) else {
            return;
        };
        let ask = asks::install_app(&review.name, &self.name_of(*workspace));
        let (shown, client) = ((review.clone(), *workspace), self.client.clone());
        let asks = first_prove(ask, &client, self, cx, move |this: &mut Self, given, cx| {
            this.approved(shown.clone(), given, cx)
        });
        if let Some(asks) = asks {
            self.notice = None;
            cx.emit(DeveloperEvent::Confirm(asks));
            cx.notify();
        }
    }

    /// Do it, approving exactly what the review `shown` said, if it's still the open one.
    fn approved(&mut self, shown: (Review, WorkspaceId), mut given: Given, cx: &mut Context<Self>) {
        let still = !self.busy && self.adding.review.as_ref() == Some(&shown);
        let (review, workspace) = shown;
        let Some(app) = self.open.filter(|_| still) else {
            given.over(cx);
            self.notice = Some((Said::Top, Err(asks::not_installed(&review.name))));
            return cx.notify();
        };
        let place = self.name_of(workspace);
        let proof = given.proof();
        let client = self.client.clone();
        let approval = review.approval();
        let job = self.rt.spawn(async move {
            let done = client.install_app(workspace, app, approval, proof).await?;
            Ok::<_, ClientError>((done.installation.bot.display_name, done.token))
        });
        self.busy = true;
        self.notice = None;
        let visit = self.visit;
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                if given.asks_again(&done, cx) {
                    return cx.notify();
                }
                this.install_answered(app, visit, place, answer(done), cx);
            });
        }));
        cx.notify();
    }

    /// The answer to adding `app` to `place`, asked on `visit`: its bot's name and token.
    /// The token is shown only on that visit to that app's page; otherwise it's dropped,
    /// and the page says where to make another.
    fn install_answered(
        &mut self,
        app: AppId,
        visit: u64,
        place: String,
        done: Result<(String, String), String>,
        cx: &mut Context<Self>,
    ) {
        let here = self.here(app, visit);
        match done {
            Ok((bot, token)) if here => {
                self.adding.review = None;
                let said = format!("{bot} is added. Copy its token below for whoever runs it.");
                self.notice = Some((Said::Workspaces, Ok(said)));
                self.handover = Some(Handover::new(bot, Some(token), None));
                self.reload_installations(cx);
            }
            Ok((bot, _)) => {
                let said = format!(
                    "{bot} was added to {place} after you left its page, so its token \
                     isn't shown. Make a new one on that workspace's Apps page."
                );
                self.notice = Some((Said::Top, Err(said)));
            }
            Err(why) if here => self.notice = Some((Said::Workspaces, Err(why))),
            Err(_) => {}
        }
        cx.notify();
    }

    // ---- the webhook secret ----------------------------------------------------------

    fn ask_for_new_secret(&mut self, cx: &mut Context<Self>) {
        let Some(app) = self.open_app_dto() else {
            return;
        };
        let (id, name) = (app.id, AppSummary::of(app).name);
        let confirmation = Confirmation::new(
            asks::new_app_webhook_secret(&name),
            cx,
            move |this: &mut Self, _, cx| this.new_secret(id, name.clone(), cx),
        );
        cx.emit(DeveloperEvent::Confirm(confirmation));
    }

    fn new_secret(&mut self, app: AppId, name: String, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.notice = None;
        let visit = self.visit;
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.rotate_webhook_secret(app).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.rotate_answered(app, visit, name, answer(done), cx);
            });
        }));
        cx.notify();
    }

    /// The answer to a new webhook secret for `app` (called `name`), asked on `visit`.
    /// Shown only on that visit to that app's page; otherwise the page says one was made,
    /// since the old one now stops working within a day.
    fn rotate_answered(
        &mut self,
        app: AppId,
        visit: u64,
        name: String,
        done: Result<WebhookSecretResponse, String>,
        cx: &mut Context<Self>,
    ) {
        let here = self.here(app, visit);
        match done {
            Ok(fresh) if here => self.rotated(app, name, fresh, cx),
            Ok(fresh) => {
                let until = self.local_time(fresh.previous_until, false);
                let said = format!(
                    "A new webhook secret was made for {name} after you left its page, so \
                     it isn't shown. The old one works until {until}: make another to see it."
                );
                self.notice = Some((Said::Top, Err(said)));
            }
            Err(why) if here => self.notice = Some((Said::Secret, Err(why))),
            Err(_) => {}
        }
        cx.notify();
    }

    /// A new webhook secret for the open app `app` (called `name`): offer it to copy,
    /// this once.
    fn rotated(
        &mut self,
        app: AppId,
        name: String,
        fresh: WebhookSecretResponse,
        cx: &mut Context<Self>,
    ) {
        let said = format!("{name} has a new webhook secret. Copy it now: it's shown only once.");
        self.notice = Some((Said::Secret, Ok(said)));
        self.handover = Some(Handover::new(name, None, Some(fresh.webhook_secret)));
        self.overlap = Some((app, fresh.previous_until));
        cx.notify();
    }

    fn end_overlap(&mut self, cx: &mut Context<Self>) {
        let Some((app, _)) = self.overlap.filter(|_| !self.busy) else {
            return;
        };
        let visit = self.visit;
        self.busy = true;
        self.notice = None;
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.end_webhook_secret_overlap(app).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                if !this.here(app, visit) {
                    return;
                }
                let done = match done {
                    Ok(Ok(())) => {
                        this.overlap = None;
                        Ok("Only the new webhook secret works now.".into())
                    }
                    Ok(Err(e)) => Err(errors::user_message(&e, "the server")),
                    Err(e) => Err(e.to_string()),
                };
                this.notice = Some((Said::Secret, done));
                cx.notify();
            });
        }));
        cx.notify();
    }

    // ---- the secrets -----------------------------------------------------------------

    fn copy_token(&mut self, cx: &mut Context<Self>) {
        if let Some(h) = &mut self.handover
            && let Some(token) = h.copy_token()
        {
            cx.write_to_clipboard(ClipboardItem::new_string(token));
            self.notice = Some((Said::Workspaces, Ok(format!("{}'s token copied.", h.bot))));
            cx.notify();
        }
    }

    pub(super) fn copy_webhook_secret(&mut self, cx: &mut Context<Self>) {
        let secret = self
            .handover
            .as_mut()
            .and_then(Handover::copy_webhook_secret);
        if let Some(secret) = secret {
            cx.write_to_clipboard(ClipboardItem::new_string(secret));
            self.notice = Some((Said::Secret, Ok("Webhook secret copied.".into())));
            cx.notify();
        }
    }

    pub(super) fn forget_handover(&mut self, cx: &mut Context<Self>) {
        self.handover = None;
        self.notice = None;
        cx.notify();
    }

    // ---- helpers ---------------------------------------------------------------------

    /// `at` as a date and time in the system time zone, with seconds when `seconds`.
    fn local_time(&self, at: OffsetDateTime, seconds: bool) -> String {
        let format = if seconds {
            "%-d %b, %H:%M:%S"
        } else {
            "%-d %b, %H:%M"
        };
        jiff::Timestamp::from_second(at.unix_timestamp())
            .map(|ts| ts.to_zoned(self.tz.clone()).strftime(format).to_string())
            .unwrap_or_default()
    }
}

/// A client call's outcome from the runtime, with a failure in words.
fn answer<T>(r: Result<Result<T, ClientError>, tokio::task::JoinError>) -> Result<T, String> {
    match r {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(errors::user_message(&e, "the server")),
        Err(e) => Err(e.to_string()),
    }
}

/// For Settings' tests: Dice's page open, with a new webhook secret on screen.
#[cfg(test)]
pub(super) fn show_a_secret(page: &mut DeveloperPage, cx: &mut Context<DeveloperPage>) {
    let app = tests::dice(false, false, false);
    let id = app.id;
    page.apps = Remote::Loaded(vec![app]);
    page.open = Some(id);
    page.installations = Remote::Loaded(Vec::new());
    page.log.rows = Remote::Loaded(Vec::new());
    let fresh = WebhookSecretResponse {
        webhook_secret: tests::SECRET.into(),
        previous_until: OffsetDateTime::UNIX_EPOCH,
    };
    page.rotated(id, "Dice".into(), fresh, cx);
}
