//! The Events page: what's coming in every channel you read, the soonest first. ↑ ↓ Home
//! End move, Enter opens one. G says you're going (or takes it back), I that you're
//! interested, and J joins its voice channel once people gather, also in the one that's
//! open. An open event is a page inside this one ("[‹] Events / Board games"), with everyone
//! who's going; Escape, the back key and what's before its name lead back to the row.
//!
//! The page decides nothing: what's pressed goes to the shell ([`super`]).

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, NavigationDirection, ParentElement as _,
    Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Task,
    Window, actions, div, prelude::FluentBuilder as _, px,
};
use jiff::tz::TimeZone;
use time::OffsetDateTime;
use yapp_client_core::ClientHandle;
use yapp_client_core::channel_events::is_over;
use yapp_domain::MessageId;
use yapp_protocol::channel_events::{EventDateDto, EventDay, EventDto};
use yapp_protocol::http::UserDto;

use super::card::{self, Act, Around, OnAct};
use super::joining::{Door, VoiceRoom, WayIn};
use super::next_look::NextLook;
use super::words;
use crate::avatar::{self, ProfileImages};
use crate::blocking::shown_name;
use crate::call_in_view::{beside_call, redraw_after_this};
use crate::errors;
use crate::icons::Icon;
use crate::keys;
use crate::remote::Remote;
use crate::theme::Theme;
use crate::ui::avatar::AvatarSize;
use crate::ui::button;
use crate::ui::empty_state::{empty_state, not_connected};
use crate::ui::icon_button::IconButton;
use crate::ui::in_view::{follow, in_view};
use crate::ui::look::Look;
use crate::ui::menu::{ContextMenu, MenuEvent};
use crate::ui::pill;
use crate::ui::problem::problem;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::steady::steady_button;
use crate::ui::way_back::{self, GoBack, back_button, out_of};

pub(crate) const LIST_CONTEXT: &str = "Events";
pub(crate) const PAGE_CONTEXT: &str = "EventsPage";
const KEYS: &str = "Up and Down move through the list. Enter opens, G is Going, I is Interested, \
                    J joins its voice channel once people gather.";

actions!(
    yapp_events,
    [
        NextEvent,
        PreviousEvent,
        FirstEvent,
        LastEvent,
        OpenEvent,
        ToggleGoing,
        ToggleInterested,
        JoinVoice,
        BackToEvents
    ]
);

/// What the page asks of the shell.
pub(crate) enum EventsAsk {
    /// Do this with the event.
    Act(Arc<EventDto>, Act),
    /// Make one, in a channel picked for it.
    New,
    /// This one was opened: whether you may change it is wanted.
    Opened(Arc<EventDto>),
}

impl EventEmitter<EventsAsk> for EventsPage {}

/// An event to list, with where it is.
#[derive(Clone)]
pub(crate) struct Listed {
    pub(crate) event: Arc<EventDto>,
    /// "#general, Acme".
    pub(crate) place: String,
    /// The voice channel it's in, if you can see it.
    pub(crate) voice: Option<VoiceRoom>,
}

/// The event open inside the page.
struct Inside {
    message: MessageId,
    may_change: bool,
    /// Everyone going.
    people: Remote<Vec<UserDto>>,
    /// The date as it was when they were asked for; `None` if they weren't, or in vain.
    asked_for: Option<EventDateDto>,
    scroll: ScrollHandle,
    _task: Option<Task<()>>,
}

pub(crate) struct EventsPage {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    tz: TimeZone,
    /// `None` until the list was read once.
    listed: Option<Vec<Listed>>,
    /// The events with an answer of yours on its way.
    busy: HashSet<MessageId>,
    /// You may make one, in some channel.
    may_make: bool,
    cursor: Option<MessageId>,
    /// The one you just made, until it's in the list: the keys go there.
    awaited: Option<MessageId>,
    inside: Option<Inside>,
    menu: ContextMenu<()>,
    /// What was open is gone: the keys go to the list, if they were here.
    lost: bool,
    scope: FocusHandle,
    rows: FocusHandle,
    back: FocusHandle,
    scroll: ScrollHandle,
    images: ProfileImages,
    /// Whether your call's picture is beside it.
    beside_call: bool,
    next_look: NextLook,
}

impl Focusable for EventsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        match self.inside {
            Some(_) => self.back.clone(),
            None => self.rows.clone(),
        }
    }
}

