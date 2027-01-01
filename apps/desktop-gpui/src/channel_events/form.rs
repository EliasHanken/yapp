//! The dialog that makes an event, or changes one: its name, when it starts (typed in
//! words, or a day picked in a month), how long, a voice channel, and what it's about; and
//! its channel, where that isn't known from where you asked for it.
//! Times are on your own clock, and it says so; an event made in another time zone keeps
//! its own.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use time::Time;
use yapp_client_core::ClientHandle;
use yapp_domain::{ChannelId, ClientMessageId, EventName, EventText, MessageId};
use yapp_protocol::channel_events::{EventDto, EventInput};

use super::start_time::{Starts, in_full, start_of, written};
use super::words;
use crate::dropdown::{Dropdown, DropdownOption, Picked};
use crate::errors;
use crate::form;
use crate::icons::Icon;
use crate::shell::input_colors;
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::day_grid::{DayGrid, GridEvent};
use crate::ui::icon_button::icon_button;
use crate::ui::in_view::in_view;
use crate::ui::problem::{not_yet, problem};

/// How long a new one is.
const USUAL_MINUTES: u32 = 120;
/// The hour a day picked before any time was typed starts at.
const EVENING: Time = time::macros::time!(20:00);

/// Said of a voice channel of the event's that you can't pick, instead of "None".
const UNSEEN_VOICE: &str = "One you can’t see";
const UNLISTED_VOICE: &str = "One that isn’t in your sidebar";

/// What the dialog is for.
pub(crate) enum Subject {
    /// Called `name` so far.
    New {
        name: String,
    },
    Change(Box<EventDto>),
}

pub(crate) enum EventFormEvent {
    Dismiss,
    /// The new one, by its message.
    Made(MessageId),
    Changed,
}

/// A channel the event can be in.
#[derive(Clone)]
pub(crate) struct Place {
    pub(crate) channel: ChannelId,
    /// Before its name in the list: a voice channel's, which has no `#`.
    pub(crate) sign: Option<Icon>,
    /// `#general`.
    pub(crate) name: String,
    /// The same among those of other workspaces: `#general, Acme`.
    pub(crate) full_name: String,
    /// The voice channels of its workspace.
    pub(crate) voice_channels: Vec<(ChannelId, String)>,
}

pub(crate) struct EventForm {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    subject: Subject,
    /// Where it can be. Never empty; you pick only among several.
    places: Vec<Place>,
    at: usize,
    place: Entity<Dropdown>,
    /// One for each of `places`, the same for every try there: one whose answer got lost
    /// isn't made twice.
    keys: Vec<ClientMessageId>,
    name: Entity<TextInput>,
    when: Entity<TextInput>,
    /// What's in `when`, as it was read when it was written.
    starts: Starts,
    text: Entity<TextInput>,
    month: Option<(Entity<DayGrid>, Subscription)>,
    length: Entity<Dropdown>,
    minutes: u32,
    voice: Entity<Dropdown>,
    in_voice: Option<ChannelId>,
    /// It was changed elsewhere since the dialog opened: what's new, with what was
    /// written here kept.
    changed_meanwhile: Option<String>,
    /// Something was asked for: what's missing is said from then on.
    tried: bool,
    error: Option<String>,
    busy: bool,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    _task: Option<Task<()>>,
}

impl EventEmitter<EventFormEvent> for EventForm {}

fn own_zone() -> Option<String> {
    TimeZone::system().iana_name().map(str::to_owned)
}

/// Which voice channel `event` is in, if you can see it.
fn voice_of(event: &EventDto) -> Option<ChannelId> {
    event.mine.as_ref()?.voice_channel
}

