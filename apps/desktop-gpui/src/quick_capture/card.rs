//! Where a capture goes, and a few words with it. Two steps, so one Enter too many can't
//! send it: the first picks the place, the second (on a button that names it in full)
//! sends.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyDownEvent, KeyUpEvent, ObjectFit, ParentElement as _,
    Pixels, Render, Role, SharedString, Size, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, Subscription, Window, div, img, prelude::FluentBuilder as _, px,
};
use yapp_client_core::{ClientHandle, ConnectionState};
use yapp_protocol::http::UserDto;

use super::picture::{Capture, PREVIEW};
use super::places::{self, Place};
use crate::attachments::{fit_within, format_size};
use crate::form;
use crate::icons::{Icon, icon};
use crate::search::{SelectNext, SelectPrev};
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button::{ghost_button, primary_button, secondary_button};
use crate::ui::problem::problem;
use crate::ui::row::Row;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::section_label::section_label;

/// The card's window.
pub(crate) const SIZE: Size<Pixels> = Size {
    width: px(420.0),
    height: px(500.0),
};
/// The key context of ↑ and ↓ in the list of places.
pub(crate) const KEY_CONTEXT: &str = "CaptureCard";
/// For this long after picking a place Enter doesn't send: it may be a second press meant
/// for the list.
const SETTLE: Duration = Duration::from_millis(400);

/// A capture on its way: all that's needed to send it, or to open the card on it again.
#[derive(Clone)]
pub(crate) struct Draft {
    pub capture: Capture,
    pub place: Place,
    pub text: String,
}

pub(crate) enum CardEvent {
    Send(Draft),
    Discard,
}

enum Step {
    Where,
    Caption { to: Place, picked: Picked },
}

/// How the place was picked, which decides when Enter means Send.
#[derive(Debug, Clone, Copy, Default)]
struct Picked {
    /// When; `None` for a capture taken back, whose place was picked long ago.
    at: Option<Instant>,
    /// By the Enter that's still down: held, it repeats.
    enter_down: bool,
}

pub(crate) struct Card {
    client: ClientHandle,
    capture: Capture,
    step: Step,
    query: Entity<TextInput>,
    caption: Entity<TextInput>,
    /// The people you could begin a conversation with, once they're known.
    people: Vec<UserDto>,
    /// Everywhere it can go now.
    places: Vec<Place>,
    /// The places listed: the recent ones, or those matching what's typed.
    shown: Vec<Place>,
    /// The one Enter picks. None until you type or press an arrow key: a recent place is
    /// an offer, not a choice.
    selected: Option<Place>,
    /// What went wrong, to say above the buttons.
    problem: Option<SharedString>,
    /// People watching your screen may see this card.
    watched: bool,
    scope: FocusHandle,
    theme: Theme,
    _subs: Vec<Subscription>,
}

impl EventEmitter<CardEvent> for Card {}

impl Focusable for Card {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.step {
            Step::Where => self.query.focus_handle(cx),
            Step::Caption { .. } => self.caption.focus_handle(cx),
        }
    }
}

impl Card {
    /// A card for a new `capture`.
    pub(crate) fn new(
        client: ClientHandle,
        capture: Capture,
        people: Vec<UserDto>,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = crate::shell::input_colors(&theme);
        let query = cx.new(|cx| TextInput::new("Find a channel or a person", colors, cx));
        let caption = cx.new(|cx| TextInput::new("Say something about it", colors, cx));
        query.update(cx, |q, cx| q.set_label("Where to", cx));
        let subs = vec![
            cx.subscribe(&query, |this, _, _: &Changed, cx| this.query_changed(cx)),
            cx.subscribe_in(&query, window, |this, _, _: &Submit, window, cx| {
                if let Some(place) = this.selected.clone() {
                    this.pick(place, true, window, cx);
                }
            }),
            cx.subscribe_in(&query, window, |this, _, _: &Cancel, window, cx| {
                this.back(window, cx)
            }),
            cx.subscribe(&caption, |this, _, _: &Submit, cx| this.enter_sends(cx)),
            cx.subscribe_in(&caption, window, |this, _, _: &Cancel, window, cx| {
                this.back(window, cx)
            }),
            cx.observe_window_activation(window, |_, window, cx| {
                if !window.is_window_active() {
                    crate::keys::window_left(cx)
                }
            }),
        ];
        let watched = client.your_share_may_show_new_windows();
        let mut card = Card {
            client,
            capture,
            step: Step::Where,
            query,
            caption,
            people,
            places: Vec::new(),
            shown: Vec::new(),
            selected: None,
            problem: None,
            watched,
            scope: cx.focus_handle(),
            theme,
            _subs: subs,
        };
        card.refresh(cx);
        window.focus(&card.focus_handle(cx), cx);
        card
    }