impl EventsPage {
    pub(crate) fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        EventsPage {
            theme,
            beside_call: false,
            rt,
            client,
            tz: TimeZone::system(),
            listed: None,
            busy: HashSet::new(),
            may_make: false,
            cursor: None,
            awaited: None,
            inside: None,
            menu: ContextMenu::new(cx),
            lost: false,
            scope: cx.focus_handle(),
            rows: cx.focus_handle().tab_stop(true),
            back: cx.focus_handle().tab_stop(true),
            scroll: ScrollHandle::new(),
            images: ProfileImages::default(),
            next_look: NextLook::default(),
        }
    }

    pub(crate) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    /// Show `listed`. The keys stay on their event; if it went, they go to its neighbour.
    pub(crate) fn show(
        &mut self,
        listed: Option<Vec<Listed>>,
        busy: HashSet<MessageId>,
        may_make: bool,
        cx: &mut Context<Self>,
    ) {
        let was_at = self.cursor.and_then(|m| self.place_of(m));
        (self.listed, self.busy, self.may_make) = (listed, busy, may_make);
        self.go_to_awaited();
        if self.cursor.is_none_or(|m| self.place_of(m).is_none()) {
            let last = self.all().len().checked_sub(1);
            let at = last.map(|last| was_at.unwrap_or(0).min(last));
            self.cursor = at.map(|at| self.all()[at].event.message_id);
        }
        match self.inside.as_ref().map(|i| i.message) {
            Some(m) if self.place_of(m).is_none() => {
                (self.inside, self.lost) = (None, true);
                self.menu.dismiss();
            }
            Some(_) => self.fetch_people(cx),
            None => {}
        }
        cx.notify();
    }

    /// Put the keys on the event of `message`, now or once it's in the list.
    pub(crate) fn select(&mut self, message: MessageId, cx: &mut Context<Self>) {
        self.awaited = Some(message);
        self.go_to_awaited();
        cx.notify();
    }

    fn go_to_awaited(&mut self) {
        if let Some(message) = self.awaited
            && let Some(at) = self.place_of(message)
        {
            (self.awaited, self.cursor) = (None, Some(message));
            self.scroll.scroll_to_item(at);
        }
    }

    /// What's drawn says something else by now: those that are over go.
    fn time_passed(&mut self, cx: &mut Context<Self>) {
        let now = OffsetDateTime::now_utc();
        let left = self.listed.as_ref().map(|all| {
            let left = all.iter().filter(|l| !is_over(&l.event, now));
            left.cloned().collect()
        });
        self.show(left, self.busy.clone(), self.may_make, cx);
    }

    /// Open the one of `message`, as from its reminder.
    pub(crate) fn open(&mut self, message: MessageId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.place_of(message) else {
            return;
        };
        let event = self.all()[at].event.clone();
        (self.awaited, self.cursor) = (None, Some(message));
        self.inside = Some(Inside {
            message,
            may_change: false,
            people: Remote::Loading,
            asked_for: None,
            scroll: ScrollHandle::default(),
            _task: None,
        });
        self.menu.dismiss();
        self.fetch_people(cx);
        window.focus(&self.back, cx);
        cx.emit(EventsAsk::Opened(event));
        cx.notify();
    }

    /// Whether you may change the open event, once it's known.
    pub(crate) fn set_may_change(&mut self, message: MessageId, may: bool, cx: &mut Context<Self>) {
        if let Some(inside) = self.inside.as_mut().filter(|i| i.message == message)
            && inside.may_change != may
        {
            inside.may_change = may;
            cx.notify();
        }
    }

    /// Around all of it that can have the keys.
    pub(crate) fn scope(&self) -> &FocusHandle {
        &self.scope
    }

    /// The event open inside, if one is.
    pub(crate) fn inside(&self) -> Option<Arc<EventDto>> {
        let at = self.place_of(self.inside.as_ref()?.message)?;
        Some(self.all()[at].event.clone())
    }

    fn menu_open(&self) -> bool {
        self.menu.target().is_some()
    }

    /// Back to the list, on the row you came from. Says whether there was a way back.
    pub(crate) fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.menu_open() {
            self.menu.close(window, cx);
            cx.notify();
            return true;
        }
        let was_inside = self.inside.take().is_some();
        if was_inside {
            window.focus(&self.rows, cx);
            cx.notify();
        }
        was_inside
    }

    fn all(&self) -> &[Listed] {
        self.listed.as_deref().unwrap_or_default()
    }

    fn place_of(&self, message: MessageId) -> Option<usize> {
        (self.all().iter()).position(|l| l.event.message_id == message)
    }

    /// Ask for everyone going, when that isn't what's shown.
    fn fetch_people(&mut self, cx: &mut Context<Self>) {
        let Some(event) = self.inside() else {
            return;
        };
        let Some(date) = event.dates.first() else {
            return;
        };
        let (wanted, day) = (date.clone(), EventDay(date.day));
        // Whoever is going fits on the card's own list: no need to ask.
        let named = date.going.len() == usize::try_from(date.going_count).unwrap_or(usize::MAX);
        let going = date.going.clone();
        let Some(inside) = self.inside.as_mut() else {
            return;
        };
        if named {
            inside.people = Remote::Loaded(going);
            (inside.asked_for, inside._task) = (None, None);
            return;
        }
        if inside.asked_for.as_ref() == Some(&wanted) {
            return;
        }
        inside.asked_for = Some(wanted);
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.event_people(&event, day).await });
        inside._task = Some(cx.spawn(async move |this, cx| {
            let people = match job.await {
                Ok(Ok(people)) => Remote::Loaded(people),
                Ok(Err(e)) => Remote::Failed(errors::user_message(&e, "the server")),
                Err(e) => Remote::Failed(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(inside) = this.inside.as_mut() {
                    if matches!(people, Remote::Failed(_)) {
                        inside.asked_for = None;
                    }
                    inside.people = people;
                    cx.notify();
                }
            });
        }));
    }

    fn step(&mut self, to: impl FnOnce(usize, usize) -> usize, cx: &mut Context<Self>) {
        let Some(last) = self.all().len().checked_sub(1) else {
            return;
        };
        let at = self.cursor.and_then(|m| self.place_of(m)).unwrap_or(0);
        let at = to(at, last).min(last);
        (self.awaited, self.cursor) = (None, Some(self.all()[at].event.message_id));
        self.scroll.scroll_to_item(at);
        cx.notify();
    }

    /// The event that's open, or the one the keys are on, while you may answer it.
    fn at_keys(&self) -> Option<Arc<EventDto>> {
        let open = self.inside.as_ref().map(|i| i.message);
        let at = self.place_of(open.or(self.cursor)?)?;
        let event = self.all()[at].event.clone();
        let free = !self.busy.contains(&event.message_id);
        (free && card::answerable(&event, OffsetDateTime::now_utc())).then_some(event)
    }

    /// The way into the voice channel of `listed` now, and that channel's name.
    fn way_into(&self, listed: &Listed) -> Option<(WayIn, String)> {
        let now = OffsetDateTime::now_utc();
        let voice = listed.voice.as_ref()?.at(&listed.event, now, &self.client);
        match voice.door {
            Door::Open(way) => Some((way, voice.name)),
            Door::Quiet | Door::OnlySome => None,
        }
    }

    /// Join the voice channel of the event of `message`, if there's a way in.
    fn join(&mut self, message: MessageId, cx: &mut Context<Self>) {
        let Some(listed) = self.place_of(message).map(|at| &self.all()[at]) else {
            return;
        };
        if let Some((way, _)) = self.way_into(listed) {
            cx.emit(EventsAsk::Act(listed.event.clone(), Act::Join(way.room)));
        }
    }

    fn join_at_keys(&mut self, cx: &mut Context<Self>) {
        if let Some(event) = self.at_keys() {
            self.join(event.message_id, cx);
        }
    }

    fn toggle_going(&mut self, cx: &mut Context<Self>) {
        if let Some(event) = self.at_keys()
            && let Some(act) = card::going_act(&event)
        {
            cx.emit(EventsAsk::Act(event, act));
        }
    }

    fn toggle_interested(&mut self, cx: &mut Context<Self>) {
        if let Some(event) = self.at_keys() {
            let act = card::interested_act(&event);
            cx.emit(EventsAsk::Act(event, act));
        }
    }
}