impl EventForm {
    /// With the one at `at` picked among `places`.
    pub(crate) fn new(
        (rt, client, theme): (crate::job::Jobs, ClientHandle, Theme),
        subject: Subject,
        places: Vec<Place>,
        at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let own = own_zone();
        let (name, when, about, starts, minutes, in_voice) = match &subject {
            Subject::New { name } => (
                name.clone(),
                String::new(),
                String::new(),
                Starts::of_new(own.as_deref()),
                USUAL_MINUTES,
                None,
            ),
            Subject::Change(e) => (
                e.name.clone(),
                written(start_of(e)),
                e.text.clone(),
                Starts::of(e, own.as_deref()),
                e.minutes,
                voice_of(e),
            ),
        };
        let colors = input_colors(&theme);
        let field = |hint: &'static str, text: String, cx: &mut Context<Self>| {
            cx.new(|cx| TextInput::new(hint, colors, cx).with_text(text))
        };
        let name = field("Board games", name, cx);
        let when = field("tomorrow 20:00, fri 19:30, 24 Dec", when, cx);
        let text = cx.new(|cx| {
            TextInput::new("What to bring, what it’s about", colors, cx)
                .multiline(5)
                .with_text(about)
        });
        let mut subs = Vec::new();
        for input in [&name, &when, &text] {
            subs.push(cx.subscribe_in(input, window, |this, _, _: &Submit, _, cx| this.save(cx)));
            // The month goes first, then the dialog.
            subs.push(
                cx.subscribe_in(input, window, |this, _, _: &Cancel, window, cx| match this
                    .month
                    .is_some()
                {
                    true => this.close_month(window, cx),
                    false => cx.emit(EventFormEvent::Dismiss),
                }),
            );
            subs.push(cx.subscribe(input, |this, _, _: &Changed, cx| {
                this.error = None;
                cx.notify();
            }));
        }
        // Read as it's written: a while later, "20:00" would be another day's.
        subs.push(cx.subscribe(&when, |this, when, _: &Changed, cx| {
            this.starts.read(when.read(cx).text(), Timestamp::now());
        }));
        let keys = places.iter().map(|_| ClientMessageId::new()).collect();
        let place = cx.new(|cx| Dropdown::new("event-channel", "Channel", theme, cx));
        subs.push(cx.subscribe(&place, |this, _, Picked(ix), cx| this.move_to(*ix, cx)));
        let length = cx.new(|cx| Dropdown::new("event-length", "How long", theme, cx));
        let voice = cx.new(|cx| Dropdown::new("event-voice", "Voice channel", theme, cx));
        subs.push(cx.subscribe(&length, move |this, _, Picked(ix), cx| {
            if let Some(minutes) = words::lengths(minutes).get(*ix) {
                this.minutes = *minutes;
                this.show_choices(cx);
            }
        }));
        subs.push(cx.subscribe(&voice, |this, _, Picked(ix), cx| {
            let channel = ix
                .checked_sub(1)
                .and_then(|ix| this.voice_channels().get(ix));
            this.in_voice = channel.map(|(id, _)| *id);
            this.show_choices(cx);
        }));
        window.focus(&name.focus_handle(cx), cx);
        let mut form = EventForm {
            theme,
            rt,
            client,
            subject,
            places,
            at,
            place,
            keys,
            name,
            when,
            starts,
            text,
            month: None,
            length,
            minutes,
            voice,
            in_voice,
            changed_meanwhile: None,
            tried: false,
            error: None,
            busy: false,
            focus: cx.focus_handle(),
            _subs: subs,
            _task: None,
        };
        form.show_choices(cx);
        form
    }

    fn voice_channels(&self) -> &[(ChannelId, String)] {
        &self.places[self.at].voice_channels
    }

    /// Have it in the channel at `ix` instead.
    fn move_to(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix == self.at || ix >= self.places.len() {
            return;
        }
        self.at = ix;
        let there = |id: &ChannelId| self.voice_channels().iter().any(|(c, _)| c == id);
        self.in_voice = self.in_voice.filter(there);
        self.error = None;
        self.show_choices(cx);
    }

    fn show_choices(&mut self, cx: &mut Context<Self>) {
        let first = match &self.subject {
            Subject::New { .. } => USUAL_MINUTES,
            Subject::Change(e) => e.minutes,
        };
        let lengths = words::lengths(first);
        let at = lengths.iter().position(|m| *m == self.minutes);
        let labels = lengths
            .into_iter()
            .map(|m| DropdownOption::new(words::length(m)));
        self.length
            .update(cx, |d, cx| d.set_options(labels.collect(), at, cx));
        // Sent as none, one you can't see stays the event's.
        let unseen = matches!(&self.subject,
            Subject::Change(e) if e.in_voice && voice_of(e).is_none());
        if let Some(id) = self.in_voice
            && self.voice_channels().iter().all(|(c, _)| *c != id)
        {
            let unlisted = (id, UNLISTED_VOICE.to_owned());
            self.places[self.at].voice_channels.push(unlisted);
        }
        let none = if unseen { UNSEEN_VOICE } else { "None" };
        let channels = self.voice_channels().iter();
        let at = self
            .in_voice
            .and_then(|id| self.voice_channels().iter().position(|(c, _)| *c == id))
            .map_or(0, |ix| ix + 1);
        let labels = std::iter::once(DropdownOption::new(none))
            .chain(channels.map(|(_, name)| DropdownOption::new(name.clone())))
            .collect();
        self.voice
            .update(cx, |d, cx| d.set_options(labels, Some(at), cx));
        let places = self.places.iter();
        let labels = places.map(|p| DropdownOption {
            sign: p.sign,
            ..DropdownOption::new(p.full_name.clone())
        });
        let (labels, at) = (labels.collect(), Some(self.at));
        self.place.update(cx, |d, cx| d.set_options(labels, at, cx));
        cx.notify();
    }

    /// The event as filled in, or what's in the way.
    fn filled_in(&self, now: Timestamp, cx: &App) -> Result<EventInput, String> {
        let says = |e: yapp_domain::EventError| errors::sentence(&e.to_string());
        let name = EventName::parse(self.name.read(cx).text()).map_err(says)?;
        let text = EventText::parse(self.text.read(cx).text()).map_err(says)?;
        let at = self.starts.at(now);
        let at = at.map_err(|e| errors::sentence(&e.to_string()))?;
        Ok(EventInput {
            name: name.as_str().to_owned(),
            text: text.as_str().to_owned(),
            starts: self.starts.to_send(at),
            minutes: self.minutes,
            voice_channel: self.in_voice,
        })
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.tried = true;
        let Ok(input) = self.filled_in(Timestamp::now(), cx) else {
            return cx.notify();
        };
        let (client, key) = (self.client.clone(), self.keys[self.at]);
        let job = match &self.subject {
            Subject::New { .. } => {
                let channel = self.places[self.at].channel;
                self.rt.spawn(async move {
                    let made = client.make_event(channel, key, input).await;
                    let made = made.map(EventFormEvent::Made);
                    made.map_err(|e| (e, None))
                })
            }
            Subject::Change(event) => {
                let event = event.clone();
                self.rt.spawn(async move {
                    let changed = client.change_event(&event, input).await;
                    let changed = changed.map(|()| EventFormEvent::Changed);
                    changed.map_err(|e| (e, client.changed_since(&event)))
                })
            }
        };
        self.busy = true;
        self.error = None;
        self.changed_meanwhile = None;
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(done)) => cx.emit(done),
                    Ok(Err((_, Some(newer)))) => this.take_newer(&newer, cx),
                    Ok(Err((e, None))) => this.error = Some(errors::user_message(&e, "the server")),
                    Err(e) => this.error = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The event was changed meanwhile, to `newer`: go on from that. What was written here
    /// stays, what was left alone becomes the new, and it says what's new.
    fn take_newer(&mut self, newer: &EventDto, cx: &mut Context<Self>) {
        let Subject::Change(old) = &self.subject else {
            return;
        };
        let mut news = Vec::new();
        if newer.name != old.name {
            news.push(format!("it’s called “{}”", newer.name));
            follow(&self.name, &old.name, &newer.name, cx);
        }
        let (was, is) = (start_of(old), start_of(newer));
        if (was, &old.starts.zone) != (is, &newer.starts.zone) {
            news.push(format!("it starts {}", in_full(is)));
            if follow(&self.when, &written(was), &written(is), cx) {
                self.starts = Starts::of(newer, own_zone().as_deref());
            }
        }
        if newer.minutes != old.minutes {
            news.push(format!("it takes {}", words::length(newer.minutes)));
            if self.minutes == old.minutes {
                self.minutes = newer.minutes;
            }
        }
        if (newer.in_voice, voice_of(newer)) != (old.in_voice, voice_of(old)) {
            news.push("its voice channel has changed".to_owned());
            if self.in_voice == voice_of(old) {
                self.in_voice = voice_of(newer);
            }
        }
        if newer.text != old.text {
            news.push("what it’s about has changed".to_owned());
            follow(&self.text, &old.text, &newer.text, cx);
        }
        let news = match news.split_last() {
            None => String::new(),
            Some((one, [])) => format!(": {one}"),
            Some((last, rest)) => format!(": {} and {last}", rest.join(", ")),
        };
        self.changed_meanwhile = Some(format!(
            "Someone changed this event meanwhile{news}. What you wrote is still here: save \
             again to use it."
        ));
        self.subject = Subject::Change(Box::new(newer.clone()));
        self.show_choices(cx);
    }

    /// Show the month, with the keys in it, or put it away and give them back.
    pub(crate) fn toggle_month(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.month.is_some() {
            return self.close_month(window, cx);
        }
        let today = self.starts.today(Timestamp::now());
        let at = self.starts.last_read().map_or(today, |at| at.date());
        let theme = self.theme;
        let grid = cx.new(|cx| DayGrid::new(theme, today, at, cx));
        let sub = cx.subscribe_in(&grid, window, |this, _, came, window, cx| {
            if let GridEvent::Picked(day) = came {
                let clock = this.starts.last_read().map_or(EVENING, |at| at.time());
                let text = written(day.with_time(clock));
                this.when.update(cx, |input, cx| input.set_text(text, cx));
            }
            this.close_month(window, cx);
        });
        window.focus(&grid.focus_handle(cx), cx);
        self.month = Some((grid, sub));
        cx.notify();
    }

    fn close_month(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.month = None;
        window.focus(&self.when.focus_handle(cx), cx);
        cx.notify();
    }

    /// Under the time: what it was read as and on whose clock, or how to say it.
    fn render_reading(&self, cx: &App) -> gpui::AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let empty = self.when.read(cx).text().trim().is_empty();
        match self.starts.at(Timestamp::now()) {
            Ok(at) => div()
                .text_color(c.soft)
                .child(self.starts.said(at))
                .into_any_element(),
            Err(why) if !empty || self.tried => {
                not_yet(errors::sentence(&why.to_string()), &t).into_any_element()
            }
            Err(_) => div()
                .text_color(c.muted)
                .child(format!("A day and a time, in {}", self.starts.whose()))
                .into_any_element(),
        }
    }
}

