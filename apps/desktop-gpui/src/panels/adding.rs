//! "Add a panel to #games": the panels of the workspace's apps, each to be tried first. A
//! bot that can't see the channel is listed too, with the way to let it in for whoever may;
//! where there's nothing to add, it says where panels come from.

use std::collections::HashMap;

use gpui::{
    AnyElement, App, Context, Div, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::panels::PanelKey;
use yapp_client_core::{ClientError, ClientHandle, cards};
use yapp_domain::{ChannelId, InstallationId, UserId, WorkspaceId};
use yapp_protocol::apps::WorkspaceAppDto;
use yapp_protocol::panels::{AvailablePanelDto, AvailablePanelsResponse, PanelDto};

use crate::app_scopes::besides_panels;
use crate::avatar::{ProfileImages, avatar};
use crate::errors;
use crate::form;
use crate::icons::Icon;
use crate::remote::Remote;
use crate::running::apps::MAKE_YOUR_OWN;
use crate::theme::Theme;
use crate::ui::button::secondary_button;
use crate::ui::icon_button::icon_button;
use crate::ui::load_failed::retry_button;
use crate::ui::note::note;
use crate::ui::pill::{bot_tag, spoken};
use crate::ui::problem::problem;

/// A bot's picture.
const PICTURE: f32 = 24.0;

pub(super) enum AddPanelEvent {
    Dismiss,
    /// You asked the server for something: what it tells next is that.
    Adding,
    Added(Box<PanelDto>),
    /// This app's bot was let into the channel.
    LetIn(InstallationId),
    /// See who is kept out of the channel.
    KeptOut,
    /// Go to the workspace's apps.
    Apps,
    /// Make one of your own.
    Make,
}

/// The channel, and what you may do about it.
pub(super) struct Place {
    pub channel: ChannelId,
    /// As it's said: `#games`, or `plans` for a private one.
    pub name: String,
    pub workspace: WorkspaceId,
    pub way_in: WayIn,
    pub manages_apps: bool,
    /// The server makes apps, and you may manage them: one can be made if you may register apps.
    pub makes_apps: bool,
}

/// How a bot that can't see the channel gets to see it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WayIn {
    /// The channel is private: you add it, as you'd add a person.
    Add,
    /// It's kept out, and you may see by whom.
    KeptOut,
    /// It's kept out: a moderator knows.
    Ask,
}

/// What the server is asked to do now.
#[derive(Clone, PartialEq, Eq)]
enum Doing {
    Trying(PanelKey),
    LettingIn(InstallationId),
}

/// What there is to add, and what the workspace says of its apps, if it did.
pub(super) struct Offered {
    pub available: AvailablePanelsResponse,
    pub apps: Vec<WorkspaceAppDto>,
    /// You may have the server make one.
    pub makes: bool,
}

pub(super) struct AddPanel {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    images: ProfileImages,
    place: Place,
    offered: Remote<Offered>,
    /// Counts the asks, so only the newest answer counts.
    asks: u64,
    asking: bool,
    doing: Option<Doing>,
    error: Option<String>,
    focus: FocusHandle,
    /// Each app's first button. It lets the bot in, and is Try it once that's done: the keys
    /// stay on it.
    first: HashMap<InstallationId, FocusHandle>,
    _task: Option<Task<()>>,
    _asked: Option<Task<()>>,
    _back: Subscription,
}

impl EventEmitter<AddPanelEvent> for AddPanel {}