    /// The card on a capture taken back, as it was when it was sent.
    pub(crate) fn again(
        client: ClientHandle,
        draft: Draft,
        people: Vec<UserDto>,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut card = Card::new(client, draft.capture, people, theme, window, cx);
        card.caption.update(cx, |c, cx| c.set_text(draft.text, cx));
        card.step = Step::Caption {
            to: draft.place,
            picked: Picked::default(),
        };
        card.refresh(cx);
        window.focus(&card.focus_handle(cx), cx);
        card
    }

    /// The people you could write to are known.
    pub(crate) fn set_people(&mut self, people: Vec<UserDto>, cx: &mut Context<Self>) {
        self.people = people;
        self.refresh(cx);
    }

    /// The connection, or where you can write, may have changed. A place you picked and
    /// lost since is said, and picked again.
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        let read = self
            .client
            .workspaces()
            .and_then(|w| Ok((w, self.client.directs()?)));
        match read {
            Ok((workspaces, directs)) => {
                let people: Vec<_> = (self.people.iter())
                    .filter(|p| !self.client.is_blocked(p.id))
                    .cloned()
                    .collect();
                self.places = places::all(&workspaces, &directs, &people);
            }
            Err(e) => log::warn!("couldn't read where a capture can go: {e}"),
        }
        if let Step::Caption { to, picked } = &self.step {
            match to.now(&self.places) {
                Some(now) => {
                    self.step = Step::Caption {
                        to: now,
                        picked: *picked,
                    }
                }
                None => {
                    let lost = format!(
                        "You can't send to {} any more. Pick another place.",
                        to.in_full()
                    );
                    self.problem = Some(lost.into());
                    self.step = Step::Where;
                }
            }
        }
        self.watched = self.client.your_share_may_show_new_windows();
        self.list(cx);
    }

    fn query_changed(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.list(cx);
        if !self.typed(cx).is_empty() {
            self.selected = self.shown.first().cloned();
        }
    }

    fn typed(&self, cx: &App) -> String {
        self.query.read(cx).text().trim().to_owned()
    }

    fn list(&mut self, cx: &mut Context<Self>) {
        let query = self.typed(cx);
        self.shown = if !query.is_empty() {
            places::matching(&self.places, &query)
        } else if self.watched {
            Vec::new()
        } else {
            match self.client.last_written_in(places::RECENT * 4) {
                Ok(last) => places::recent(&self.places, &last),
                Err(e) => {
                    log::warn!("couldn't read where you last wrote: {e}");
                    Vec::new()
                }
            }
        };
        // The same place, wherever it stands now; none if it's gone.
        self.selected = (self.selected.take()).and_then(|place| place.now(&self.shown));
        cx.notify();
    }

    fn pick(&mut self, to: Place, enter: bool, window: &mut Window, cx: &mut Context<Self>) {
        let picked = Picked {
            at: Some(cx.background_executor().now()),
            enter_down: enter,
        };
        self.step = Step::Caption { to, picked };
        self.problem = None;
        window.focus(&self.focus_handle(cx), cx);
        cx.notify();
    }

    /// Esc, or Back: from the caption to the places, and from there nothing is sent.
    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.step {
            Step::Where => cx.emit(CardEvent::Discard),
            Step::Caption { .. } => {
                self.step = Step::Where;
                self.list(cx);
                window.focus(&self.focus_handle(cx), cx);
            }
        }
    }

    fn enter_sends(&mut self, cx: &mut Context<Self>) {
        let Step::Caption { picked, .. } = &self.step else {
            return;
        };
        let now = cx.background_executor().now();
        let settled = (picked.at).is_none_or(|at| now.saturating_duration_since(at) >= SETTLE);
        if settled && !picked.enter_down {
            self.send(cx);
        }
    }

    fn key_up(&mut self, ev: &KeyUpEvent) {
        if let Step::Caption { picked, .. } = &mut self.step
            && ev.keystroke.key == "enter"
        {
            picked.enter_down = false;
        }
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        // Somewhere it can go right now, not a moment ago.
        self.refresh(cx);
        let Step::Caption { to, .. } = &self.step else {
            return;
        };
        if self.stopped_by().is_some() {
            return;
        }
        cx.emit(CardEvent::Send(Draft {
            capture: self.capture.clone(),
            place: to.clone(),
            text: self.caption.read(cx).text().to_owned(),
        }));
    }

    /// Why it can't be sent now, whatever the place.
    fn stopped_by(&self) -> Option<SharedString> {
        let size = self.capture.file.bytes.len() as u64;
        if let Some(max) = self.client.upload_limit().filter(|max| size > *max) {
            let (size, max) = (format_size(size), format_size(max));
            return Some(
                format!(
                    "This picture is {size}, and this server takes up to {max}. Choose a \
                     smaller part."
                )
                .into(),
            );
        }
        (self.client.connection() != ConnectionState::Online)
            .then(|| "You're offline. The picture stays here until you're back.".into())
    }

    fn select(&mut self, by: isize, cx: &mut Context<Self>) {
        if !matches!(self.step, Step::Where) || self.shown.is_empty() {
            return;
        }
        let count = self.shown.len() as isize;
        let to = match self.selected_row() {
            Some(ix) => (ix as isize + by).rem_euclid(count),
            None if by > 0 => 0,
            None => count - 1,
        };
        self.selected = self.shown.get(to as usize).cloned();
        cx.notify();
    }

    /// What a click on the first place does.
    #[cfg(test)]
    pub(crate) fn click_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(place) = self.shown.first().cloned() {
            self.pick(place, false, window, cx);
        }
    }

    fn selected_row(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.shown.iter().position(|p| p.to == selected.to)
    }

    fn picture(&self) -> impl IntoElement + use<> {
        let c = self.theme.colors;
        let Capture { width, height, .. } = self.capture;
        let (w, h) = fit_within(width, height, PREVIEW.0, PREVIEW.1);
        div()
            .id("capture-picture")
            .role(Role::Image)
            .aria_label(format!("Your picture, {width} by {height} pixels"))
            .flex_none()
            .h(px(PREVIEW.1))
            .flex()
            .items_center()
            .justify_center()
            .child(
                img(self.capture.preview.clone())
                    .object_fit(ObjectFit::Fill)
                    .w(px(w))
                    .h(px(h))
                    .border_1()
                    .border_color(c.line),
            )
    }

    /// Something said on the card, out loud too.
    fn note(&self, id: &'static str, words: SharedString) -> AnyElement {
        let t = &self.theme;
        div()
            .id(id)
            .role(Role::Status)
            .aria_label(words.clone())
            .text_size(px(t.size.small))
            .text_color(t.colors.muted)
            .child(words)
            .into_any_element()
    }

    fn render_where(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let typed = !self.typed(cx).is_empty();
        let heading = if typed {
            "Places"
        } else {
            "Where you last wrote"
        };
        let empty = match (typed, self.watched) {
            (true, _) => "No channel or person matches",
            (false, true) => {
                "People watching your screen can see this, so the places you last wrote in \
                 aren't shown. Type to find one."
            }
            (false, false) => "Type to find a channel or a person",
        };
        let selected = self.selected_row();
        let rows =
            self.shown.iter().enumerate().map(|(ix, place)| {
                let to = place.clone();
                // By the place, not the row: a click begun on one never picks another.
                Row::new(place.id(), place.name())
                    .lead(icon(place.icon(), 16.0, c.muted))
                    .end(
                        div()
                            .flex_none()
                            .text_size(px(t.size.caption))
                            .text_color(c.muted)
                            .child(place.context()),
                    )
                    .selected(selected == Some(ix))
                    .build(&t)
                    // The field keeps the focus; ↑ and ↓ move the choice.
                    .tab_stop(false)
                    .role(Role::ListItem)
                    .aria_label(place.in_full())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.pick(to.clone(), false, window, cx)
                    }))
            });
        // What the arrows chose, said aloud: the focus stays in the field.
        let chosen = self.selected.as_ref().map(Place::in_full);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .child(
                div()
                    .px(Theme::space(3))
                    .py(Theme::space(2))
                    .rounded(px(t.radius.md))
                    .border_1()
                    .border_color(c.focus_ring)
                    .bg(c.bg)
                    .child(self.query.clone()),
            )
            .child(section_label(heading, &t))
            .child(
                div()
                    .id("capture-places")
                    .role(Role::List)
                    .aria_label(heading)
                    .flex_1()
                    .min_h_0()
                    .children(rows)
                    .when(self.shown.is_empty(), |d| {
                        d.child(self.note("capture-no-places", empty.into()))
                    })
                    .scrolls(&t),
            )
            .children(chosen.map(|chosen| {
                div()
                    .id("capture-place-chosen")
                    .role(Role::Status)
                    .aria_label(chosen)
                    .absolute()
                    .size(px(1.0))
            }))
            .into_any_element()
    }

    fn render_caption(
        &self,
        to: &Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let stopped = self.stopped_by();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(icon(to.icon(), 16.0, c.muted))
                    .child(div().flex_1().min_w_0().child(to.beside_icon()))
                    .child(
                        ghost_button("capture-change", "Change", &t)
                            .aria_label("Change where it goes")
                            .on_click(cx.listener(|this, _, window, cx| this.back(window, cx))),
                    ),
            )
            .child(form::field(
                "Caption (optional)",
                &self.caption,
                &t,
                window,
                cx,
            ))
            .when(self.watched, |d| {
                let seen = "People watching your screen can see this.";
                d.child(self.note("capture-watched", seen.into()))
            })
            .child(div().flex_1())
            .children(stopped.clone().map(|why| self.note("capture-stopped", why)))
            .child(
                primary_button(
                    "capture-send",
                    format!("Send to {}", to.in_full()),
                    stopped.is_none(),
                    &t,
                )
                .on_click(cx.listener(|this, _, _, cx| this.send(cx))),
            )
            .into_any_element()
    }
}

