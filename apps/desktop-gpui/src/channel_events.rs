//! Events in the app (`events.v1`, docs/plans/2026-12-22-events.md, slice 5): the card on
//! an event's message ([`card`]), the dialog that makes or changes one ([`form`]), and the
//! page of what's coming ([`page`]). The shell carries out what's pressed on either; what
//! an event says is [`words`]'.
//!
//! An answer shows once the server took it, and its buttons do nothing until then: who's
//! going is for everyone to see, so it isn't guessed.
//!
//! On a server without events none of it shows, and an event's message is its text.

mod card;
mod form;
pub(crate) mod joining;
pub(crate) mod next_look;
mod page;
#[cfg(test)]
mod shell_tests;
mod start_time;
#[cfg(test)]
pub(crate) mod testing;
pub(crate) mod words;

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    Anchor, AnyElement, App, AppContext as _, Context, Div, Entity, Focusable as _,
    InteractiveElement as _, IntoElement, MouseDownEvent, ParentElement as _, Role, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, point,
    prelude::FluentBuilder as _, px,
};
use time::OffsetDateTime;
use yapp_client_core::cache::{ChannelSummary, MessageView, WorkspaceView};
use yapp_client_core::{ClientError, ConnectionState};
use yapp_domain::{ChannelKind, ChannelMedium, MessageId, Power, RemindBefore};
use yapp_protocol::channel_events::EventDto;

use self::card::{Act, Around, CARD_WIDTH, OnAct};
pub(crate) use self::form::EventForm;
use self::form::{EventFormEvent, Place, Subject};
use self::joining::way_in;
use self::next_look::NextLook;
pub(crate) use self::page::{
    BackToEvents, FirstEvent, JoinVoice, LIST_CONTEXT, LastEvent, NextEvent, OpenEvent,
    PAGE_CONTEXT, PreviousEvent, ToggleGoing, ToggleInterested,
};
use self::page::{EventsAsk, EventsPage, Listed};
use crate::composer::ComposeTarget;
use crate::confirm::{Confirmation, asks};
use crate::icons::{Icon, icon};
use crate::member_roles::LevelHere;
use crate::search::Target;
use crate::shell::{ModalKind, Shell};
use crate::theme::Theme;
use crate::ui::icon_button::IconButton;
use crate::ui::look::Look;
use crate::ui::menu::{self, MenuEvent, MenuState};
use crate::ui::row::Row;
use crate::voice::prose_name;

/// Where events stand in the shell.
pub(crate) struct Events {
    open: Option<(Entity<EventsPage>, Subscription)>,
    /// The events with an answer, or a change, of yours on its way.
    asking: HashSet<MessageId>,
    /// The card whose ⋯ menu is open.
    menu: Option<MessageId>,
    menu_keys: MenuState,
    /// When a card in the channel says something else, by the time.
    next_look: NextLook,
}

impl Events {
    pub(crate) fn new(cx: &mut App) -> Events {
        Events {
            open: None,
            asking: HashSet::new(),
            menu: None,
            menu_keys: MenuState::new(cx),
            next_look: NextLook::default(),
        }
    }
}

/// `menu` as it hangs under its ⋯ button.
fn under_button(menu: Stateful<Div>) -> Div {
    let at = point(px(0.0), px(4.0));
    div()
        .absolute()
        .top_full()
        .right_0()
        .child(menu::floating(menu, Anchor::TopRight, at, None))
}

/// What didn't happen, for the message that says why.
fn not_done(act: Act) -> &'static str {
    match act {
        Act::Going(..) | Act::Interested(_) => "Your answer wasn’t taken",
        Act::Remind(_) => "Your reminder wasn’t changed",
        Act::Cancel => "Not cancelled",
        Act::Change | Act::Delete | Act::ShowInChannel | Act::Join(_) => "Not done",
    }
}

/// Looking and going there.
impl Shell {
    /// Whether to show what's coming: on a server that has events, once you're somewhere.
    pub(crate) fn offers_events(&self) -> bool {
        !self.fixture && self.client.server_has_events() && !self.workspaces.is_empty()
    }