impl AddPanel {
    pub(super) fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        // Back from the apps, or from who is kept out: there may be more to add now.
        let back = cx.on_focus_in(&focus, window, |this, _, cx| this.load(cx));
        let mut sheet = AddPanel {
            theme,
            rt,
            client,
            images: ProfileImages::default(),
            place,
            offered: Remote::Loading,
            asks: 0,
            asking: false,
            doing: None,
            error: None,
            focus,
            first: HashMap::new(),
            _task: None,
            _asked: None,
            _back: back,
        };
        sheet.load(cx);
        sheet
    }

    /// Ask what there is to add. What was there shows until the answer comes.
    fn load(&mut self, cx: &mut Context<Self>) {
        if self.asking {
            return;
        }
        self.asking = true;
        self.asks += 1;
        let ask = self.asks;
        let (client, channel, workspace) = (
            self.client.clone(),
            self.place.channel,
            self.place.workspace,
        );
        let makes = self.place.makes_apps;
        let job = self.rt.spawn(async move {
            let registers = async {
                let you = if makes {
                    client.account().await.ok()
                } else {
                    None
                };
                you.is_some_and(|you| you.may_register_apps == Some(true))
            };
            let (available, apps, makes) = tokio::join!(
                client.available_panels(channel),
                client.workspace_apps(workspace),
                registers
            );
            // Without it nobody is let in: it can't be said what they'd get.
            let apps = apps.map(|all| all.apps).unwrap_or_default();
            available.map(|available| Offered {
                available,
                apps,
                makes,
            })
        });
        self._asked = Some(cx.spawn(async move |this, cx| {
            let offered = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                if ask == this.asks {
                    this.came(offered, cx);
                }
            });
        }));
    }

    pub(super) fn came(&mut self, offered: Remote<Offered>, cx: &mut Context<Self>) {
        self.asking = false;
        match offered {
            Remote::Failed(why) if self.offered.loaded().is_some() => {
                log::warn!("asking again which panels there are: {why}");
            }
            offered => self.offered = offered,
        }
        cx.notify();
    }

    pub(super) fn place(&self) -> &Place {
        &self.place
    }

    /// Try again was pressed. The button goes, so the keys go to the sheet.
    fn retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.offered = Remote::Loading;
        self.load(cx);
        cx.notify();
    }

    fn try_it(&mut self, key: PanelKey, cx: &mut Context<Self>) {
        let (client, channel) = (self.client.clone(), self.place.channel);
        let which = key.clone();
        self.ask(
            Doing::Trying(key),
            async move { client.try_panel(channel, &which).await },
            |_, panel, cx| cx.emit(AddPanelEvent::Added(Box::new(panel))),
            cx,
        );
    }

    fn let_in(&mut self, installation: InstallationId, bot: UserId, cx: &mut Context<Self>) {
        let (client, channel) = (self.client.clone(), self.place.channel);
        self.ask(
            Doing::LettingIn(installation),
            async move { client.add_channel_member(channel, bot).await },
            move |this, (), cx| {
                cx.emit(AddPanelEvent::LetIn(installation));
                this.load(cx);
            },
            cx,
        );
    }

    /// Have the server do `job`, one at a time; `done` is told what came of it.
    fn ask<T: Send + 'static>(
        &mut self,
        doing: Doing,
        job: impl Future<Output = Result<T, ClientError>> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.doing.is_some() {
            return;
        }
        self.doing = Some(doing);
        self.error = None;
        cx.emit(AddPanelEvent::Adding);
        let job = self.rt.spawn(job);
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = job.await.unwrap_or(Err(ClientError::Closed));
            let _ = this.update(cx, |this, cx| {
                this.doing = None;
                // An answer from before this says how it was.
                this.asking = false;
                match result {
                    Ok(came) => done(this, came, cx),
                    Err(e) => this.refused(&e, cx),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The server said no: its words, and how it is now.
    pub(super) fn refused(&mut self, e: &ClientError, cx: &mut Context<Self>) {
        self.error = Some(match e {
            ClientError::NotFound => "That panel isn't here to add any more.".to_owned(),
            e => errors::sentence(&errors::user_message(e, "the server")),
        });
        self.load(cx);
        cx.notify();
    }

    /// The line over the list: what a panel is, and what adding one does.
    fn render_intro(&self) -> Div {
        let line = |text: &'static str| note(text, &self.theme);
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(1))
            .child(line(
                "A panel is a page an app keeps beside the chat, on a tab of its own: a score, a \
                 plan, how something is doing.",
            ))
            .child(line(
                "You try it first. Nobody else sees it until you show it to everyone.",
            ))
    }

    fn render_offered(&mut self, offered: &Offered, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let available = &offered.available;
        if available.panels.is_empty() && available.left > 0 {
            let none = self.render_none(cx).into_any_element();
            let make = offered.makes.then(|| self.render_make(cx));
            return std::iter::once(none).chain(make).collect();
        }
        let make = (offered.makes && available.left > 0).then(|| self.render_make(cx));
        let full = (available.left == 0).then(|| {
            let line = format!(
                "{} has as many panels as it can. Remove one to add another.",
                self.place.name
            );
            says("add-panel-full", line).into_any_element()
        });
        let known = |bot: UserId| offered.apps.iter().find(|app| app.bot.id == bot);
        let unknown = (available.panels.iter())
            .any(|panel| known(panel.bot.id).is_none())
            .then(|| {
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(Theme::space(2))
                    .child(says(
                        "add-panel-unknown",
                        "Couldn't find out what these apps may do.".to_owned(),
                    ))
                    .child(self.render_retry(cx))
                    .into_any_element()
            });
        let apps = available
            .panels
            .chunk_by(|a, b| a.installation_id == b.installation_id);
        let apps: Vec<AnyElement> = apps
            .enumerate()
            .map(|(at, panels)| {
                let app = known(panels[0].bot.id);
                self.render_app(at, panels, app, full.is_some(), cx)
            })
            .collect();
        (full.into_iter().chain(unknown).chain(apps).chain(make)).collect()
    }

    /// Under what there is to add: the way to one that isn't there yet.
    fn render_make(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(Theme::space(2))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Want something else?"),
            )
            .child(div().text_color(t.colors.muted).child(MAKE_YOUR_OWN))
            .child(
                secondary_button("add-panel-make", "Make your own", &t)
                    .debug_selector(|| "add-panel-make".into())
                    .when(self.doing.is_some(), |d| d.opacity(0.6).cursor_default())
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.doing.is_none() {
                            cx.emit(AddPanelEvent::Make)
                        }
                    })),
            )
            .into_any_element()
    }

    fn render_retry(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        retry_button("add-panel-retry", &self.theme)
            .on_click(cx.listener(|this, _, window, cx| this.retry(window, cx)))
    }

    /// Nothing to add: where panels come from, and the way there.
    fn render_none(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let next = match self.place.manages_apps {
            true => "Get an app that has one, and it's listed here.",
            false => "Someone who manages the apps here can get one that does.",
        };
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(Theme::space(2))
            .child(says(
                "add-panel-none",
                format!("Panels come from apps, and no app here has one to add. {next}"),
            ))
            .when(self.place.manages_apps, |d| {
                d.child(
                    secondary_button("add-panel-apps", "Go to Apps", &t)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(AddPanelEvent::Apps))),
                )
            })
    }

    /// The `panels` of one app, which the workspace knows as `app`.
    fn render_app(
        &mut self,
        at: usize,
        panels: &[AvailablePanelDto],
        app: Option<&WorkspaceAppDto>,
        full: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let AvailablePanelDto {
            installation_id: installation,
            bot,
            bot_reads,
            ..
        } = &panels[0];
        let keys = (self.first.entry(*installation))
            .or_insert_with(|| cx.focus_handle())
            .clone();
        let name = cards::name(bot).to_owned();
        let official = app.is_some_and(|app| app.official);
        let (client, rt) = (self.client.clone(), self.rt.clone());
        let picture = bot.avatar.and_then(|id| {
            (self.images).picture(id, PICTURE, &client, &rt, cx, |this| &mut this.images)
        });
        let scopes = app.map(|app| app.scopes.as_slice());
        let besides = scopes.and_then(besides_panels);
        let head = div()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .child(avatar(bot, picture, PICTURE))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name.clone()),
            )
            .child(bot_tag(official, &t));
        let way_in = (!bot_reads).then(|| {
            let reads = scopes.map(|all| all.iter().any(|s| s == "messages:read"));
            self.render_way_in(*installation, bot.id, &name, reads, &keys, cx)
        });
        let rows: Vec<AnyElement> = panels
            .iter()
            .enumerate()
            .map(|(i, panel)| {
                let can = *bot_reads && !full;
                let keys = (i == 0).then_some(&keys);
                self.render_choice((at, i), panel, &name, can, keys, cx)
            })
            .collect();
        div()
            .id(("add-panel-app", at))
            .role(Role::List)
            .aria_label(SharedString::from(format!(
                "Panels of {name} {}",
                spoken(official)
            )))
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .p(Theme::space(3))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .child(head)
            .children(besides.map(|may| note(may, &t).id(("add-panel-besides", at))))
            .children(way_in)
            .children(rows)
            .into_any_element()
    }

    /// One panel to choose, if it `can` be added now.
    fn render_choice(
        &self,
        (app, at): (usize, usize),
        panel: &AvailablePanelDto,
        bot: &str,
        can: bool,
        keys: Option<&FocusHandle>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let key = PanelKey {
            installation: panel.installation_id,
            panel: panel.panel_id.clone(),
        };
        let adding = self.doing == Some(Doing::Trying(key.clone()));
        let button = can.then(|| {
            let id = SharedString::from(format!("add-panel-{app}-{at}"));
            let label = if adding { "Adding…" } else { "Try it" };
            secondary_button(id.clone(), label, &t)
                .debug_selector(move || id.to_string())
                .aria_label(SharedString::from(format!(
                    "{} {} from {bot}",
                    if adding { "Adding" } else { "Try" },
                    panel.title
                )))
                .when_some(keys, |d, keys| d.track_focus(&keys.clone().tab_stop(true)))
                .when(self.doing.is_some(), |d| d.opacity(0.6).cursor_default())
                .on_click(cx.listener(move |this, _, _, cx| this.try_it(key.clone(), cx)))
        });
        let said = match can {
            true => panel.title.clone(),
            false => format!("{}, can't be added now", panel.title),
        };
        div()
            .id(("add-panel-choice", app * 1000 + at))
            .role(Role::ListItem)
            .aria_label(SharedString::from(said))
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .min_h(px(t.layout.icon_button))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(!can, |d| d.text_color(t.colors.muted))
                    .child(panel.title.clone()),
            )
            .children(button)
            .into_any_element()
    }

    /// `name` can't see the channel: what to do about it. `reads`: whether it may read the
    /// messages of channels it's in. Until that's known nobody can let it in.
    fn render_way_in(
        &self,
        installation: InstallationId,
        bot: UserId,
        name: &str,
        reads: Option<bool>,
        keys: &FocusHandle,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme;
        let place = &self.place.name;
        let line = match self.place.way_in {
            WayIn::Add => {
                let first = match reads {
                    Some(true) => {
                        "Let it in first. Once it's in, it can read everything written here, \
                         also from before."
                    }
                    Some(false) => {
                        "Let it in first. Once it's in, it still can't read what people write \
                         here."
                    }
                    None => "It can be let in once it's clear what it may do.",
                };
                format!("{name} can't see {place}, which is private. {first}")
            }
            WayIn::KeptOut => format!(
                "{name} can't see {place}: it's kept out, or whoever looks after it is. Let them \
                 back in first."
            ),
            WayIn::Ask => format!(
                "{name} can't see {place}: it's kept out, or whoever looks after it is. A \
                 moderator can let them back in."
            ),
        };
        let button = |label: String| {
            let id = SharedString::from(format!("add-panel-way-in-{installation}"));
            secondary_button(id, label, &t).track_focus(&keys.clone().tab_stop(true))
        };
        // One thing at a time: the answer closes what's open then.
        let waits = self.doing.is_some();
        let button = match self.place.way_in {
            WayIn::Add if reads.is_none() => None,
            WayIn::Add => {
                let letting = self.doing == Some(Doing::LettingIn(installation));
                let label = match letting {
                    true => "Letting it in…".to_owned(),
                    false => format!("Let {name} in"),
                };
                let button = button(label)
                    .when(waits, |d| d.opacity(0.6).cursor_default())
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.let_in(installation, bot, cx)),
                    );
                Some(button)
            }
            WayIn::KeptOut => Some(
                button("See who's kept out".to_owned())
                    .when(waits, |d| d.opacity(0.6).cursor_default())
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.doing.is_none() {
                            cx.emit(AddPanelEvent::KeptOut)
                        }
                    })),
            ),
            WayIn::Ask => None,
        };
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(Theme::space(2))
            .child(says(
                SharedString::from(format!("add-panel-why-{installation}")),
                line,
            ))
            .children(button)
    }
}

