//! The dialog that makes an event, or changes one: its name, when it starts (typed in
//! words, or a day picked in a month), how long, a voice channel, and what it's about.
//! Times are on your own clock, and it says so; an event made in another time zone keeps
//! its own.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};
use jiff::tz::TimeZone;
use time::{Date, PrimitiveDateTime, Time};
use yapp_client_core::ClientHandle;
use yapp_client_core::scheduled::when::parse_when;
use yapp_domain::{ChannelId, ClientMessageId, EventName, EventText, ZoneName};
use yapp_protocol::channel_events::{EventDto, EventInput, EventTimeDto};

use super::day_grid::{DayGrid, GridEvent};
use super::words;
use crate::dropdown::{Dropdown, DropdownOption, Picked};
use crate::errors;
use crate::form;
use crate::icons::Icon;
use crate::shell::input_colors;
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::icon_button::icon_button;
use crate::ui::problem::{not_yet, problem};

/// How long a new one is.
const USUAL_MINUTES: u32 = 120;
/// The hour a day picked before any time was typed starts at.
const EVENING: Time = time::macros::time!(20:00);
const NO_ZONE: &str = "Etc/UTC";

/// What the dialog is for.
pub(crate) enum Subject {
    New { channel: ChannelId, name: String },
    Change(Box<EventDto>),
}

pub(crate) enum EventFormEvent {
    Dismiss,
    Saved,
}

pub(crate) struct EventForm {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    subject: Subject,
    /// In which channel it is, by name.
    place: String,
    /// The time zone the time is written in.
    zone: String,
    /// The same for every try, so one whose answer got lost isn't made twice.
    key: ClientMessageId,
    name: Entity<TextInput>,
    when: Entity<TextInput>,
    text: Entity<TextInput>,
    month: Option<(Entity<DayGrid>, Subscription)>,
    length: Entity<Dropdown>,
    minutes: u32,
    voice: Entity<Dropdown>,
    voice_channels: Vec<(ChannelId, String)>,
    in_voice: Option<ChannelId>,
    /// Something was asked for: what's missing is said from then on.
    tried: bool,
    error: Option<String>,
    busy: bool,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    _task: Option<Task<()>>,
}

impl EventEmitter<EventFormEvent> for EventForm {}

/// Now, on the clock of `zone`.
fn now_in(zone: &str) -> PrimitiveDateTime {
    let tz = TimeZone::get(zone).unwrap_or(TimeZone::UTC);
    let now = jiff::Zoned::now().with_time_zone(tz).datetime();
    let written = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        now.year(),
        now.month(),
        now.day(),
        now.hour(),
        now.minute()
    );
    let format = time::macros::format_description!("[year]-[month]-[day] [hour]:[minute]");
    PrimitiveDateTime::parse(&written, format).unwrap_or(PrimitiveDateTime::MIN)
}

/// `at` as typed into the field: "8 January 2027 20:00".
fn typed(day: Date, clock: Time) -> String {
    format!(
        "{} {} {} {:02}:{:02}",
        day.day(),
        day.month(),
        day.year(),
        clock.hour(),
        clock.minute()
    )
}

/// What the typed time was read as: "Fri 8 January 2027, 20:00".
fn read_as(at: PrimitiveDateTime) -> String {
    let weekday = &at.weekday().to_string()[..3];
    let (day, month, year) = (at.day(), at.month(), at.year());
    format!(
        "{weekday} {day} {month} {year}, {:02}:{:02}",
        at.hour(),
        at.minute()
    )
}