    pub(crate) fn events_open(&self) -> bool {
        self.events.open.is_some()
    }

    pub(crate) fn event_menu_open(&self) -> bool {
        self.events.menu.is_some()
    }

    pub(crate) fn events_page(&self) -> Option<&Entity<EventsPage>> {
        self.events.open.as_ref().map(|(page, _)| page)
    }

    pub(crate) fn close_events(&mut self) {
        self.events.open = None;
    }

    pub(crate) fn retheme_events(&self, cx: &mut Context<Self>) {
        if let Some((page, _)) = &self.events.open {
            let theme = self.theme;
            page.update(cx, |p, cx| p.set_theme(theme, cx));
        }
    }

    /// What's coming changed, or whether this server has events.
    pub(crate) fn events_changed(&mut self, cx: &mut Context<Self>) {
        if !self.client.server_has_events() {
            self.events.open = None;
        }
        self.show_events(cx);
        cx.notify();
    }

    /// Give the open page what there is to show.
    pub(crate) fn show_events(&self, cx: &mut Context<Self>) {
        let Some((page, _)) = &self.events.open else {
            return;
        };
        let listed = self.client.coming_events().map(|all| {
            let all = all.into_iter();
            all.filter_map(|event| self.listed(event)).collect()
        });
        let busy = self.events.asking.clone();
        let may_make = self.channels_for_events().next().is_some();
        page.update(cx, |p, cx| p.show(listed, busy, may_make, cx));
        self.tell_whats_allowed(cx);
    }

    /// The event of `message`, if it's among what's coming.
    pub(crate) fn coming_event(&self, message: MessageId) -> Option<Arc<EventDto>> {
        let mut coming = self.client.coming_events()?.into_iter();
        coming.find(|e| e.message_id == message)
    }

    /// `event` with where it is; `None` if its channel isn't in the sidebar (any more).
    fn listed(&self, event: Arc<EventDto>) -> Option<Listed> {
        let (workspace, channel) = self.workspaces.iter().find_map(|w| {
            let channel = w.channels.iter().find(|c| c.id == event.channel_id)?;
            Some((w, channel))
        })?;
        Some(Listed {
            place: format!("{}, {}", prose_name(channel), workspace.name),
            voice: self.event_room_of(&event),
            event,
        })
    }

