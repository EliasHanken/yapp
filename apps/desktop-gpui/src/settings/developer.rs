//! Settings › You › Developer (docs/plans/2026-12-20-connect.md, part 2): the apps you
//! made. A list, then each app's own page: its status with Pause and Resume, private or
//! shared, what it may do, the workspaces it's in (with Send test event, and Add to a
//! workspace through the same scope review as Settings › Apps), its delivery log with
//! Errors only and older pages, and a new webhook secret with the old one's overlap.
//!
//! Shown only when the server has `apps.dev.v1`. Secrets (a new webhook secret, a bot
//! token) live only in [`DeveloperPage::handover`] while their box is open: never drawn,
//! only copied, and dropped on Done, on leaving the app's page, or when Settings closes.
//! The server checks every step again; what the page offers is only a convenience.

use gpui::{AppContext as _, ClipboardItem, Context, Entity, EventEmitter, Subscription, Task};
use jiff::tz::TimeZone;
use time::OffsetDateTime;
use yapp_client_core::{ClientError, ClientHandle};
use yapp_domain::{AppId, InstallationId, WorkspaceId};
use yapp_protocol::apps::{AppDto, AppLogEntryDto, AppLogResponse, DeveloperInstallationDto};

use super::apps::handover::Handover;
use super::apps::review::Review;
use crate::confirm::{Confirmation, asks};
use crate::dropdown::{Dropdown, DropdownOption, Picked};
use crate::errors;
use crate::remote::Remote;
use crate::theme::Theme;

#[cfg(test)]
mod tests;
mod view;
mod words;

use words::AppSummary;

/// What the page asks of the settings panel around it.
pub enum DeveloperEvent {
    /// Ask this before doing it.
    Confirm(Confirmation),
}

impl EventEmitter<DeveloperEvent> for DeveloperPage {}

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
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    tz: TimeZone,
    /// The apps you made.
    apps: Remote<Vec<AppDto>>,
    /// Whether this server lets you make apps; `None` until the server says.
    may_register: Option<bool>,
    /// The app whose page is open.
    open: Option<AppId>,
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
    /// The outcome of the last action: a confirmation or what went wrong.
    notice: Option<Result<String, String>>,
    /// An action is under way: others wait for it.
    busy: bool,
    /// Counts fetches of the list, so an older answer never replaces a newer one.
    reloads: u64,
    /// The same for the open app's workspaces.
    app_loads: u64,
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

