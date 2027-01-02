//! The Apps page (M3 slice 8), for those who manage a workspace's apps: YAPP's own bots,
//! added with one click ([`from_yapp`]); the apps installed here with their scopes, status
//! and last delivery; installing one from a manifest they pick or paste, after reviewing
//! its scopes; disabling, enabling, uninstalling, approving an upgrade and making a new bot
//! token. A page inside it says in which voice rooms an app may play ([`crate::voice_rooms`]).
//!
//! Only instance admins register apps (ADR-0016): for an app the server doesn't have,
//! an instance admin's approval registers it first; anyone else is told to ask one.
//! The server checks every step again; what the page offers is only a convenience.

use std::collections::HashMap;
use std::path::Path;

use gpui::{
    AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable as _,
    SharedString, Subscription, Task, Window,
};
use jiff::tz::TimeZone;
use yapp_client_core::panels::PanelKey;
use yapp_client_core::{ClientError, ClientHandle};
use yapp_domain::{AppId, ChannelId, InstallationId, UserId, WorkspaceId};
use yapp_protocol::apps::InstallationDto;
use yapp_protocol::official::OfficialAppsResponse;

use crate::confirm::{Ask, Confirmation, asks, first_prove};
use crate::errors;
use crate::file_dialog;
use crate::going_here;
use crate::password_sheet::Given;
use crate::remote::Remote;
use crate::theme::Theme;
use crate::ui::keys_to::{self, KeysTo};
use crate::voice_rooms::{VoiceRooms, WantsNewToken};

mod from_yapp;
pub(crate) mod handover;
mod making;
pub(crate) mod review;
pub(crate) mod status;
#[cfg(test)]
mod tests;
mod view;

use handover::Handover;
use making::{Here, Kind, Making, MakingEvent};
use review::{Review, Target};
pub(crate) use view::{MAKE_YOUR_OWN, card, handover_box, review_card, scope_list};

/// What the page asks of the page around it.
pub enum AppsEvent {
    /// Ask this before doing it.
    Confirm(Confirmation),
    /// An app was added, removed or changed here.
    Changed,
    /// Show the agents here, to stop them all.
    AgentsHere(WorkspaceId),
    /// A page inside it opened.
    Opened,
    /// Go to this panel.
    OpenPanel(ChannelId, PanelKey),
    /// Go to this channel, with this command begun.
    TryBot(ChannelId, String),
}

/// Where the keys can go when the page inside opens or closes.
#[derive(Clone, Copy)]
enum Place {
    /// The page inside.
    Inside,
    /// Make your own.
    Make,
    /// The way to its page, on this app's card.
    Start(InstallationId),
    /// Voice rooms, on the card of the app with this bot.
    VoiceRooms(UserId),
}

impl EventEmitter<AppsEvent> for AppsPage {}

pub struct AppsPage {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    tz: TimeZone,
    workspace: WorkspaceId,
    workspace_name: String,
    /// May register apps the server doesn't have yet.
    instance_admin: bool,
    installations: Remote<Vec<InstallationDto>>,
    /// YAPP's own bots; `None` when the server has none to offer.
    from_yapp: Option<Remote<OfficialAppsResponse>>,
    /// Whether you may add panels yourself.
    manages_channels: bool,
    /// The channel open behind the page, where that's known: what you made is tried there.
    behind: Option<ChannelId>,
    /// The app waiting for the admin's yes.
    review: Option<Review>,
    /// Counts the reviews shown, so a password given for one never does another.
    reviews: u64,
    /// Secrets just made, to copy.
    handover: Option<Handover>,
    /// The outcome of the last action: a confirmation or what went wrong.
    notice: Option<Result<String, String>>,
    /// An action is under way: others wait for it.
    busy: bool,
    /// Counts fetches, so an older answer never replaces a newer one.
    reloads: u64,
    /// The app (by its bot) an app card's Manage app opened the page on.
    pointed: Option<UserId>,
    /// You may register apps.
    registers: bool,
    /// The page inside this one: a panel of your own, being made or started.
    making: Option<(Entity<Making>, Subscription)>,
    /// Or the voice rooms an app may play in. Never both.
    voice_rooms: Option<(Entity<VoiceRooms>, [Subscription; 2])>,
    focus: FocusHandle,
    make_button: FocusHandle,
    start_buttons: HashMap<InstallationId, FocusHandle>,
    /// By the app's bot.
    voice_buttons: HashMap<UserId, FocusHandle>,
    keys_to: Option<KeysTo<Place>>,
    _tasks: Vec<Task<()>>,
}