    /// Show the Events page in the main area.
    pub(crate) fn open_events(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.client.server_has_events() {
            return;
        }
        if self.events.open.is_none() {
            // Menus belong to what's being covered; the other pages give way.
            self.person_menu.dismiss();
            self.row_menu.dismiss();
            self.events.menu = None;
            self.close_pages();
            let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
            let page = cx.new(|cx| EventsPage::new(rt, client, theme, cx));
            let sub = cx.subscribe_in(&page, window, |this, _, ask, window, cx| match ask {
                EventsAsk::Act(event, act) => this.event_asks(event.clone(), *act, window, cx),
                EventsAsk::New => this.new_event_anywhere(window, cx),
                EventsAsk::Opened(event) => {
                    if let Some(ws) = this.workspace_of(event.channel_id) {
                        this.load_roles_of(ws, &[event.made_by.id], cx);
                    }
                    this.tell_whats_allowed(cx);
                }
            });
            self.events.open = Some((page, sub));
            self.show_events(cx);
        }
        if let Some((page, _)) = &self.events.open {
            window.focus(&page.focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// The page, with the event of `message` open in it.
    pub(crate) fn open_event(
        &mut self,
        message: MessageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_events(window, cx);
        if let Some(page) = self.events_page().cloned() {
            page.update(cx, |p, cx| p.open(message, window, cx));
        }
    }

    /// Tell the page whether you may change what's open in it, also once how high its
    /// maker stands is known.
    pub(crate) fn tell_whats_allowed(&self, cx: &mut Context<Self>) {
        let Some((page, _)) = &self.events.open else {
            return;
        };
        if let Some(event) = page.read(cx).inside() {
            let may = self.may_change_event(&event);
            page.update(cx, |p, cx| p.set_may_change(event.message_id, may, cx));
        }
    }

    pub(crate) fn render_events_place(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let open = self.events_open();
        let tint = if open { t.colors.text } else { t.colors.muted };
        Row::new("open-events", "Events")
            .lead(icon(Icon::Calendar, t.layout.icon, tint))
            .selected(open)
            .build(&t)
            .role(Role::Button)
            .aria_label("Events")
            .debug_selector(|| "open-events".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.open_events(window, cx)))
            .into_any_element()
    }
}

/// Making, answering and changing.
impl Shell {
    /// Whether you may make an event where `target` writes: a channel of a workspace,
    /// where events may be and you may write now; not a thread, a conversation or a forum.
    pub(crate) fn may_make_event_in(&self, target: ComposeTarget) -> bool {
        target == ComposeTarget::Channel
            && (self.open_channel())
                .is_some_and(|(ws, channel)| self.may_make_event_at(ws, channel))
    }

    /// The open channel with its workspace, if it's in one.
    fn open_channel(&self) -> Option<(&WorkspaceView, &ChannelSummary)> {
        self.workspace_channels()
            .find(|(_, c)| Some(c.id) == self.channel)
    }

    fn workspace_channels(&self) -> impl Iterator<Item = (&WorkspaceView, &ChannelSummary)> {
        let workspaces = self.workspaces.iter();
        workspaces.flat_map(|w| w.channels.iter().map(move |c| (w, c)))
    }

    /// Everywhere you may make an event, in the sidebar's order.
    fn channels_for_events(&self) -> impl Iterator<Item = (&WorkspaceView, &ChannelSummary)> {
        self.workspace_channels()
            .filter(|(ws, channel)| self.may_make_event_at(ws, channel))
    }

    fn may_make_event_at(&self, workspace: &WorkspaceView, channel: &ChannelSummary) -> bool {
        !self.fixture
            && matches!(channel.medium, ChannelMedium::Text | ChannelMedium::Voice)
            && matches!(channel.kind, ChannelKind::Public | ChannelKind::Private)
            && self.client.room(channel.id).is_none()
            && self.client.may_post(channel.id)
            && self.client.may_make_events(workspace.id)
    }

    /// `channel` as the dialog shows it.
    fn place_of_event(&self, workspace: &WorkspaceView, channel: &ChannelSummary) -> Place {
        let name = prose_name(channel);
        let voice = (workspace.channels.iter())
            .filter(|c| c.medium == ChannelMedium::Voice && self.client.room(c.id).is_none());
        Place {
            channel: channel.id,
            sign: (channel.medium == ChannelMedium::Voice).then_some(Icon::Voice),
            full_name: match self.workspaces.len() {
                1 => name.clone(),
                _ => format!("{name}, {}", workspace.name),
            },
            name,
            voice_channels: voice.map(|c| (c.id, c.name.clone())).collect(),
        }
    }

    /// Whether you may change or cancel `event`: you may write in its channel now, and it's
    /// yours, or you manage events and its maker isn't above you.
    fn may_change_event(&self, event: &EventDto) -> bool {
        if !self.client.may_post(event.channel_id) {
            return false;
        }
        if event.made_by.id == self.client.user_id() {
            return true;
        }
        let standing = self.standing_in_workspace_of(event.channel_id);
        let Some((standing, ws)) = standing.zip(self.workspace_of(event.channel_id)) else {
            return false;
        };
        match self.member_roles.level_here(ws, event.made_by.id) {
            LevelHere::Known(maker) => standing.may_on(Power::ManageEvents, maker),
            LevelHere::Unknown => false,
        }
    }

    /// The dialog for a new event in the open channel.
    pub(crate) fn new_event(
        &mut self,
        target: ComposeTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_event_called(target, "", window, cx);
    }

    /// [`Self::new_event`] with its name filled in, as after `/event Board games`.
    pub(crate) fn new_event_called(
        &mut self,
        target: ComposeTarget,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.may_make_event_in(target) {
            return;
        }
        let Some((workspace, channel)) = self.open_channel() else {
            return;
        };
        let place = self.place_of_event(workspace, channel);
        let name = name.trim().to_owned();
        self.open_event_form(Subject::New { name }, vec![place], 0, window, cx);
    }

    /// The dialog for a new event in a channel picked there, as from the Events page. The
    /// one last open comes first, or else one of its workspace.
    fn new_event_anywhere(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.workspaces.get(self.ws_ix).map(|w| w.id);
        let all: Vec<_> = self.channels_for_events().collect();
        let last_open = all.iter().position(|(_, c)| Some(c.id) == self.channel);
        let at = last_open.or_else(|| all.iter().position(|(w, _)| Some(w.id) == here));
        let places: Vec<_> = (all.into_iter())
            .map(|(workspace, channel)| self.place_of_event(workspace, channel))
            .collect();
        if places.is_empty() {
            return;
        }
        let name = String::new();
        self.open_event_form(Subject::New { name }, places, at.unwrap_or(0), window, cx);
    }

    fn open_event_form(
        &mut self,
        subject: Subject,
        places: Vec<Place>,
        at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let dialog = cx.new(|cx| {
            let kept = (rt, client, theme);
            EventForm::new(kept, subject, places, at, window, cx)
        });
        let sub = cx.subscribe_in(&dialog, window, |this, _, event, window, cx| match event {
            EventFormEvent::Dismiss | EventFormEvent::Changed => this.close_modal(window, cx),
            EventFormEvent::Made(message) => {
                this.close_modal(window, cx);
                if let Some(page) = this.events_page().cloned() {
                    page.update(cx, |p, cx| p.select(*message, cx));
                }
            }
        });
        self.open_modal(ModalKind::EventForm, dialog, sub, window, cx);
    }

    /// Carry out what was pressed on `event`.
    fn event_asks(
        &mut self,
        event: Arc<EventDto>,
        act: Act,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (channel, message) = (event.channel_id, event.message_id);
        match act {
            Act::Going(..) | Act::Interested(_) | Act::Remind(_) => self.ask_server(event, act, cx),
            Act::Change => {
                let of = |(_, c): &(_, &ChannelSummary)| c.id == channel;
                let Some((workspace, channel)) = self.workspace_channels().find(of) else {
                    return;
                };
                let place = self.place_of_event(workspace, channel);
                let subject = Subject::Change(Box::new(EventDto::clone(&event)));
                self.open_event_form(subject, vec![place], 0, window, cx);
            }
            Act::Cancel => {
                let ask = asks::cancel_event(&event.name);
                let sure = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
                    this.ask_server(event.clone(), Act::Cancel, cx)
                })
                .or_not("Keep it");
                self.ask(sure, window, cx);
            }
            Act::Delete => {
                if let Ok(Some(row)) = self.client.message(message) {
                    self.delete_row(&row, window, cx);
                }
            }
            Act::Join(room) => {
                let (event, now) = (self.client.event_shown(&event), OffsetDateTime::now_utc());
                if way_in(&event, now, &self.client).is_some_and(|way| way.room == room) {
                    self.join_voice(room, cx);
                }
            }
            Act::ShowInChannel => {
                self.select_channel(channel, cx);
                self.focus_composer(window, cx);
                let seq = event.message_seq;
                self.show_target(channel, Target::Remote { message, seq }, window, cx);
            }
        }
    }