impl DeveloperPage {
    /// The page. Nothing is fetched until it's shown ([`Self::reload`]).
    pub fn new(
        rt: tokio::runtime::Handle,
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
                    this.close_app(cx);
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
            self.forget_secrets();
            self.adding.review = None;
            self.notice = None;
            self.installations = Remote::Loading;
        }
        self.open = Some(id);
        self.reload_app(cx);
        cx.notify();
    }

    /// Back to the list. The app's secrets, if still on screen, are forgotten.
    fn close_app(&mut self, cx: &mut Context<Self>) {
        self.open = None;
        self.forget_secrets();
        self.adding.review = None;
        self.notice = None;
        cx.notify();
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
        self._tasks.push(cx.spawn(async move |this, cx| {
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
        self.load_log(cx);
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
            .filter(|w| w.role.manages_channels() && !has.contains(&w.id))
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
        self._tasks.push(cx.spawn(async move |this, cx| {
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
            (Remote::Failed(why), true, _) => self.notice = Some(Err(why)),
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
        self.after_change(job, cx);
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
        self.after_change(job, cx);
    }

    /// When `job` (a change to the open app) ends, show the app as it is now, or what
    /// went wrong.
    fn after_change(
        &mut self,
        job: tokio::task::JoinHandle<Result<AppDto, ClientError>>,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        self.notice = None;
        self._tasks.push(cx.spawn(async move |this, cx| {
            let changed = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match changed {
                    Ok(Ok(app)) => this.changed(app, cx),
                    Ok(Err(e)) => this.notice = Some(Err(errors::user_message(&e, "the server"))),
                    Err(e) => this.notice = Some(Err(e.to_string())),
                }
                cx.notify();
            });
        }));
        cx.notify();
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
        if let Remote::Loaded(list) = &mut self.apps
            && let Some(held) = list.iter_mut().find(|a| a.id == app.id)
        {
            *held = app;
        }
        self.notice = Some(Ok(said));
        // Each workspace's copy shows the pause too.
        self.reload_app(cx);
    }

    // ---- a test event ---------------------------------------------------------------

    fn send_test(
        &mut self,
        installation: InstallationId,
        workspace: String,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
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
                this.notice = Some(match sent {
                    Ok(Ok(())) => Ok(format!(
                        "Test event sent to {workspace}. It shows under Deliveries once it's \
                         tried: Refresh to see it."
                    )),
                    Ok(Err(e)) => Err(errors::user_message(&e, "the server")),
                    Err(e) => Err(e.to_string()),
                });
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
            Err(why) => self.notice = Some(Err(why)),
        }
        cx.notify();
    }

    fn cancel_review(&mut self, cx: &mut Context<Self>) {
        self.adding.review = None;
        cx.notify();
    }

    /// Install the open app where its review was for, approving exactly what it showed.
    fn approve(&mut self, cx: &mut Context<Self>) {
        let Some((review, workspace)) = self.adding.review.clone().filter(|_| !self.busy) else {
            return;
        };
        let Some(app) = self.open else {
            return;
        };
        let client = self.client.clone();
        let approval = review.approval();
        let job = self
            .rt
            .spawn(async move { client.install_app(workspace, app, approval).await });
        self.busy = true;
        self.notice = None;
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match done {
                    Ok(Ok(installed)) => {
                        let bot = installed.installation.bot.display_name;
                        this.adding.review = None;
                        this.notice = Some(Ok(format!(
                            "{bot} is added. Copy its token below for whoever runs it."
                        )));
                        this.handover = Some(Handover::new(bot, Some(installed.token), None));
                    }
                    Ok(Err(e)) => this.notice = Some(Err(errors::user_message(&e, "the server"))),
                    Err(e) => this.notice = Some(Err(e.to_string())),
                }
                this.reload_app(cx);
            });
        }));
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
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.rotate_webhook_secret(app).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match done {
                    Ok(Ok(fresh)) => this.rotated(app, name, fresh, cx),
                    Ok(Err(e)) => this.notice = Some(Err(errors::user_message(&e, "the server"))),
                    Err(e) => this.notice = Some(Err(e.to_string())),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// A new webhook secret for `app` (called `name`) came: offer it to copy, this once.
    fn rotated(
        &mut self,
        app: AppId,
        name: String,
        fresh: yapp_protocol::apps::WebhookSecretResponse,
        cx: &mut Context<Self>,
    ) {
        if self.open != Some(app) {
            return;
        }
        self.notice = Some(Ok(format!(
            "{name} has a new webhook secret. Copy it now: it's shown only once."
        )));
        self.handover = Some(Handover::new(name, None, Some(fresh.webhook_secret)));
        self.overlap = Some((app, fresh.previous_until));
        cx.notify();
    }

    fn end_overlap(&mut self, cx: &mut Context<Self>) {
        let Some((app, _)) = self.overlap.filter(|_| !self.busy) else {
            return;
        };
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
                this.notice = Some(match done {
                    Ok(Ok(())) => {
                        this.overlap = None;
                        Ok("Only the new webhook secret works now.".into())
                    }
                    Ok(Err(e)) => Err(errors::user_message(&e, "the server")),
                    Err(e) => Err(e.to_string()),
                });
                cx.notify();
            });
        }));
        cx.notify();
    }

    // ---- the secrets -----------------------------------------------------------------

    fn copy_token(&mut self, cx: &mut Context<Self>) {
        let held = self.handover.as_ref();
        if let Some((h, token)) = held.and_then(|h| Some((h, h.token()?))) {
            cx.write_to_clipboard(ClipboardItem::new_string(token.to_owned()));
            self.notice = Some(Ok(format!("{}'s token copied.", h.bot)));
            cx.notify();
        }
    }

    fn copy_webhook_secret(&mut self, cx: &mut Context<Self>) {
        let secret = self.handover.as_ref().and_then(|h| h.webhook_secret());
        if let Some(secret) = secret {
            cx.write_to_clipboard(ClipboardItem::new_string(secret.to_owned()));
            self.notice = Some(Ok("Webhook secret copied.".into()));
            cx.notify();
        }
    }

    fn forget_handover(&mut self, cx: &mut Context<Self>) {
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