impl AppsPage {
    /// The page for `workspace`. Nothing is fetched until it's shown ([`Self::reload`]).
    pub fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        workspace: (WorkspaceId, String),
        cx: &mut Context<Self>,
    ) -> Self {
        let from_yapp = client.server_has_official_apps().then_some(Remote::Loading);
        AppsPage {
            theme,
            rt,
            client,
            tz: TimeZone::system(),
            workspace: workspace.0,
            workspace_name: workspace.1,
            instance_admin: false,
            manages_channels: false,
            behind: None,
            installations: Remote::Loading,
            from_yapp,
            review: None,
            reviews: 0,
            handover: None,
            notice: None,
            busy: false,
            reloads: 0,
            pointed: None,
            registers: false,
            making: None,
            voice_rooms: None,
            focus: cx.focus_handle(),
            make_button: cx.focus_handle().tab_stop(true),
            start_buttons: HashMap::new(),
            voice_buttons: HashMap::new(),
            keys_to: None,
            _tasks: Vec::new(),
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        if let Some((making, _)) = &self.making {
            making.update(cx, |making, cx| making.set_theme(theme, cx));
        }
        if let Some((rooms, _)) = &self.voice_rooms {
            rooms.update(cx, |rooms, cx| rooms.set_theme(theme, cx));
        }
        cx.notify();
    }

    pub fn set_manages_channels(&mut self, manages: bool) {
        self.manages_channels = manages;
    }

    pub fn set_channel_behind(&mut self, channel: Option<ChannelId>) {
        self.behind = channel;
    }

    /// Show the app whose bot is `bot` as the one asked about.
    pub fn point_at(&mut self, bot: UserId, cx: &mut Context<Self>) {
        self.pointed = Some(bot);
        cx.notify();
    }

    /// Fetch the installations again (and whether you're an instance admin).
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if let Some((making, _)) = &self.making {
            making.update(cx, |making, cx| making.watch(cx));
        }
        if let Some((rooms, _)) = &self.voice_rooms {
            rooms.update(cx, |rooms, cx| rooms.reload(cx));
        }
        let client = self.client.clone();
        let workspace = self.workspace;
        self.reloads += 1;
        let this_reload = self.reloads;
        let offers = self.from_yapp.is_some();
        let job = self.rt.spawn(async move {
            let you = client.account().await.ok();
            let admin = you.as_ref().is_some_and(|a| a.instance_admin);
            let registers = you.is_some_and(|a| a.may_register_apps == Some(true));
            let ours = match offers {
                true => Some(client.official_apps().await),
                false => None,
            };
            (
                (admin, registers),
                ours,
                client.installations(workspace).await,
            )
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let (you, ours, list) = match job.await {
                Ok((you, ours, list)) => (
                    you,
                    ours.map(|r| Remote::from_result(Ok(r))),
                    Remote::from_result(Ok(list)),
                ),
                Err(e) => {
                    let failed = offers.then(|| Remote::Failed(e.to_string()));
                    ((false, false), failed, Remote::Failed(e.to_string()))
                }
            };
            let _ = this.update(cx, |this, cx| {
                if this_reload != this.reloads {
                    return;
                }
                (this.instance_admin, this.registers) = you;
                this.listed(list, cx);
                this.from_yapp = ours;
                cx.notify();
            });
        }));
    }

    /// An action on an app is over: fetch the list again, and have the chat follow. Also
    /// when it failed: the answer may have got lost after the change was made.
    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(AppsEvent::Changed);
        self.reload(cx);
    }

    fn listed(&mut self, list: Remote<Vec<InstallationDto>>, cx: &mut Context<Self>) {
        for installation in list.loaded().into_iter().flatten() {
            let keys = self.start_buttons.entry(installation.id);
            keys.or_insert_with(|| cx.focus_handle().tab_stop(true));
            let keys = self.voice_buttons.entry(installation.bot.id);
            keys.or_insert_with(|| cx.focus_handle().tab_stop(true));
        }
        self.installations = list;
    }

    // ---- a panel of your own -------------------------------------------------------

    /// Whether you may have the server make one.
    fn may_make(&self) -> bool {
        self.client.server_makes_apps() && self.manages_channels && self.registers
    }

    /// Whether you had the server make it, so its computer is yours to link.
    fn made_by_you(&self, installation: &InstallationDto) -> bool {
        self.client.server_makes_apps() && installation.made_by == Some(self.client.user_id())
    }

    fn here(&self) -> Here {
        Here {
            rt: self.rt.clone(),
            client: self.client.clone(),
            theme: self.theme,
            workspace: (self.workspace, self.workspace_name.clone()),
            any_name: self.instance_admin,
            behind: self.behind,
        }
    }

    /// Make one, for the channel `first` if a panel can go there.
    pub(super) fn make(&mut self, first: Option<ChannelId>, cx: &mut Context<Self>) {
        let (here, places) = (self.here(), making::places(&self.client, self.workspace));
        let making = cx.new(|cx| Making::new(here, places, first, cx));
        self.open(making, cx);
    }

    /// How to start the panel you made, called `name`.
    pub(super) fn start_panel(
        &mut self,
        installation: InstallationId,
        name: String,
        cx: &mut Context<Self>,
    ) {
        self.start(installation, name, Kind::Panel, cx);
    }

    /// The page of the one you made, called `name`: how to start it and, if it's a bot, how it is.
    fn start(
        &mut self,
        installation: InstallationId,
        name: String,
        kind: Kind,
        cx: &mut Context<Self>,
    ) {
        let here = self.here();
        let making = cx.new(|cx| Making::made(here, (installation, name), kind, cx));
        self.open(making, cx);
    }

    fn open(&mut self, making: Entity<Making>, cx: &mut Context<Self>) {
        self.notice = None;
        let sub = cx.subscribe(&making, |this, _, event, cx| match event {
            MakingEvent::Made => {
                this.changed(cx);
                cx.emit(AppsEvent::Opened);
            }
            MakingEvent::Open(channel, key) => {
                cx.emit(AppsEvent::OpenPanel(*channel, key.clone()));
            }
            MakingEvent::Try(channel, command) => {
                cx.emit(AppsEvent::TryBot(*channel, command.clone()));
            }
            MakingEvent::Changed => this.changed(cx),
            MakingEvent::Confirm(c) => cx.emit(AppsEvent::Confirm(c.clone())),
            MakingEvent::Remove(id, name) => {
                let ask = asks::uninstall_app(name, &this.workspace_name, true);
                this.ask_to_remove(ask, (*id, name.clone()), cx);
            }
        });
        self.voice_rooms = None;
        self.making = Some((making, sub));
        self.keys_to = Some(KeysTo::place(Place::Inside));
        cx.emit(AppsEvent::Opened);
        cx.notify();
    }

    /// In which voice rooms the app `name`, whose bot is `bot`, may play.
    pub(super) fn show_voice_rooms(&mut self, bot: UserId, name: String, cx: &mut Context<Self>) {
        self.notice = None;
        let with = (self.rt.clone(), self.client.clone(), self.theme);
        let rooms = cx.new(|cx| VoiceRooms::new(with, self.workspace, (bot, name), cx));
        // The header says what the app is called, which may have changed.
        let named = cx.observe(&rooms, |_, _, cx| cx.notify());
        let asks = cx.subscribe(&rooms, |this, _, WantsNewToken(app), cx| {
            // A code gives the one you made its own.
            match this.made_by_you(app) {
                true => this.start(app.id, app.bot.display_name.clone(), kind_of(app), cx),
                false => this.ask_for_new_token(app, cx),
            }
        });
        self.making = None;
        self.voice_rooms = Some((rooms, [named, asks]));
        self.keys_to = Some(KeysTo::place(Place::Inside));
        cx.emit(AppsEvent::Opened);
        cx.notify();
    }

    pub(super) fn inner_page(&self, cx: &gpui::App) -> Option<SharedString> {
        if let Some((rooms, _)) = &self.voice_rooms {
            return Some(rooms.read(cx).title().into());
        }
        let (making, _) = self.making.as_ref()?;
        Some(making.read(cx).title())
    }

    pub(super) fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some((rooms, _)) = self.voice_rooms.take() {
            let bot = rooms.read(cx).bot();
            self.keys_to = Some(KeysTo::place(Place::VoiceRooms(bot)));
            return cx.notify();
        }
        let Some((making, _)) = self.making.take() else {
            return;
        };
        let making = making.read(cx);
        let to = match making.installation() {
            Some(installation) => Place::Start(installation),
            None => Place::Make,
        };
        if making.is_asking() {
            // Nobody hears the answer now, and the server may have made one.
            self.changed(cx);
        }
        self.keys_to = Some(KeysTo::place(to));
        cx.notify();
    }

    /// It's on screen again, as it was left.
    pub(super) fn came_on_screen(&mut self, cx: &mut Context<Self>) {
        if let Some((making, _)) = &self.making {
            making.update(cx, |making, cx| making.resume(cx));
        }
        self.reload(cx);
    }

    /// Another page is on screen.
    pub(super) fn left(&mut self, cx: &mut Context<Self>) {
        if let Some((making, _)) = &self.making {
            making.update(cx, |making, _| making.pause());
        }
        self.forget_handover(cx);
    }

    /// The keys to where they belong since the page changed.
    fn hand_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(to) = self.keys_to.take() else {
            return;
        };
        let making = (self.making.as_ref()).map(|(making, _)| making.focus_handle(cx));
        let rooms = (self.voice_rooms.as_ref()).map(|(rooms, _)| rooms.focus_handle(cx));
        let inside = making.or(rooms);
        let find = |place| match place {
            Place::Inside => inside,
            Place::Make => self.may_make().then(|| self.make_button.clone()),
            Place::Start(app) => self.start_buttons.get(&app).cloned(),
            Place::VoiceRooms(bot) => self.voice_buttons.get(&bot).cloned(),
        };
        keys_to::hand(to, &self.focus, find, window, cx);
    }

    /// Let the bot of an app that was made here write in the chat.
    fn let_write(&mut self, installation: &InstallationDto, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let name = installation.bot.display_name.clone();
        if writes(installation) {
            self.notice = Some(Ok(format!(
                "{name} can write messages already. To take that back, uninstall it."
            )));
            return cx.notify();
        }
        self.notice = None;
        let (client, id) = (self.client.clone(), installation.id);
        let job = (self.rt).spawn(async move { client.let_app_write(id).await });
        let done = |_: &Self, i: &InstallationDto| {
            let name = &i.bot.display_name;
            format!("{name} can write messages in the chat now.")
        };
        self.after(job, done, cx);
        cx.notify();
    }

    /// Let an app that was made here be the program of the games that name it.
    fn let_run_its_games(&mut self, installation: &InstallationDto, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let name = installation.bot.display_name.clone();
        if runs_its_games(installation) {
            self.notice = Some(Ok(format!(
                "{name} can do that already. To take that back, uninstall it."
            )));
            return cx.notify();
        }
        self.notice = None;
        let (client, id) = (self.client.clone(), installation.id);
        let shown = installation.games.iter().map(|game| game.id).collect();
        let job = (self.rt).spawn(async move { client.let_app_run_its_games(id, shown).await });
        let done = |_: &Self, i: &InstallationDto| {
            format!(
                "{}'s bot can run {} now.",
                i.bot.display_name,
                view::named(&i.games)
            )
        };
        self.after(job, done, cx);
        cx.notify();
    }

    // ---- bringing a manifest -------------------------------------------------------

    fn pick_manifest(&mut self, cx: &mut Context<Self>) {
        let picked = file_dialog::one("Choose", cx);
        let rt = self.rt.clone();
        self._tasks.push(cx.spawn(async move |this, cx| {
            let Some(path) = picked.await else {
                return;
            };
            let read = rt.spawn_blocking(move || read_small(&path)).await;
            let _ = this.update(cx, |this, cx| match read {
                Ok(Ok(text)) => this.bring(text, cx),
                Ok(Err(why)) => this.fail(why, cx),
                Err(e) => this.fail(e.to_string(), cx),
            });
        }));
    }

    fn paste_manifest(&mut self, cx: &mut Context<Self>) {
        match cx.read_from_clipboard().and_then(|item| item.text()) {
            Some(text) if !text.trim().is_empty() => self.bring(text, cx),
            _ => self.fail(
                "The clipboard has no text to read as a manifest.".into(),
                cx,
            ),
        }
    }

    /// Read `text` as a manifest and find its app on the server, to review it.
    fn bring(&mut self, text: String, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let manifest = match review::read_manifest(&text) {
            Ok(m) => m,
            Err(why) => return self.fail(why, cx),
        };
        let client = self.client.clone();
        let id = manifest.id().as_str().to_owned();
        let job = self
            .rt
            .spawn(async move { client.app_by_manifest_id(&id).await });
        self.busy = true;
        self.notice = None;
        self._tasks.push(cx.spawn(async move |this, cx| {
            let found = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                let review = match found {
                    Ok(Ok(app)) => Review::install(&app, Some(&manifest)),
                    Ok(Err(ClientError::NotFound)) if this.instance_admin => {
                        Ok(Review::register(&manifest, text))
                    }
                    Ok(Err(ClientError::NotFound)) => Err(format!(
                        "{} isn't registered on this server. Ask an instance admin to install \
                         it first: their approval registers it.",
                        manifest.id().as_str()
                    )),
                    Ok(Err(e)) => Err(errors::user_message(&e, "the server")),
                    Err(e) => Err(e.to_string()),
                };
                match review {
                    Ok(r) => this.show_review(Some(r)),
                    Err(why) => this.notice = Some(Err(why)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    // ---- approving -----------------------------------------------------------------

    fn review_upgrade(&mut self, installation: &InstallationDto, cx: &mut Context<Self>) {
        self.show_review(Review::upgrade(installation));
        self.notice = None;
        cx.notify();
    }

    fn show_review(&mut self, review: Option<Review>) {
        self.reviews += 1;
        self.review = review;
    }

    fn cancel_review(&mut self, cx: &mut Context<Self>) {
        self.review = None;
        cx.notify();
    }

    /// Do what the review was for. Installing makes a token, so it may take your password.
    fn approve(&mut self, cx: &mut Context<Self>) {
        let Some(review) = self.review.as_ref().filter(|_| !self.busy) else {
            return;
        };
        if matches!(review.target, Target::Upgrade(_)) {
            return self.approved(self.reviews, &review.name.clone(), Given::nothing(), cx);
        }
        let ask = asks::install_app(&review.name, &self.workspace_name);
        let (shown, name) = (self.reviews, review.name.clone());
        let client = self.client.clone();
        let asks = first_prove(ask, &client, self, cx, move |this: &mut Self, given, cx| {
            this.approved(shown, &name, given, cx)
        });
        if let Some(asks) = asks {
            self.notice = None;
            cx.emit(AppsEvent::Confirm(asks));
            cx.notify();
        }
    }

    /// Do it, approving exactly what the review of `name` showed, the page's `shown`th. A file
    /// picked before may bring another one while the password is asked for.
    fn approved(&mut self, shown: u64, name: &str, mut given: Given, cx: &mut Context<Self>) {
        let still = !self.busy && self.reviews == shown;
        let Some(review) = self.review.clone().filter(|_| still) else {
            given.over(cx);
            return self.fail(asks::not_installed(name), cx);
        };
        let proof = given.proof();
        let (client, workspace) = (self.client.clone(), self.workspace);
        let approval = review.approval();
        let panels = review::where_panels_go(&review.panels, self.manages_channels);
        let job = self.rt.spawn(async move {
            match review.target {
                Target::Install(app) => {
                    let done = client.install_app(workspace, app, approval, proof).await?;
                    Ok(Approved::Installed {
                        installation: done.installation,
                        token: done.token,
                        app,
                        secret: None,
                    })
                }
                Target::Register { manifest } => {
                    let registered = client.register_app(&manifest).await?;
                    let (app, secret) = (registered.app.id, registered.webhook_secret);
                    // Registered either way: its secret is shown now or never.
                    match client.install_app(workspace, app, approval, proof).await {
                        Ok(done) => Ok(Approved::Installed {
                            installation: done.installation,
                            token: done.token,
                            app,
                            secret: Some(secret),
                        }),
                        Err(why) => Ok(Approved::OnlyRegistered {
                            name: review.name,
                            app,
                            secret,
                            why,
                        }),
                    }
                }
                Target::Upgrade(id) => client
                    .approve_app_upgrade(id, approval)
                    .await
                    .map(Approved::Upgraded),
            }
        });
        self.busy = true;
        self.notice = None;
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done: Result<Result<Approved, ClientError>, _> = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                let why = match &done {
                    Ok(Ok(Approved::OnlyRegistered { why, .. }) | Err(why)) => Some(why),
                    _ => None,
                };
                let again = given.asks_again_for(why, cx);
                match done {
                    Ok(Ok(Approved::Installed {
                        installation: i,
                        token,
                        app,
                        secret,
                    })) => {
                        let before = this.handover.take();
                        let secret = secret.or_else(|| before?.secret_of(app));
                        this.review = None;
                        let token_line = format!(
                            "{} is installed. Copy its token below for whoever runs it.",
                            i.bot.display_name
                        );
                        this.notice = Some(Ok(match &panels {
                            Some(panels) => format!("{token_line} {panels}"),
                            None => token_line,
                        }));
                        this.handover =
                            Some(Handover::new(i.bot.display_name, Some(token), secret));
                    }
                    Ok(Ok(Approved::OnlyRegistered {
                        name, app, secret, ..
                    })) if again => {
                        // What's left to do is to install it.
                        if let Some(review) = &mut this.review {
                            review.target = Target::Install(app);
                        }
                        this.notice = Some(Ok(format!(
                            "{name} is registered, and not installed yet. Copy its webhook \
                             secret below, or install it to have both."
                        )));
                        this.handover = Some(Handover::registered(name, app, secret));
                        return cx.notify();
                    }
                    Ok(Err(_)) if again => return cx.notify(),
                    Ok(Ok(Approved::OnlyRegistered {
                        name,
                        secret,
                        why: e,
                        ..
                    })) => {
                        this.review = None;
                        this.notice = Some(Err(format!(
                            "{name} is registered but not installed: {} Copy its webhook \
                             secret below, then install it again.",
                            errors::user_message(&e, "the server")
                        )));
                        this.handover = Some(Handover::new(name, None, Some(secret)));
                    }
                    Ok(Ok(Approved::Upgraded(i))) => {
                        this.review = None;
                        this.notice = Some(Ok(format!(
                            "{} is on version {} now.",
                            i.bot.display_name, i.version
                        )));
                    }
                    Ok(Err(e)) => {
                        // Another version may wait by now: Review shows that one.
                        let waits = |r: &Review| matches!(r.target, Target::Upgrade(_));
                        this.review = this.review.take().filter(|r| !waits(r));
                        this.notice = Some(Err(errors::user_message(&e, "the server")));
                    }
                    Err(e) => this.notice = Some(Err(e.to_string())),
                }
                this.changed(cx);
            });
        }));
        cx.notify();
    }

    // ---- managing ------------------------------------------------------------------

    fn set_enabled(&mut self, id: InstallationId, on: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            match on {
                true => client.enable_app(id).await,
                false => client.disable_app(id).await,
            }
        });
        self.after(job, Self::switched, cx);
    }

    /// Whether `installation` is a game's program: it's paused then, and goes on.
    fn is_a_game(&self, installation: &InstallationDto) -> bool {
        let games = self.client.games();
        (games.iter()).any(|game| game.program == Some(installation.app_id))
    }

    /// What's said once `i` was switched on or off.
    fn switched(&self, i: &InstallationDto) -> String {
        let name = &i.bot.display_name;
        match (i.enabled, self.is_a_game(i)) {
            (true, true) => format!("{name} goes on."),
            (true, false) => format!("{name} is running again."),
            (false, true) => format!(
                "{name} is paused: nobody can play it here, and its bot answers nobody, until you \
                 press Go on."
            ),
            (false, false) if i.official => {
                format!("{name} is disabled: it answers nobody until you enable it.")
            }
            (false, false) => {
                format!("{name} is disabled: its token is refused and it gets no events.")
            }
        }
    }

    fn ask_to_uninstall(&mut self, installation: &InstallationDto, cx: &mut Context<Self>) {
        let name = installation.bot.display_name.clone();
        let ask = match installation.official {
            true => {
                let app = installation.manifest["id"].as_str().unwrap_or_default();
                asks::remove_official_app(&name, app, &self.workspace_name)
            }
            false => {
                asks::uninstall_app(&name, &self.workspace_name, installation.made_by.is_some())
            }
        };
        self.ask_to_remove(ask, (installation.id, name), cx);
    }

    fn ask_to_remove(
        &mut self,
        ask: Ask,
        (id, name): (InstallationId, String),
        cx: &mut Context<Self>,
    ) {
        let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
            this.uninstall(id, name.clone(), cx)
        });
        cx.emit(AppsEvent::Confirm(confirmation));
    }

    fn uninstall(&mut self, id: InstallationId, name: String, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let client = self.client.clone();
        let workspace = self.workspace_name.clone();
        let job = self.rt.spawn(async move { client.uninstall_app(id).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                let went = match done {
                    Ok(Ok(())) => {
                        if let Some(here) = going_here::of_theirs(cx) {
                            here.update(cx, |here, cx| here.forget(id, cx));
                        }
                        Ok(format!("{name} is gone from {workspace}."))
                    }
                    Ok(Err(e)) => Err(errors::user_message(&e, "the server")),
                    Err(e) => Err(e.to_string()),
                };
                this.its_page_hears(id, &went, cx);
                this.notice = Some(went);
                this.changed(cx);
            });
        }));
    }

    /// Removing `id` went so: its own page, if that's open, closes or says why it didn't work.
    fn its_page_hears(
        &mut self,
        id: InstallationId,
        went: &Result<String, String>,
        cx: &mut Context<Self>,
    ) {
        let page = self.making.as_ref().map(|(making, _)| making.clone());
        let Some(page) = page.filter(|page| page.read(cx).installation() == Some(id)) else {
            return;
        };
        match went {
            Ok(_) => self.go_back(cx),
            Err(why) => page.update(cx, |page, cx| page.fail(&errors::sentence(why), cx)),
        }
    }

    fn ask_for_new_token(&mut self, installation: &InstallationDto, cx: &mut Context<Self>) {
        let name = installation.bot.display_name.clone();
        let id = installation.id;
        let ask = match installation.needs_token {
            true => asks::token_it_lacks(
                &name,
                &self.workspace_name,
                installation.sends_to.as_deref(),
            ),
            false => asks::new_bot_token(&name, &self.workspace_name),
        };
        let confirmation =
            Confirmation::for_a_key(ask, &self.client, cx, move |this: &mut Self, given, cx| {
                this.new_token(id, name.clone(), given, cx)
            });
        cx.emit(AppsEvent::Confirm(confirmation));
    }

    fn new_token(
        &mut self,
        id: InstallationId,
        name: String,
        mut given: Given,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return given.over(cx);
        }
        self.busy = true;
        let (client, proof) = (self.client.clone(), given.proof());
        let job = self
            .rt
            .spawn(async move { client.rotate_bot_token(id, proof).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                if given.asks_again(&done, cx) {
                    return cx.notify();
                }
                if this.voice_rooms.is_some() {
                    // The token is handed over on this page, or it says why there is none.
                    this.go_back(cx);
                }
                match done {
                    Ok(Ok(t)) => {
                        // Its card says how it is now.
                        this.reload(cx);
                        this.notice = Some(Ok(format!(
                            "{name} has a new token; the old one no longer works."
                        )));
                        this.handover = Some(Handover::new(name, Some(t.token), None));
                    }
                    Ok(Err(e)) => this.notice = Some(Err(errors::user_message(&e, "the server"))),
                    Err(e) => this.notice = Some(Err(e.to_string())),
                }
                cx.notify();
            });
        }));
    }

    // ---- the secrets -----------------------------------------------------------------

    fn copy_token(&mut self, cx: &mut Context<Self>) {
        if let Some(h) = &mut self.handover
            && let Some(token) = h.copy_token()
        {
            cx.write_to_clipboard(ClipboardItem::new_string(token));
            self.notice = Some(Ok(format!("{}'s token copied.", h.bot)));
            cx.notify();
        }
    }

    fn copy_webhook_secret(&mut self, cx: &mut Context<Self>) {
        let secret = self
            .handover
            .as_mut()
            .and_then(Handover::copy_webhook_secret);
        if let Some(secret) = secret {
            cx.write_to_clipboard(ClipboardItem::new_string(secret));
            self.notice = Some(Ok("Webhook secret copied.".into()));
            cx.notify();
        }
    }

    /// Whether a secret is on screen that would be lost by leaving: it hasn't been copied.
    pub(super) fn has_uncopied(&self) -> bool {
        self.handover.as_ref().is_some_and(|h| !h.is_copied())
    }

    pub(super) fn forget_handover(&mut self, cx: &mut Context<Self>) {
        self.handover = None;
        self.notice = None;
        cx.notify();
    }

    // ---- helpers ---------------------------------------------------------------------

    /// When `job` (a change to one installation) ends, say `done` or what went wrong,
    /// and fetch the list again.
    fn after(
        &mut self,
        job: crate::job::Answer<Result<InstallationDto, ClientError>>,
        done: impl FnOnce(&Self, &InstallationDto) -> String + 'static,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        self._tasks.push(cx.spawn(async move |this, cx| {
            let changed = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.notice = Some(match changed {
                    Ok(Ok(i)) => Ok(done(this, &i)),
                    Ok(Err(e)) => Err(errors::user_message(&e, "the server")),
                    Err(e) => Err(e.to_string()),
                });
                this.changed(cx);
            });
        }));
    }

    fn fail(&mut self, why: String, cx: &mut Context<Self>) {
        self.notice = Some(Err(why));
        cx.notify();
    }

    /// `unix_seconds` as a date and time in the system time zone.
    fn local_time(&self, unix_seconds: i64) -> String {
        jiff::Timestamp::from_second(unix_seconds)
            .map(|ts| {
                ts.to_zoned(self.tz.clone())
                    .strftime("%-d %b, %H:%M")
                    .to_string()
            })
            .unwrap_or_default()
    }
}