    /// Ask the server for `act`; nothing more is asked of this event until it answers.
    fn ask_server(&mut self, event: Arc<EventDto>, act: Act, cx: &mut Context<Self>) {
        let message = event.message_id;
        if self.client.connection() != ConnectionState::Online {
            let again = match act {
                Act::Cancel => "You’re offline. Cancel it again once you’re connected.",
                _ => "You’re offline. Answer again once you’re connected.",
            };
            return self.show_toast(again, None, cx);
        }
        if !self.events.asking.insert(message) {
            return;
        }
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            let mine = event.mine.clone().unwrap_or_default();
            match act {
                Act::Going(day, going) => client.set_event_going(&event, day, going).await,
                Act::Interested(on) => {
                    client
                        .set_event_interest(&event, on, known(mine.remind))
                        .await
                }
                Act::Remind(when) => {
                    client
                        .set_event_interest(&event, mine.interested, when)
                        .await
                }
                Act::Cancel => client.cancel_event(&event).await,
                Act::Change | Act::Delete | Act::ShowInChannel | Act::Join(_) => Ok(()),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.events.asking.remove(&message);
                let why = match result {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some(why(&e)),
                    Err(e) => Some(e.to_string()),
                };
                if let Some(why) = why {
                    this.show_toast(format!("{}: {why}", not_done(act)), None, cx);
                }
                this.show_events(cx);
                cx.notify();
            });
        })
        .detach();
        self.show_events(cx);
        cx.notify();
    }
}