impl EventForm {
    pub(crate) fn new(
        (rt, client, theme): (tokio::runtime::Handle, ClientHandle, Theme),
        subject: Subject,
        place: String,
        voice_channels: Vec<(ChannelId, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let own_zone = || TimeZone::system().iana_name().map(str::to_owned);
        let (name, when, about, zone, minutes, in_voice) = match &subject {
            Subject::New { name, .. } => (
                name.clone(),
                String::new(),
                String::new(),
                own_zone().unwrap_or_else(|| NO_ZONE.to_owned()),
                USUAL_MINUTES,
                None,
            ),
            Subject::Change(e) => (
                e.name.clone(),
                typed(e.starts.day, e.starts.clock),
                e.text.clone(),
                e.starts.zone.clone(),
                e.minutes,
                e.mine.as_ref().and_then(|m| m.voice_channel),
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
        let length = cx.new(|cx| Dropdown::new("event-length", "How long", theme, cx));
        let voice = cx.new(|cx| Dropdown::new("event-voice", "Voice channel", theme, cx));
        subs.push(cx.subscribe(&length, move |this, _, Picked(ix), cx| {
            if let Some(minutes) = words::lengths(minutes).get(*ix) {
                this.minutes = *minutes;
                this.show_choices(cx);
            }
        }));
        subs.push(cx.subscribe(&voice, |this, _, Picked(ix), cx| {
            let channel = ix.checked_sub(1).and_then(|ix| this.voice_channels.get(ix));
            this.in_voice = channel.map(|(id, _)| *id);
            this.show_choices(cx);
        }));
        window.focus(&name.focus_handle(cx), cx);
        let mut form = EventForm {
            theme,
            rt,
            client,
            subject,
            place,
            zone,
            key: ClientMessageId::new(),
            name,
            when,
            text,
            month: None,
            length,
            minutes,
            voice,
            voice_channels,
            in_voice,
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
        let channels = self.voice_channels.iter();
        let at = self
            .in_voice
            .and_then(|id| self.voice_channels.iter().position(|(c, _)| *c == id))
            .map_or(0, |ix| ix + 1);
        let labels = std::iter::once(DropdownOption::new("None"))
            .chain(channels.map(|(_, name)| DropdownOption::new(name.clone())))
            .collect();
        self.voice
            .update(cx, |d, cx| d.set_options(labels, Some(at), cx));
        cx.notify();
    }

    /// When it starts, or what's missing.
    fn starts(&self, cx: &App) -> Result<PrimitiveDateTime, String> {
        let text = self.when.read(cx).text().trim().to_owned();
        // A change that leaves the time alone keeps it, also one that has begun.
        if let Subject::Change(e) = &self.subject
            && text == typed(e.starts.day, e.starts.clock)
        {
            return Ok(PrimitiveDateTime::new(e.starts.day, e.starts.clock));
        }
        parse_when(&text, now_in(&self.zone)).map_err(|e| errors::sentence(&e.to_string()))
    }

    /// The event as filled in, or what's in the way.
    fn filled_in(&self, cx: &App) -> Result<EventInput, String> {
        let says = |e: yapp_domain::EventError| errors::sentence(&e.to_string());
        let name = EventName::parse(self.name.read(cx).text()).map_err(says)?;
        let text = EventText::parse(self.text.read(cx).text()).map_err(says)?;
        let at = self.starts(cx)?;
        Ok(EventInput {
            name: name.as_str().to_owned(),
            text: text.as_str().to_owned(),
            starts: EventTimeDto {
                day: at.date(),
                clock: at.time(),
                zone: self.zone.clone(),
            },
            minutes: self.minutes,
            voice_channel: self.in_voice,
        })
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.tried = true;
        let Ok(input) = self.filled_in(cx) else {
            return cx.notify();
        };
        let (client, key) = (self.client.clone(), self.key);
        let job = match &self.subject {
            Subject::New { channel, .. } => {
                let channel = *channel;
                self.rt
                    .spawn(async move { client.make_event(channel, key, input).await.map(drop) })
            }
            Subject::Change(event) => {
                let event = event.clone();
                self.rt
                    .spawn(async move { client.change_event(&event, input).await })
            }
        };
        self.busy = true;
        self.error = None;
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = match job.await {
                Ok(r) => r.map_err(|e| errors::user_message(&e, "the server")),
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(()) => cx.emit(EventFormEvent::Saved),
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Show the month, with the keys in it, or put it away and give them back.
    fn toggle_month(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.month.is_some() {
            return self.close_month(window, cx);
        }
        let today = now_in(&self.zone).date();
        let at = self.starts(cx).map_or(today, |at| at.date());
        let theme = self.theme;
        let grid = cx.new(|cx| DayGrid::new(theme, today, at, cx));
        let sub = cx.subscribe_in(&grid, window, |this, _, came, window, cx| {
            if let GridEvent::Picked(day) = came {
                let clock = this.starts(cx).map_or(EVENING, |at| at.time());
                let text = typed(*day, clock);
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
        let place = ZoneName::parse(&self.zone).map_or_else(|_| "UTC".into(), |z| z.place());
        let own = TimeZone::system().iana_name() == Some(self.zone.as_str());
        let clock = match own {
            true => format!("your time ({place})"),
            false => format!("{place} time, as it was made"),
        };
        let empty = self.when.read(cx).text().trim().is_empty();
        match self.starts(cx) {
            Ok(at) => div()
                .text_color(c.soft)
                .child(format!("{}, {clock}", read_as(at)))
                .into_any_element(),
            Err(why) if !empty || self.tried => not_yet(why, &t).into_any_element(),
            Err(_) => div()
                .text_color(c.muted)
                .child(format!("A day and a time, in {clock}"))
                .into_any_element(),
        }
    }
}

impl Focusable for EventForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl Render for EventForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let (title, does, doing) = match &self.subject {
            Subject::New { .. } => ("New event", "Create event", "Creating…"),
            Subject::Change(_) => ("Change event", "Save", "Saving…"),
        };
        let subtitle = match &self.subject {
            Subject::New { .. } => format!("Everyone in {} sees it and can answer.", self.place),
            Subject::Change(e) if e.dates.iter().any(|d| d.going_count > 0) => {
                "A new time asks those going again, and tells everyone who answered.".to_owned()
            }
            Subject::Change(_) => "Everyone who answered is told of a new time.".to_owned(),
        };
        let filled_in = self.filled_in(cx);
        // The time says its own under its field.
        let missing = (self.tried && self.starts(cx).is_ok())
            .then(|| filled_in.as_ref().err().cloned())
            .flatten();
        let ready = !self.busy && filled_in.is_ok();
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
        let voices =
            (!self.voice_channels.is_empty()).then(|| labelled("Voice channel", &self.voice));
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
            .child(form::dialog_header(
                title,
                Some(subtitle.into()),
                icon_button("event-form-close", Icon::Close, "Close (Esc)", &t)
                    .focusable()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(EventFormEvent::Dismiss))),
                &t,
            ))
            .child(form::field("Name", &self.name, &t, window, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(2))
                    .child(form::field_ending(
                        "Starts", &self.when, pick, &t, window, cx,
                    ))
                    .child(self.render_reading(cx))
                    .children(self.month.as_ref().map(|(grid, _)| grid.clone())),
            )
            .child(
                div()
                    .flex()
                    .gap(Theme::space(3))
                    .child(labelled("How long", &self.length))
                    .children(voices),
            )
            .child(form::field("About (optional)", &self.text, &t, window, cx))
            .children(missing.map(|why| not_yet(why, &t)))
            .children(self.error.clone().map(|e| problem(e, &t)))
            .child(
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
                        button::primary_button("event-form-save", button, ready, &t)
                            .debug_selector(|| "event-form-save".into())
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};
    use time::macros::{datetime, time};

    use super::super::testing::an_event;
    use super::*;
    use crate::form::testing::{distinct, offline_client, tab_stops};

    fn open<'a>(
        cx: &'a mut TestAppContext,
        subject: Subject,
    ) -> (
        Entity<EventForm>,
        &'a mut VisualTestContext,
        (tokio::runtime::Runtime, tempfile::TempDir),
    ) {
        cx.update(|cx| {
            form::bind_keys(cx);
            crate::text_input::bind_keys(cx);
            crate::dropdown::bind_keys(cx);
            super::super::day_grid::bind_keys(cx);
        });
        let (rt, client, dir) = offline_client();
        let handle = rt.handle().clone();
        let voice = vec![(ChannelId::new(), "Lounge".to_owned())];
        let (view, cx) = cx.add_window_view(|window, cx| {
            let place = "#general".to_owned();
            let kept = (handle, client, Theme::load(true));
            EventForm::new(kept, subject, place, voice, window, cx)
        });
        cx.run_until_parked();
        (view, cx, (rt, dir))
    }

    fn a_new_one() -> Subject {
        Subject::New {
            channel: ChannelId::new(),
            name: String::new(),
        }
    }

    #[gpui::test]
    fn an_event_is_written_with_the_keyboard_alone(cx: &mut TestAppContext) {
        let (view, cx, _kept) = open(cx, a_new_one());
        cx.simulate_input("Board games");
        cx.simulate_keystrokes("tab");
        cx.simulate_input("31 December 2099 19:30");
        let filled = view.read_with(cx, |f, cx| f.filled_in(cx)).unwrap();
        assert_eq!(filled.name, "Board games");
        assert_eq!(filled.starts.day, time::macros::date!(2099 - 12 - 31));
        assert_eq!(filled.starts.clock, time!(19:30));
        assert_eq!(filled.minutes, USUAL_MINUTES);
        // The month: a day on, and the time typed stays.
        cx.simulate_keystrokes("tab");
        view.update_in(cx, |f, window, cx| f.toggle_month(window, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("right enter");
        let filled = view.read_with(cx, |f, cx| f.filled_in(cx)).unwrap();
        assert_eq!(filled.starts.day, time::macros::date!(2100 - 01 - 01));
        assert_eq!(filled.starts.clock, time!(19:30));
        let when = view.read_with(cx, |f, cx| f.when.focus_handle(cx));
        assert!(
            cx.update(|window, _| when.is_focused(window)),
            "the keys are back"
        );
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
        view.update_in(cx, |f, window, cx| f.toggle_month(window, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        assert!(view.read_with(cx, |f, _| f.month.is_none()) && !gone.get());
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
        let filled = view.read_with(cx, |f, cx| f.filled_in(cx)).unwrap();
        assert_eq!(filled.starts, event.starts, "though it has passed");
    }

    #[test]
    fn whats_typed_is_said_back() {
        assert_eq!(
            read_as(datetime!(2027-01-08 20:00)),
            "Fri 8 January 2027, 20:00"
        );
        let now = datetime!(2026-12-23 12:00);
        let back = parse_when(&typed(now.date(), time!(20:00)), now);
        assert_eq!(back, Ok(datetime!(2026-12-23 20:00)));
    }
}