impl super::RunPanel {
    /// The Apps page, on the voice rooms the app `name`, whose bot is `bot`, may play in.
    /// Nothing changes for someone who doesn't manage apps here.
    pub(crate) fn show_voice_rooms(&mut self, bot: UserId, name: String, cx: &mut Context<Self>) {
        let Some(apps) = self.setup.apps.clone() else {
            return;
        };
        crate::paged::Paged::select_tab(self, super::RunPage::Apps, cx);
        apps.update(cx, |apps, cx| apps.show_voice_rooms(bot, name, cx));
    }

    /// The voice rooms that are open on the Apps page.
    #[cfg(test)]
    pub(crate) fn voice_rooms(&self, cx: &gpui::App) -> Option<Entity<VoiceRooms>> {
        let apps = self.setup.apps.as_ref()?.read(cx);
        apps.voice_rooms.as_ref().map(|(rooms, _)| rooms.clone())
    }
}

/// What approving a review did.
enum Approved {
    /// Installed, with its bot's token and, if just registered, its webhook secret.
    Installed {
        installation: InstallationDto,
        token: String,
        app: AppId,
        secret: Option<String>,
    },
    /// Registered (its name and webhook secret), but installing it then failed.
    OnlyRegistered {
        name: String,
        app: AppId,
        secret: String,
        why: ClientError,
    },
    Upgraded(InstallationDto),
}

/// The file at `path` as text, refusing anything larger than a manifest may be.
fn read_small(path: &Path) -> Result<String, String> {
    let max = yapp_app_manifest::MAX_FILE_BYTES as u64;
    let len = std::fs::metadata(path)
        .map_err(|e| format!("Couldn't read that file: {e}."))?
        .len();
    if len > max {
        return Err("That file is too large to be a manifest.".into());
    }
    std::fs::read_to_string(path).map_err(|_| "That file isn't text.".into())
}

/// What someone made, by what it may do: a bot that answers may have a command, and a panel not.
/// The command itself isn't in the list while its maker tries it.
fn kind_of(installation: &InstallationDto) -> Kind {
    match installation.scopes.iter().any(|scope| scope == "commands") {
        true => Kind::Bot,
        false => Kind::Panel,
    }
}

/// Whether it may be the program of the games that name it.
fn runs_its_games(installation: &InstallationDto) -> bool {
    installation.scopes.iter().any(|s| s == "games")
}

/// Whether its bot may write messages.
fn writes(installation: &InstallationDto) -> bool {
    installation.scopes.iter().any(|s| s == "messages:write")
}