fn why(e: &ClientError) -> String {
    crate::errors::user_message(e, "the server")
}

/// `remind` as this app may send it back.
fn known(remind: RemindBefore) -> RemindBefore {
    match remind {
        RemindBefore::Unknown => RemindBefore::default(),
        known => known,
    }
}

/// The card on a message.
impl Shell {
    /// The event on `row`, if it has one.
    pub(crate) fn render_event(
        &self,
        row: &MessageView,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let event = self.client.event_shown(row.event.as_ref()?);
        let t = self.theme;
        let now = OffsetDateTime::now_utc();
        let at = (now, &self.tz);
        (self.events.next_look).after(&event, at, |_: &mut Shell, cx| cx.notify(), cx);
        let more = self.render_event_menu(row, &event, now, cx);
        let act: OnAct = {
            let (shell, about) = (cx.entity().downgrade(), event.clone());
            Rc::new(move |act, window: &mut Window, cx: &mut App| {
                let about = about.clone();
                let _ = shell.update(cx, |this, cx| this.event_asks(about, act, window, cx));
            })
        };
        let around = Around {
            t,
            tz: &self.tz,
            now,
            voice: (self.event_room_of(&event)).map(|v| v.at(&event, now, &self.client)),
            busy: self.events.asking.contains(&event.message_id),
            named: true,
        };
        let spoken = format!("Event: {}", words::spoken(&event, now, &self.tz));
        Some(
            div()
                .id(SharedString::from(format!("event-{}", event.message_id)))
                .role(Role::Group)
                .aria_label(SharedString::from(spoken))
                .mt(Theme::space(1))
                .w_full()
                .max_w(px(CARD_WIDTH))
                .p(Theme::space(3))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(t.colors.line)
                .bg(t.colors.panel)
                .child(card::body(&event, &around, more, act))
                .into_any_element(),
        )
    }

    fn render_event_menu(
        &self,
        row: &MessageView,
        event: &Arc<EventDto>,
        now: OffsetDateTime,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let message = event.message_id;
        let (change, delete) = (self.may_change_event(event), self.may_delete(row));
        if !card::has_menu(event, change, delete, now) {
            return None;
        }
        let t = self.theme;
        let open = self.events.menu == Some(message);
        let name = SharedString::from(format!("Options for {}", event.name));
        let id = SharedString::from(format!("event-more-{message}"));
        let selector = id.to_string();
        let button = IconButton::new(id, Icon::More, "Event options")
            .look(Look::open(open))
            .build(&t)
            .aria_label(name)
            .debug_selector(move || selector)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.events.menu = (this.events.menu != Some(message)).then_some(message);
                if this.events.menu.is_some() {
                    this.events.menu_keys.opened(window, cx);
                }
                cx.notify();
            }));
        let menu = open.then(|| {
            let about = event.clone();
            let built = card::menu(event, change, delete, now, &t)
                .build(
                    &self.events.menu_keys,
                    |this: &mut Self| &mut this.events.menu_keys,
                    move |this, chose, window, cx| {
                        this.events.menu = None;
                        this.focus_composer(window, cx);
                        if let MenuEvent::Chose(act) = chose {
                            this.event_asks(about.clone(), act, window, cx);
                        }
                        cx.notify();
                    },
                    &t,
                    cx,
                )
                .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.events.menu = None;
                    cx.notify();
                }));
            under_button(built)
        });
        Some(
            div()
                .relative()
                .flex_none()
                .when(open, |d| d.occlude())
                .child(button)
                .children(menu)
                .into_any_element(),
        )
    }
}