/// Make `input` say `now` if it still says `was`; whether it did.
fn follow(input: &Entity<TextInput>, was: &str, now: &str, cx: &mut App) -> bool {
    let untouched = input.read(cx).text().trim() == was.trim();
    if untouched {
        input.update(cx, |input, cx| input.set_text(now.to_owned(), cx));
    }
    untouched
}

impl Focusable for EventForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl Render for EventForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let (title, does, doing) = match &self.subject {
            Subject::New { .. } => ("New event", "Create event", "Creating…"),
            Subject::Change(_) => ("Change event", "Save", "Saving…"),
        };
        let subtitle = match &self.subject {
            Subject::New { .. } => {
                let place = &self.places[self.at].name;
                format!("Everyone in {place} sees it and can answer.")
            }
            Subject::Change(e) if e.dates.iter().any(|d| d.going_count > 0) => {
                "A new time asks those going again, and tells everyone who answered.".to_owned()
            }
            Subject::Change(_) => "Everyone who answered is told of a new time.".to_owned(),
        };
        let now = Timestamp::now();
        let filled_in = self.filled_in(now, cx);
        // The time says its own under its field.
        let missing = (self.tried && self.starts.at(now).is_ok())
            .then(|| filled_in.as_ref().err().cloned())
            .flatten();
        let ready = filled_in.is_ok();
        let button: SharedString = if self.busy { doing } else { does }.into();
        let pick = icon_button("event-month", Icon::Calendar, "Pick a day", &t)
            .focusable()
            .debug_selector(|| "event-month".into())
            .on_click(cx.listener(|this, _, window, cx| this.toggle_month(window, cx)))
            .into_any_element();
        let labelled = |label: &'static str, picker: &Entity<Dropdown>| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(Theme::space(1))
                .child(div().font_weight(FontWeight::MEDIUM).child(label))
                .child(picker.clone())
        };
        let in_one = matches!(&self.subject, Subject::Change(e) if e.in_voice);
        let voices = (in_one || !self.voice_channels().is_empty())
            .then(|| labelled("Voice channel", &self.voice));
        let place = (self.places.len() > 1).then(|| labelled("Channel", &self.place));
        form::trap_focus(div().id("event-form"), &self.focus)
            .role(Role::Dialog)
            .aria_label(title)
            .debug_selector(|| "event-form".into())
            .w(px(460.0))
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
            .child(in_view(
                "event-form-top",
                form::dialog_header(
                    title,
                    Some(subtitle.into()),
                    icon_button("event-form-close", Icon::Close, "Close (Esc)", &t)
                        .focusable()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(EventFormEvent::Dismiss))),
                    &t,
                ),
            ))
            .child(in_view(
                "event-form-name",
                form::field("Name", &self.name, &t, window, cx),
            ))
            .children(place.map(|place| in_view("event-form-channel", place)))
            .child(in_view(
                "event-form-starts",
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(2))
                    .child(form::field_ending(
                        "Starts", &self.when, pick, &t, window, cx,
                    ))
                    .child(self.render_reading(cx)),
            ))
            .children(
                (self.month.as_ref()).map(|(grid, _)| in_view("event-form-month", grid.clone())),
            )
            .child(in_view(
                "event-form-choices",
                div()
                    .flex()
                    .gap(Theme::space(3))
                    .child(labelled("How long", &self.length))
                    .children(voices),
            ))
            .child(in_view(
                "event-form-about",
                form::field("About (optional)", &self.text, &t, window, cx),
            ))
            .children(missing.map(|why| not_yet(why, &t)))
            .children(self.changed_meanwhile.clone().map(|why| not_yet(why, &t)))
            .children(self.error.clone().map(|e| problem(e, &t)))
            .child(in_view(
                "event-form-end",
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(Theme::space(2))
                    .child(
                        button::secondary_button("event-form-cancel", "Cancel", &t)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(EventFormEvent::Dismiss))),
                    )
                    .child(
                        button::answering_button("event-form-save", button, ready, self.busy, &t)
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    ),
            ))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};
    use time::macros::{date, datetime, time};

    use super::super::testing::an_event;
    use super::*;
    use crate::form::testing::{distinct, offline_client, press, tab_stops};

    fn open(
        cx: &mut TestAppContext,
        subject: Subject,
    ) -> (
        Entity<EventForm>,
        &mut VisualTestContext,
        (tokio::runtime::Runtime, tempfile::TempDir),
    ) {
        cx.update(crate::keys::bind_keys);
        let (rt, client, dir) = offline_client();
        let handle = crate::job::Jobs::on(rt.handle());
        let voice = vec![(ChannelId::new(), "Lounge".to_owned())];
        let (view, cx) = cx.add_window_view(|window, cx| {
            let place = Place {
                channel: ChannelId::new(),
                sign: None,
                name: "#general".to_owned(),
                full_name: "#general, Acme".to_owned(),
                voice_channels: voice,
            };
            let kept = (handle, client, Theme::load(true));
            EventForm::new(kept, subject, vec![place], 0, window, cx)
        });
        cx.run_until_parked();
        (view, cx, (rt, dir))
    }

    fn a_new_one() -> Subject {
        Subject::New {
            name: String::new(),
        }
    }

    /// Create, whose answer was lost, another channel, and back again.
    #[gpui::test]
    fn going_to_another_channel_and_back_doesnt_make_it_twice(cx: &mut TestAppContext) {
        let (view, cx, _kept) = open(cx, a_new_one());
        view.update(cx, |f, cx| {
            let other = Place {
                channel: ChannelId::new(),
                ..f.places[0].clone()
            };
            f.places.push(other);
            f.keys.push(ClientMessageId::new());
            let first = f.keys[f.at];
            f.move_to(1, cx);
            assert_ne!(f.keys[f.at], first, "that would be another event");
            f.move_to(0, cx);
            assert_eq!(f.keys[f.at], first);
        });
    }

    #[gpui::test]
    fn an_event_is_written_with_the_keyboard_alone(cx: &mut TestAppContext) {
        let (view, cx, _kept) = open(cx, a_new_one());
        cx.simulate_input("Board games");
        cx.simulate_keystrokes("tab");
        cx.simulate_input("31 December 2099 19:30");
        let filled = view
            .read_with(cx, |f, cx| f.filled_in(Timestamp::now(), cx))
            .unwrap();
        assert_eq!(filled.name, "Board games");
        assert_eq!(filled.starts.day, time::macros::date!(2099 - 12 - 31));
        assert_eq!(filled.starts.clock, time!(19:30));
        assert_eq!(filled.minutes, USUAL_MINUTES);
        // The month: a day on, and the time typed stays.
        cx.simulate_keystrokes("tab");
        view.update_in(cx, |f, window, cx| f.toggle_month(window, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("right enter");
        let filled = view
            .read_with(cx, |f, cx| f.filled_in(Timestamp::now(), cx))
            .unwrap();
        assert_eq!(filled.starts.day, time::macros::date!(2100 - 01 - 01));
        assert_eq!(filled.starts.clock, time!(19:30));
        let when = view.read_with(cx, |f, cx| f.when.focus_handle(cx));
        assert!(
            cx.update(|window, _| when.is_focused(window)),
            "the keys are back"
        );
    }

    #[gpui::test]
    fn create_pressed_too_early_isnt_disabled_and_says_whats_missing(cx: &mut TestAppContext) {
        let (view, cx, _kept) = open(cx, a_new_one());
        view.update(cx, |f, cx| {
            let when = "31 December 2099 19:30";
            f.when.update(cx, |input, cx| input.set_text(when, cx));
        });
        cx.run_until_parked();
        let why = view.read_with(cx, |f, cx| f.filled_in(Timestamp::now(), cx));
        let why = why.expect_err("it has no name");
        let tree = crate::a11y_tree::tree(cx);
        assert!(!tree.labelled("Create event").disabled);
        assert!(!tree.has("Status", &why));
        press(cx, "event-form-save");
        assert!(crate::a11y_tree::tree(cx).has("Status", &why), "{why}");
    }

    #[gpui::test]
    fn escape_puts_the_month_away_before_the_dialog(cx: &mut TestAppContext) {
        let (view, cx, _kept) = open(cx, a_new_one());
        let gone = std::rc::Rc::new(std::cell::Cell::new(false));
        let heard = gone.clone();
        let _sub = cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event, _| {
                heard.set(matches!(event, EventFormEvent::Dismiss))
            })
        });
        // From its days, and from a button over them.
        for keys in ["escape", "shift-tab escape"] {
            view.update_in(cx, |f, window, cx| f.toggle_month(window, cx));
            cx.run_until_parked();
            cx.simulate_keystrokes(keys);
            assert!(view.read_with(cx, |f, _| f.month.is_none()) && !gone.get());
        }
        cx.simulate_keystrokes("escape");
        assert!(gone.get(), "then the dialog");
    }

    #[gpui::test]
    fn tab_walks_the_whole_dialog_and_wraps(cx: &mut TestAppContext) {
        let (view, cx, _kept) = open(cx, a_new_one());
        let (dialog, name) = view.read_with(cx, |f, cx| (f.focus.clone(), f.name.focus_handle(cx)));
        // Starts, its calendar, how long, voice, about, Cancel, Create, Close, the name.
        let stops = tab_stops(cx, &dialog, 9);
        assert_eq!(stops[8], name);
        assert_eq!(distinct(&stops), 9);
    }

    #[gpui::test]
    fn a_change_keeps_its_time_zone_and_a_time_left_alone(cx: &mut TestAppContext) {
        let mut event = an_event("Games", datetime!(2020-01-08 19:00 UTC));
        event.starts.zone = "Asia/Tokyo".into();
        let (view, cx, _kept) = open(cx, Subject::Change(Box::new(event.clone())));
        let filled = view
            .read_with(cx, |f, cx| f.filled_in(Timestamp::now(), cx))
            .unwrap();
        assert_eq!(filled.starts, event.starts, "though it has passed");
    }

    #[gpui::test]
    fn a_time_gone_by_since_it_was_written_isnt_saved_as_tomorrows(cx: &mut TestAppContext) {
        let (view, cx, _kept) = open(cx, a_new_one());
        cx.simulate_input("Board games");
        view.update(cx, |f, cx| {
            f.when.update(cx, |input, cx| input.set_text("20:00", cx));
        });
        let two_days_ago = Timestamp::now() - jiff::SignedDuration::from_hours(48);
        view.update(cx, |f, cx| {
            f.starts.read("20:00", two_days_ago);
            f.save(cx);
            assert!(!f.busy, "nothing is sent");
        });
        cx.run_until_parked();
        let tree = crate::a11y_tree::tree(cx);
        let said = |n: &crate::a11y_tree::A11yNode| {
            (n.label.as_deref()).is_some_and(|l| l.contains("That time has passed"))
        };
        assert!(tree.nodes.iter().any(said));
    }

    /// Changed by someone else while the dialog is open: a new name and a new time.
    #[gpui::test]
    fn one_changed_meanwhile_goes_on_from_there_with_what_was_written(cx: &mut TestAppContext) {
        let old = an_event("Games", datetime!(2099-01-08 19:00 UTC));
        let (view, cx, _kept) = open(cx, Subject::Change(Box::new(old.clone())));
        cx.simulate_input(" and snacks");
        let mut newer = old.clone();
        newer.version += 1;
        newer.name = "Film".into();
        newer.starts.day = date!(2099 - 02 - 01);
        newer.minutes = 180;
        view.update(cx, |f, cx| f.take_newer(&newer, cx));
        cx.run_until_parked();
        view.read_with(cx, |f, cx| {
            let filled = f.filled_in(Timestamp::now(), cx).unwrap();
            assert_eq!(filled.name, "Games and snacks", "what was written stays");
            assert_eq!((filled.starts, filled.minutes), (newer.starts.clone(), 180));
            let Subject::Change(now) = &f.subject else {
                panic!("still a change");
            };
            assert_eq!(now.version, newer.version, "so saving isn't refused again");
            assert_eq!(
                f.changed_meanwhile.as_deref(),
                Some(
                    "Someone changed this event meanwhile: it’s called “Film”, it starts Sun 1 \
                     February 2099, 19:00 and it takes 3 h. What you wrote is still here: save \
                     again to use it."
                )
            );
        });
    }

    #[gpui::test]
    fn a_voice_channel_you_cant_pick_is_said_and_kept(cx: &mut TestAppContext) {
        let mut event = an_event("Games", datetime!(2099-01-08 19:00 UTC));
        event.in_voice = true;
        let (view, cx, _kept) = open(cx, Subject::Change(Box::new(event.clone())));
        let picker = |cx: &mut VisualTestContext, says: &str| {
            let tree = crate::a11y_tree::tree(cx);
            let said = |n: &crate::a11y_tree::A11yNode| {
                [&n.label, &n.value]
                    .iter()
                    .any(|t| t.as_deref().is_some_and(|t| t.contains(says)))
            };
            tree.nodes.iter().any(said)
        };
        assert!(picker(cx, UNSEEN_VOICE), "the server keeps it");
        let elsewhere = ChannelId::new();
        event.mine = Some(yapp_protocol::channel_events::MyEventDto {
            voice_channel: Some(elsewhere),
            ..Default::default()
        });
        event.version += 1;
        view.update(cx, |f, cx| f.take_newer(&event, cx));
        cx.run_until_parked();
        assert!(picker(cx, UNLISTED_VOICE));
        let filled = view.read_with(cx, |f, cx| f.filled_in(Timestamp::now(), cx));
        assert_eq!(filled.unwrap().voice_channel, Some(elsewhere));
    }
}