/// How it's drawn.
impl EventsPage {
    fn render_header(&self, inside: Option<&Listed>, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let header = div()
            .flex_none()
            .h(px(t.layout.header_height))
            .px(Theme::space(4))
            .flex()
            .items_center()
            .gap(Theme::space(1));
        let Some(listed) = inside else {
            return header
                .justify_between()
                .child(
                    div()
                        .id("events-title")
                        .role(Role::Heading)
                        .aria_label("Events")
                        .font_weight(FontWeight::MEDIUM)
                        .child("Events"),
                )
                .when(self.may_make, |d| {
                    d.child(
                        button::ghost_button("events-new", "New event", &t)
                            .debug_selector(|| "events-new".to_owned())
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(EventsAsk::New))),
                    )
                })
                .into_any_element();
        };
        let name: SharedString = listed.event.name.clone().into();
        let to = "Events";
        let back = back_button("events-back", to, Some(keys::BACK.here(cx)), &t);
        let go = cx.listener(|this, _, window, cx| {
            this.go_back(window, cx);
        });
        header
            .child(out_of(back.track_focus(&self.back), to, go, &t))
            .child(way_back::inside(&t))
            .child(
                div()
                    .id("events-here")
                    .role(Role::Heading)
                    .aria_label(name.clone())
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name),
            )
            .when(listed.event.cancelled, |d| {
                d.child(pill::tag("Cancelled", &t))
            })
            .into_any_element()
    }

    fn render_row(
        &self,
        ix: usize,
        listed: &Listed,
        now: OffsetDateTime,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let event = &listed.event;
        let message = event.message_id;
        let chosen = self.cursor == Some(message) && self.rows.is_focused(window);
        let date = event.dates.first();
        let (on, off) = date.map_or_else(Default::default, |d| {
            (
                words::when(d, event.minutes, now, &self.tz),
                words::away(d, event.minutes, now, &self.tz),
            )
        });
        let yours = match event.cancelled {
            true => Some("Cancelled"),
            false => words::yours(event.mine.as_ref()),
        };
        let going = date.map_or(0, |d| d.going_count);
        let mut under = vec![on, listed.place.clone()];
        if going > 0 && !event.cancelled {
            under.push(format!("{going} going"));
        }
        let busy = self.busy.contains(&message);
        let join = self.way_into(listed).filter(|_| !busy).map(|(way, room)| {
            let button = button::secondary_button(("event-row-join", ix), way.word, &t)
                .flex_none()
                // The list's own J does it.
                .tab_stop(false)
                .aria_label(SharedString::from(format!(
                    "{} {room}, {}",
                    way.word, event.name
                )))
                .debug_selector(move || format!("event-row-join-{ix}"));
            let page = cx.entity().downgrade();
            let id = SharedString::from(format!("event-row-join-{message}"));
            steady_button(id, button, move |window, cx| {
                let _ = page.update(cx, |this, cx| {
                    window.focus(&this.rows, cx);
                    this.join(message, cx)
                });
            })
        });
        div()
            .id(SharedString::from(format!("event-row-{message}")))
            .debug_selector(move || format!("event-row-{ix}"))
            .role(Role::ListItem)
            .aria_label(SharedString::from(format!(
                "{}. In {}",
                words::spoken(event, now, &self.tz),
                listed.place
            )))
            .when(chosen, |d| {
                d.aria_selected(true)
                    .aria_active_descendant()
                    .bg(c.selected)
            })
            .w_full()
            .px(Theme::space(3))
            .py(Theme::space(2))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(match chosen && window.last_input_was_keyboard() {
                true => c.focus_ring,
                false => gpui::transparent_black(),
            })
            .flex()
            .items_center()
            .gap(Theme::space(3))
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
            .when(event.cancelled, |d| d.opacity(0.7))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(Theme::space(2))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(event.name.clone()),
                            )
                            .children(yours.map(|word| pill::tag(word, &t))),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(t.size.small))
                            .text_color(c.muted)
                            .child(under.join(" · ")),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(t.size.small))
                    .text_color(c.soft)
                    .child(off),
            )
            .children(join)
            .on_click(cx.listener(move |this, _, window, cx| this.open(message, window, cx)))
            .into_any_element()
    }

    fn render_list(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let now = OffsetDateTime::now_utc();
        let nothing = self.listed.as_ref().is_none_or(|all| all.is_empty());
        let then = "What's coming up shows here once you are.";
        let away = (nothing.then(|| not_connected(&self.client, then, &t))).flatten();
        let body = match (away, &self.listed) {
            (Some(page), _) => page.into_any_element(),
            (_, None) => div()
                .p(Theme::space(4))
                .text_color(c.muted)
                .child("Loading…")
                .into_any_element(),
            (_, Some(all)) if all.is_empty() => {
                let how = match self.may_make {
                    true => "Plan one with New event above, or + beside a message.",
                    false => "When someone plans one in a channel you read, it’s here.",
                };
                empty_state(Icon::Calendar, "Nothing coming up", Some(how.into()), &t)
                    .id("events-empty")
                    .role(Role::Status)
                    .aria_label("Nothing coming up")
                    .into_any_element()
            }
            (_, Some(all)) => {
                let rows = all.iter().enumerate();
                let rows: Vec<AnyElement> = rows
                    .map(|(ix, listed)| self.render_row(ix, listed, now, window, cx))
                    .collect();
                div()
                    .id("events-scroll")
                    .size_full()
                    .p(Theme::space(2))
                    .flex()
                    .flex_col()
                    .children(rows)
                    .scrolls_with(&self.scroll, &t)
                    .into_any_element()
            }
        };
        div()
            .id("events-list")
            .debug_selector(|| "events-list".to_owned())
            .role(Role::List)
            .aria_label(format!("What’s coming. {KEYS}"))
            .key_context(LIST_CONTEXT)
            .track_focus(&self.rows)
            .flex_1()
            .min_h_0()
            .on_action(cx.listener(|this, _: &NextEvent, _, cx| this.step(|at, _| at + 1, cx)))
            .on_action(cx.listener(|this, _: &PreviousEvent, _, cx| {
                this.step(|at, _| at.saturating_sub(1), cx)
            }))
            .on_action(cx.listener(|this, _: &FirstEvent, _, cx| this.step(|_, _| 0, cx)))
            .on_action(cx.listener(|this, _: &LastEvent, _, cx| this.step(|_, last| last, cx)))
            .on_action(cx.listener(|this, _: &OpenEvent, window, cx| {
                if let Some(message) = this.cursor {
                    this.open(message, window, cx);
                }
            }))
            .child(body)
            .into_any_element()
    }

    fn render_menu(
        &self,
        event: &Arc<EventDto>,
        may: bool,
        now: OffsetDateTime,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !card::has_menu(event, may, false, now) {
            return None;
        }
        let t = self.theme;
        let button = IconButton::new("event-inside-more", Icon::More, "Event options")
            .look(Look::open(self.menu_open()))
            .build(&t)
            .debug_selector(|| "event-inside-more".to_owned())
            .on_click(cx.listener(|this, click, window, cx| {
                this.menu.button_clicked((), click, window, cx);
                cx.notify();
            }));
        let about = event.clone();
        let menu = self.menu.render(
            card::menu(event, may, false, now, &t),
            |this: &mut Self| &mut this.menu,
            move |this, chose, window, cx| {
                this.menu.close(window, cx);
                if let MenuEvent::Chose(act) = chose {
                    cx.emit(EventsAsk::Act(about.clone(), act));
                }
                cx.notify();
            },
            &t,
            cx,
        );
        Some(
            div()
                .relative()
                .flex_none()
                .child(button)
                .children(menu)
                .into_any_element(),
        )
    }

    fn render_inside(&mut self, listed: &Listed, cx: &mut Context<Self>) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let now = OffsetDateTime::now_utc();
        let event = listed.event.clone();
        let may_change = self.inside.as_ref().is_some_and(|i| i.may_change);
        let more = self.render_menu(&event, may_change, now, cx);
        let act: OnAct = {
            let (page, about) = (cx.entity().downgrade(), event.clone());
            Rc::new(move |act, _: &mut Window, cx: &mut App| {
                let about = about.clone();
                let _ = page.update(cx, |_, cx| cx.emit(EventsAsk::Act(about, act)));
            })
        };
        let people = self.render_people(&event, cx);
        let around = Around {
            t,
            tz: &self.tz,
            now,
            voice: (listed.voice.as_ref()).map(|v| v.at(&event, now, &self.client)),
            busy: self.busy.contains(&event.message_id),
            named: false,
        };
        let show = act.clone();
        let scroll = self.inside.as_ref().map(|i| i.scroll.clone());
        let scroll = scroll.unwrap_or_default();
        let made_by = format!("Made by {} in {}", shown_name(&event.made_by), listed.place);
        div()
            .on_children_prepainted(follow(&scroll))
            .id("event-inside")
            .debug_selector(|| "event-inside".into())
            .flex_1()
            .min_h_0()
            .p(Theme::space(5))
            .child(
                div()
                    .max_w(px(560.0))
                    .flex()
                    .flex_col()
                    .gap(Theme::space(4))
                    .child(card::body(&event, &around, None, act))
                    .child(in_view(
                        "event-ways",
                        div()
                            .flex()
                            .items_center()
                            .gap(Theme::space(2))
                            .child(
                                button::secondary_button("event-show", "Show in the channel", &t)
                                    .debug_selector(|| "event-show".to_owned())
                                    .on_click(move |_, window, cx| {
                                        show(Act::ShowInChannel, window, cx)
                                    }),
                            )
                            .children(more),
                    ))
                    .child(
                        div()
                            .text_size(px(t.size.caption))
                            .text_color(c.muted)
                            .child(made_by),
                    )
                    .children(people),
            )
            .scrolls_with(&scroll, &t)
            .into_any_element()
    }

    /// Everyone going, by name and picture.
    fn render_people(&mut self, event: &EventDto, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (t, c) = (self.theme, self.theme.colors);
        let count = event.dates.first().map_or(0, |d| d.going_count);
        if count == 0 || event.cancelled {
            return None;
        }
        let people = match &self.inside.as_ref()?.people {
            Remote::Loading => {
                return Some(
                    div()
                        .text_color(c.muted)
                        .child("Loading…")
                        .into_any_element(),
                );
            }
            Remote::Failed(why) => return Some(problem(why.clone(), &t).into_any_element()),
            Remote::Loaded(people) => people.clone(),
        };
        let size = AvatarSize::Message.px();
        let faces: Vec<AnyElement> = people
            .iter()
            .map(|user| {
                let picture = user.avatar.and_then(|id| {
                    (self.images).picture(id, size, &self.client, &self.rt, cx, |p| &mut p.images)
                });
                let colour = avatar::chosen_colour(&self.client, user.id);
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(avatar::avatar_in(user, picture, size, colour))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(shown_name(user).to_owned()),
                    )
                    .into_any_element()
            })
            .collect();
        Some(
            div()
                .id("event-people")
                .role(Role::List)
                .aria_label(SharedString::from(format!(
                    "Going: {}",
                    words::everyone(&people)
                )))
                .flex()
                .flex_col()
                .gap(Theme::space(2))
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(format!("Going ({count})")),
                )
                .children(faces)
                .into_any_element(),
        )
    }
}