impl Render for Card {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let c = t.colors;
        let step = match &self.step {
            Step::Where => self.render_where(cx),
            Step::Caption { to, .. } => self.render_caption(&to.clone(), window, cx),
        };
        let card = form::trap_focus(div().id("capture-card"), &self.scope)
            .role(Role::Dialog)
            .aria_label("Send part of your screen")
            .size_full()
            .p(Theme::space(4))
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_label("Send part of your screen", &t))
                    .child(
                        secondary_button("capture-discard", "Discard", &t)
                            .aria_label("Discard the picture")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(CardEvent::Discard))),
                    ),
            )
            .child(self.picture())
            .children(
                self.problem
                    .clone()
                    .map(|why| problem(why, &t).text_size(px(t.size.small))),
            )
            .child(step);
        crate::keys::tells(div())
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.select(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrev, _, cx| this.select(-1, cx)))
            .capture_key_up(cx.listener(|this, ev, _, _| this.key_up(ev)))
            // Esc on a button; in a field it's the field's Cancel.
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.back(window, cx);
                }
            }))
            .size_full()
            .relative()
            .bg(c.panel)
            .text_color(c.text)
            .text_size(px(t.size.body))
            .font(crate::ui_font::ui_font())
            .child(card)
    }
}

/// The icon of the card's command and settings.
pub(crate) const ICON: Icon = Icon::Screen;