/// A line that a screen reader is told of when it turns up.
fn says(id: impl Into<SharedString>, line: String) -> Stateful<Div> {
    let line = SharedString::from(line);
    div()
        .id(id.into())
        .role(Role::Status)
        .aria_label(line.clone())
        .child(line)
}

impl Focusable for AddPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for AddPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let title = SharedString::from(format!("Add a panel to {}", self.place.name));
        let offered = std::mem::replace(&mut self.offered, Remote::Loading);
        let body = match &offered {
            Remote::Loading => vec![
                says("add-panel-loading", "Loading…".to_owned())
                    .text_color(c.muted)
                    .into_any_element(),
            ],
            Remote::Failed(why) => vec![
                problem(why.clone(), &t).into_any_element(),
                div().flex().child(self.render_retry(cx)).into_any_element(),
            ],
            Remote::Loaded(offered) => self.render_offered(offered, cx),
        };
        self.offered = offered;
        form::trap_focus(div().id("add-panel"), &self.focus)
            .debug_selector(|| "add-panel".into())
            .role(Role::Dialog)
            .aria_label(title.clone())
            .w(px(440.0))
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
            .child(form::dialog_header(
                title,
                None,
                icon_button("add-panel-close", Icon::Close, "Close (Esc)", &t)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(AddPanelEvent::Dismiss))),
                &t,
            ))
            .child(self.render_intro())
            .when_some(self.error.clone(), |d, why| {
                d.child(problem(why, &t).debug_selector(|| "add-panel-error".into()))
            })
            .children(body)
    }
}