impl EventsPage {
    /// Your call's picture is beside what's under the header from now on, or isn't
    /// (`call_in_view.rs`).
    pub(crate) fn make_room_for_call(&mut self, gives: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.beside_call, gives) != gives {
            redraw_after_this(cx);
        }
    }
}

impl Render for EventsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (t, c) = (self.theme, self.theme.colors);
        self.images.set_scale(window.scale_factor());
        if std::mem::take(&mut self.lost) && self.scope.contains_focused(window, cx) {
            window.focus(&self.rows, cx);
        }
        self.menu.settle(window, cx);
        let inside = (self.inside.as_ref())
            .and_then(|i| self.place_of(i.message))
            .map(|at| self.all()[at].clone());
        let drawn = match &inside {
            Some(listed) => std::slice::from_ref(listed),
            None => self.all(),
        };
        let at = (OffsetDateTime::now_utc(), &self.tz);
        for listed in drawn {
            (self.next_look).after(&listed.event, at, Self::time_passed, cx);
        }
        let header = self.render_header(inside.as_ref(), cx);
        let body = match &inside {
            Some(listed) => self.render_inside(listed, cx),
            None => self.render_list(window, cx),
        };
        div()
            .id("events-page")
            .debug_selector(|| "events-page".to_owned())
            .key_context(PAGE_CONTEXT)
            .track_focus(&self.scope)
            .size_full()
            .flex()
            .flex_col()
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(t.size.body))
            .on_action(
                cx.listener(|this, _: &ToggleGoing, _, cx| match this.menu_open() {
                    true => cx.propagate(),
                    false => this.toggle_going(cx),
                }),
            )
            .on_action(
                cx.listener(|this, _: &ToggleInterested, _, cx| match this.menu_open() {
                    true => cx.propagate(),
                    false => this.toggle_interested(cx),
                }),
            )
            .on_action(
                cx.listener(|this, _: &JoinVoice, _, cx| match this.menu_open() {
                    true => cx.propagate(),
                    false => this.join_at_keys(cx),
                }),
            )
            .on_action(cx.listener(|this, _: &BackToEvents, window, cx| {
                if !this.go_back(window, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &GoBack, window, cx| {
                if !this.go_back(window, cx) {
                    cx.propagate();
                }
            }))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, window, cx| {
                    if this.go_back(window, cx) {
                        cx.stop_propagation();
                    }
                }),
            )
            .child(header)
            .child(beside_call(self.beside_call, body))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
    use time::Duration;

    use super::super::testing::{an_event, person};
    use super::*;
    use crate::a11y_tree;
    use crate::form::testing::{offline_client, run_jobs_until};

    struct Fx<'a> {
        page: Entity<EventsPage>,
        asked: Rc<std::cell::RefCell<Vec<(String, Act)>>>,
        cx: &'a mut VisualTestContext,
        _sub: gpui::Subscription,
        _kept: (tokio::runtime::Runtime, tempfile::TempDir),
    }

    fn listed(name: &str, hours: i64) -> Listed {
        let at = OffsetDateTime::now_utc() + Duration::hours(hours);
        Listed {
            event: Arc::new(an_event(name, at)),
            place: "#general, Acme".into(),
            voice: None,
        }
    }

    fn open(cx: &mut TestAppContext, all: Vec<Listed>) -> Fx<'_> {
        cx.update(crate::keys::bind_keys);
        let (rt, client, dir) = offline_client();
        let handle = crate::job::Jobs::on(rt.handle());
        let (page, cx) = cx.add_window_view(|window, cx| {
            let mut page = EventsPage::new(handle, client, Theme::load(true), cx);
            page.show(Some(all), HashSet::new(), true, cx);
            window.focus(&page.focus_handle(cx), cx);
            page
        });
        let asked = Rc::new(std::cell::RefCell::new(Vec::new()));
        let heard = asked.clone();
        let sub = cx.update(|_, cx| {
            cx.subscribe(&page, move |_, ask, _| {
                if let EventsAsk::Act(event, act) = ask {
                    heard.borrow_mut().push((event.name.clone(), *act));
                }
            })
        });
        cx.run_until_parked();
        Fx {
            page,
            asked,
            cx,
            _sub: sub,
            _kept: (rt, dir),
        }
    }

    #[gpui::test]
    fn without_a_connection_it_doesnt_say_nothings_coming_up(cx: &mut TestAppContext) {
        use yapp_client_core::ConnectionState;

        let f = open(cx, Vec::new());
        f.page.update(f.cx, |p, cx| {
            p.client.pretend_online();
            cx.notify();
        });
        f.cx.run_until_parked();
        assert!(a11y_tree::tree(f.cx).has("Status", "Nothing coming up"));
        // Never heard of any, or of none.
        for heard in [None, Some(Vec::new())] {
            f.page.update(f.cx, |p, cx| {
                let away = ConnectionState::Offline { retry_in_ms: 0 };
                p.client.pretend_connection(away);
                p.show(heard, HashSet::new(), true, cx);
            });
            f.cx.run_until_parked();
            let tree = a11y_tree::tree(f.cx);
            assert!(tree.has("Status", "Not connected"));
            assert!(!tree.has("Status", "Nothing coming up"));
        }
    }

    #[gpui::test]
    fn the_list_is_walked_answered_and_opened_with_the_keys(cx: &mut TestAppContext) {
        let f = open(cx, vec![listed("Games", 3), listed("Film", 30)]);
        f.cx.simulate_keystrokes("down g i");
        let day = {
            let at = OffsetDateTime::now_utc() + Duration::hours(30);
            EventDay(at.date())
        };
        assert_eq!(
            *f.asked.borrow(),
            [
                ("Film".to_owned(), Act::Going(day, true)),
                ("Film".to_owned(), Act::Interested(true))
            ]
        );
        f.cx.simulate_keystrokes("enter");
        let tree = a11y_tree::tree(f.cx);
        assert!(tree.has("Button", "Back to Events") && tree.has("Heading", "Film"));
        assert!(tree.has("Button", "Going, Film"), "it says whose");
        f.cx.simulate_keystrokes("g i");
        assert_eq!(
            f.asked.borrow()[2..],
            [
                ("Film".to_owned(), Act::Going(day, true)),
                ("Film".to_owned(), Act::Interested(true))
            ],
            "it's answered inside too"
        );
        f.cx.simulate_keystrokes("escape");
        assert!(a11y_tree::tree(f.cx).has("Heading", "Events"));
        f.cx.simulate_keystrokes("home enter");
        assert!(a11y_tree::tree(f.cx).has("Heading", "Games"));
    }

    #[gpui::test]
    fn an_answer_on_its_way_isnt_asked_twice_nor_one_thats_off(cx: &mut TestAppContext) {
        let (one, mut two) = (listed("Games", 3), listed("Film", 30));
        Arc::make_mut(&mut two.event).cancelled = true;
        let f = open(cx, vec![one.clone(), two.clone()]);
        f.page.update_in(f.cx, |p, _, cx| {
            let busy = HashSet::from([one.event.message_id]);
            p.show(Some(vec![one, two]), busy, true, cx);
        });
        f.cx.simulate_keystrokes("g down g");
        assert!(f.asked.borrow().is_empty());
    }

    #[gpui::test]
    fn one_that_goes_while_its_open_leads_back_to_the_list(cx: &mut TestAppContext) {
        let (one, two) = (listed("Games", 3), listed("Film", 30));
        let f = open(cx, vec![one.clone(), two]);
        f.cx.simulate_keystrokes("down enter");
        f.page.update_in(f.cx, |p, _, cx| {
            p.show(Some(vec![one.clone()]), HashSet::new(), true, cx);
        });
        f.cx.run_until_parked();
        f.cx.simulate_keystrokes("g");
        let asked = f.asked.borrow();
        assert_eq!(asked.len(), 1, "the keys are on the one left");
        assert_eq!(asked[0].0, "Games");
    }

    #[gpui::test]
    fn it_looks_again_when_the_time_changes_what_it_says(cx: &mut TestAppContext) {
        let f = open(cx, Vec::new());
        assert!(!f.page.read_with(f.cx, |p, _| p.next_look.waits()));
        let over = {
            let at = OffsetDateTime::now_utc() - Duration::minutes(60) + Duration::seconds(1);
            Listed {
                event: Arc::new(an_event("Games", at)),
                ..listed("Games", 0)
            }
        };
        f.page.update_in(f.cx, |p, _, cx| {
            p.show(Some(vec![over]), HashSet::new(), true, cx);
        });
        f.cx.run_until_parked();
        assert!(f.page.read_with(f.cx, |p, _| p.next_look.waits()));
        // The timer's clock is the test's, the event's is the computer's.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        (f.cx.executor()).advance_clock(std::time::Duration::from_secs(2));
        f.cx.run_until_parked();
        assert!(f.page.read_with(f.cx, |p, _| p.all().is_empty()), "over");
        assert!(!f.page.read_with(f.cx, |p, _| p.next_look.waits()));
    }

    #[gpui::test]
    fn everyone_going_is_named(cx: &mut TestAppContext) {
        let mut one = listed("Games", 3);
        let event = Arc::make_mut(&mut one.event);
        event.dates[0].going = vec![person("Bo"), person("Cy")];
        event.dates[0].going_count = 2;
        let f = open(cx, vec![one]);
        f.cx.simulate_keystrokes("enter");
        assert!(a11y_tree::tree(f.cx).has("List", "Going: Bo, Cy"));
    }

    #[gpui::test]
    fn a_press_opens_the_one_it_began_on_or_none(cx: &mut TestAppContext) {
        let (games, film) = (listed("Games", 3), listed("Film", 1));
        let f = open(cx, vec![games.clone()]);
        let at = f.cx.debug_bounds("event-row-0").unwrap().center();
        f.cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        // Another comes before it, under the pointer.
        f.page.update_in(f.cx, |p, _, cx| {
            p.show(Some(vec![film, games]), HashSet::new(), true, cx);
        });
        f.cx.run_until_parked();
        f.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        f.cx.run_until_parked();
        assert!(!a11y_tree::tree(f.cx).has("Heading", "Film"));
    }

    /// Games with nine going, of whom `named` are said by name.
    fn crowd(games: &Listed, count: u32, named: &[UserDto]) -> Vec<Listed> {
        let mut games = games.clone();
        let date = &mut Arc::make_mut(&mut games.event).dates[0];
        (date.going_count, date.going) = (count, named.to_vec());
        vec![games]
    }

    impl Fx<'_> {
        fn show(&mut self, all: Vec<Listed>) {
            self.page.update_in(self.cx, |p, _, cx| {
                p.show(Some(all), HashSet::new(), true, cx);
            });
        }

        /// Whether everyone going is being asked for; that question is dropped.
        fn asks_who(&mut self) -> bool {
            self.page.update_in(self.cx, |p, _, _| {
                p.inside.as_mut().unwrap()._task.take().is_some()
            })
        }
    }

    #[gpui::test]
    fn whos_going_is_asked_again_when_its_others(cx: &mut TestAppContext) {
        let games = listed("Games", 3);
        let (bo, cy) = (person("Bo"), person("Cy"));
        let nine = crowd(&games, 9, std::slice::from_ref(&bo));
        let mut f = open(cx, nine.clone());
        f.cx.simulate_keystrokes("enter");
        assert!(f.asks_who());
        f.show(nine.clone());
        assert!(!f.asks_who(), "nothing new");
        f.show(crowd(&games, 9, std::slice::from_ref(&cy)));
        assert!(f.asks_who(), "as many, but others");
        f.show(nine.clone());
        assert!(f.asks_who());
        // For a while they all fit by name.
        f.show(crowd(&games, 1, &[bo]));
        assert!(!f.asks_who());
        f.show(nine);
        assert!(f.asks_who(), "what's shown is the few");
    }

    #[gpui::test]
    fn whos_going_is_asked_again_after_it_failed(cx: &mut TestAppContext) {
        let nine = crowd(&listed("Games", 3), 9, &[person("Bo")]);
        let mut f = open(cx, nine.clone());
        f.cx.simulate_keystrokes("enter");
        let (page, rt) = (f.page.clone(), &f._kept.0);
        let failed = run_jobs_until(rt, f.cx, |cx| {
            page.read_with(cx, |p, _| {
                matches!(p.inside.as_ref().unwrap().people, Remote::Failed(_))
            })
        });
        assert!(failed, "nobody's there to say");
        f.asks_who();
        f.show(nine);
        assert!(f.asks_who());
    }
}
