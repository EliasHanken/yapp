//! What you're about to open is asked for before you do (#837): when the pointer rests on a
//! channel or a person, the keys rest on a channel's row, or either is pressed.
//!
//! Only what opening it asks for as well, so the server learns nothing a click wouldn't tell
//! it, and only by asking: nothing is marked as read or seen. A list that passes under the
//! pointer asks for nothing. One question at a time for each thing, [`AT_ONCE`] at most, and
//! none that's still to come once you've moved on. What came [`JUST_NOW`], or is on its way,
//! isn't asked for again as it opens, unless something changed since.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{
    Context, InteractiveElement, KeyDownEvent, MouseButton, StatefulInteractiveElement, Task,
};
use yapp_client_core::{ClientError, ConnectionState};
use yapp_domain::{ChannelId, ChannelMedium, UserId};
use yapp_protocol::http::UserDto;
use yapp_protocol::panels::PanelDto;
use yapp_protocol::widgets::WidgetDto;

use crate::shell::Shell;

/// How long the pointer or the keys rest on something before it's asked for.
pub(crate) const RESTS: Duration = Duration::from_millis(120);
/// How many questions are under way at most, pictures included.
const AT_ONCE: usize = 2;
/// An answer older than this is asked for again as its channel opens.
const JUST_NOW: Duration = Duration::from_secs(5);
/// Resting on the same thing again asks again only after this.
const AGAIN: Duration = Duration::from_secs(30);
/// An answer that took this long: the connection has enough to do.
const SLOW: Duration = Duration::from_secs(1);
/// So nothing is asked for by resting on it for this long.
const LEAVE_IT: Duration = Duration::from_secs(60);

/// What may open.
#[derive(Clone, Debug)]
pub(crate) enum Place {
    Channel(ChannelId),
    Person(UserDto),
}

impl Place {
    fn is(&self, other: &Place) -> bool {
        match (self, other) {
            (Place::Channel(a), Place::Channel(b)) => a == b,
            (Place::Person(a), Place::Person(b)) => a.id == b.id,
            _ => false,
        }
    }
}

/// What of a channel is asked for, in this order: what moves the rest as it comes is first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Part {
    Panels,
    People,
    Widgets,
}

const PARTS: [Part; 3] = [Part::Panels, Part::People, Part::Widgets];

enum Answer {
    Panels(u64, Vec<PanelDto>),
    People(Vec<UserDto>),
    Widgets(Vec<WidgetDto>),
}

/// How a part of a channel is, for whoever opens it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ready {
    /// To be asked for.
    No,
    /// On its way.
    Coming,
    /// It just came.
    Here,
}

struct Asked {
    /// Which question it is: a later one about the same takes its place.
    number: u64,
    since: Instant,
    /// Something changed since: the answer may be from before.
    old: bool,
    /// Its channel opened, and counts on it.
    awaited: bool,
}

struct Came {
    at: Instant,
    /// It couldn't be had otherwise.
    good: bool,
}

/// See the [module's words](self).
#[derive(Default)]
pub(crate) struct Ahead {
    /// What the pointer or the keys are on, once they've rested there or pressed.
    at: Option<Place>,
    /// They're about to have rested on this.
    resting: Option<(Place, Task<()>)>,
    /// Tries again once there's room for a question.
    waits: Option<Task<()>>,
    /// The row that has the keys.
    keys: Option<ChannelId>,
    asked: HashMap<(ChannelId, Part), Asked>,
    /// How many questions there were.
    asks: u64,
    came: HashMap<(ChannelId, Part), Came>,
    /// Whom was rested on, when, until pressed.
    people: HashMap<UserId, Instant>,
    slow_until: Option<Instant>,
}

impl Ahead {
    /// How `part` of `channel` is for whoever opens it `now`.
    pub(crate) fn ready(&self, channel: ChannelId, part: Part, now: Instant) -> Ready {
        let key = (channel, part);
        if self.asked.get(&key).is_some_and(|asked| !asked.old) {
            return Ready::Coming;
        }
        let new = |came: &Came| came.good && now.duration_since(came.at) < JUST_NOW;
        match self.came.get(&key).is_some_and(new) {
            true => Ready::Here,
            false => Ready::No,
        }
    }

    /// Channels changed (`None`: any may have): what came is from before.
    pub(crate) fn changed(&mut self, which: Option<ChannelId>) {
        let is = |channel: &ChannelId| which.is_none_or(|which| which == *channel);
        self.came.retain(|(channel, _), _| !is(channel));
        let asked = self.asked.iter_mut().filter(|((c, _), _)| is(c));
        asked.for_each(|(_, asked)| asked.old = true);
    }

    fn awaits(&mut self, channel: ChannelId, part: Part) {
        if let Some(asked) = self.asked.get_mut(&(channel, part)) {
            asked.awaited = true;
        }
    }

    /// `user`'s profile was asked for by resting on them, and you've moved on without a press.
    pub(crate) fn moved_on_from(&self, user: UserId) -> bool {
        let on = matches!(&self.at, Some(Place::Person(at)) if at.id == user);
        self.people.contains_key(&user) && !on
    }

    /// `user` was pressed: what they need is wanted for sure.
    pub(crate) fn pressed(&mut self, user: UserId) {
        self.people.remove(&user);
    }

    /// Something opened, or it's all left: nothing more is asked for.
    pub(crate) fn stop(&mut self) {
        (self.at, self.resting, self.waits) = (None, None, None);
    }

    fn left(&mut self, place: &Place) {
        self.resting.take_if(|(at, _)| at.is(place));
        if self.at.take_if(|at| at.is(place)).is_some() {
            self.waits = None;
        }
    }
}

impl Shell {
    /// The pointer came over `place`, or left it.
    pub(crate) fn points_at(&mut self, place: Place, over: bool, cx: &mut Context<Self>) {
        match over {
            true => self.rests_on(place, cx),
            false => self.ahead.left(&place),
        }
    }

    /// Before each draw: the row with the keys, if one has them.
    pub(crate) fn keys_are_on(&mut self, row: Option<ChannelId>, cx: &mut Context<Self>) {
        let before = std::mem::replace(&mut self.ahead.keys, row);
        if before == row {
            return;
        }
        if let Some(before) = before {
            self.ahead.left(&Place::Channel(before));
        }
        if let Some(row) = row {
            self.rests_on(Place::Channel(row), cx);
        }
    }

    fn rests_on(&mut self, place: Place, cx: &mut Context<Self>) {
        self.ahead.stop();
        let on = place.clone();
        let rested = cx.background_executor().timer(RESTS);
        let rests = cx.spawn(async move |this, cx| {
            rested.await;
            let _ = this.update(cx, |this, cx| {
                this.ahead.resting = None;
                let now = cx.background_executor().now();
                if this.ahead.slow_until.is_none_or(|until| until <= now) {
                    this.ahead.at = Some(on);
                    this.ask_ahead(cx);
                }
            });
        });
        self.ahead.resting = Some((place, rests));
    }

    /// The pointer went down on `channel`'s row: it opens as it comes up.
    pub(crate) fn channel_ahead(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        self.ahead.stop();
        self.ahead.at = Some(Place::Channel(channel));
        self.ask_ahead(cx);
    }

    /// Ask for the next thing about what's rested on, if there's room.
    pub(crate) fn ask_ahead(&mut self, cx: &mut Context<Self>) {
        if self.fixture || self.client.connection() != ConnectionState::Online {
            return;
        }
        let now = cx.background_executor().now();
        let under_way = self.ahead.asked.len() + self.profiles_under_way();
        match self.ahead.at.clone() {
            None => {}
            Some(Place::Channel(channel)) => {
                let asked = &self.ahead.asked;
                if self.channel == Some(channel) || asked.keys().any(|(c, _)| *c == channel) {
                    return;
                }
                let Some(part) = self.next_part(channel, now) else {
                    return;
                };
                match under_way < AT_ONCE {
                    true => self.ask_part(channel, part, cx),
                    false => self.ask_ahead_later(cx),
                }
            }
            Some(Place::Person(user)) => {
                let people = &mut self.ahead.people;
                people.retain(|_, at| now.duration_since(*at) < AGAIN);
                if people.contains_key(&user.id) {
                    return;
                }
                // Their picture and banner may follow, both at once.
                if under_way > 0 {
                    return self.ask_ahead_later(cx);
                }
                if self.person_ahead(user.id, cx) {
                    self.ahead.people.insert(user.id, now);
                }
            }
        }
    }

    fn ask_ahead_later(&mut self, cx: &mut Context<Self>) {
        let a_moment = cx.background_executor().timer(RESTS);
        self.ahead.waits = Some(cx.spawn(async move |this, cx| {
            a_moment.await;
            let _ = this.update(cx, |this, cx| this.ask_ahead(cx));
        }));
    }

    fn next_part(&self, channel: ChannelId, now: Instant) -> Option<Part> {
        let text = (self.channel_summary(channel)).is_some_and(|c| c.medium == ChannelMedium::Text);
        let panels = text && self.client.server_has_panels();
        PARTS.into_iter().find(|part| {
            let came = self.ahead.came.get(&(channel, *part));
            came.is_none_or(|came| now.duration_since(came.at) >= AGAIN)
                && (*part != Part::Panels || panels)
        })
    }

    fn ask_part(&mut self, channel: ChannelId, part: Part, cx: &mut Context<Self>) {
        let since = cx.background_executor().now();
        self.ahead.asks += 1;
        let number = self.ahead.asks;
        let asked = Asked {
            number,
            since,
            old: false,
            awaited: false,
        };
        self.ahead.asked.insert((channel, part), asked);
        let client = self.client.clone();
        let panels_ask = match part {
            Part::Panels => self.next_panels_ask(),
            Part::People | Part::Widgets => 0,
        };
        let job = self.rt.spawn(async move {
            Ok::<_, ClientError>(match part {
                Part::Panels => Answer::Panels(panels_ask, client.panels(channel).await?),
                Part::People => Answer::People(client.channel_members(channel).await?),
                Part::Widgets => Answer::Widgets(client.widgets(channel).await?),
            })
        });
        cx.spawn(async move |this, cx| {
            let answer = (job.await).unwrap_or_else(|e| Err(ClientError::Network(e.to_string())));
            let _ = this.update(cx, |this, cx| {
                this.part_came((channel, part), number, answer, cx);
                this.ask_ahead(cx);
            });
        })
        .detach();
    }

    fn part_came(
        &mut self,
        (channel, part): (ChannelId, Part),
        number: u64,
        answer: Result<Answer, ClientError>,
        cx: &mut Context<Self>,
    ) {
        let at = cx.background_executor().now();
        let same = |asked: &Asked| asked.number == number;
        let asked = &mut self.ahead.asked;
        if !asked.get(&(channel, part)).is_some_and(same) {
            return;
        }
        let Some(asked) = asked.remove(&(channel, part)) else {
            return;
        };
        if at.duration_since(asked.since) >= SLOW {
            self.ahead.slow_until = Some(at + LEAVE_IT);
        }
        if !asked.old {
            let good = answer.is_ok();
            (self.ahead.came).retain(|_, came| at.duration_since(came.at) < AGAIN);
            (self.ahead.came).insert((channel, part), Came { at, good });
        }
        match answer {
            Ok(answer) if !asked.old => {
                match answer {
                    Answer::Panels(ask, panels) => self.list_answered(channel, ask, panels, cx),
                    Answer::People(people) => {
                        self.channel_members.came(channel, &people);
                        self.channel_people.insert(channel, people);
                    }
                    Answer::Widgets(widgets) => drop(self.channel_widgets.insert(channel, widgets)),
                }
                if self.channel == Some(channel) {
                    cx.notify();
                }
            }
            answer => {
                if let Err(e) = answer {
                    log::info!("asking ahead for a channel: {e}");
                }
                if asked.awaited && self.channel == Some(channel) {
                    self.load_part(channel, part, cx);
                }
            }
        }
    }

    fn load_part(&mut self, channel: ChannelId, part: Part, cx: &mut Context<Self>) {
        match part {
            Part::Panels => self.load_panels(channel, cx),
            Part::Widgets => self.load_channel_widgets(channel, cx),
            Part::People => {
                self.channel_members.may_be_old();
                self.load_channel_people(channel, cx);
                cx.notify();
            }
        }
    }

    /// `channel` opens: ask for what isn't here or on its way.
    pub(crate) fn load_what_isnt_ready(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        self.ahead.stop();
        let now = cx.background_executor().now();
        for part in PARTS {
            match (self.ahead.ready(channel, part, now), part) {
                (Ready::Here, _) => {}
                (Ready::Coming, _) => self.ahead.awaits(channel, part),
                // Once for the suggestions and for the details.
                (Ready::No, Part::People) if !self.fixture => {
                    self.ask_part(channel, part, cx);
                    self.ahead.awaits(channel, part);
                }
                (Ready::No, _) => self.load_part(channel, part, cx),
            }
        }
    }
}

/// `opener` opens `user`'s card: it's asked for as the pointer rests on it, or it's pressed.
pub(crate) fn opens_card<E>(opener: E, user: &UserDto, cx: &mut Context<Shell>) -> E
where
    E: InteractiveElement + StatefulInteractiveElement,
{
    let (rested, pressed, keyed) = (user.clone(), user.clone(), user.clone());
    opener
        .on_hover(cx.listener(move |this, over: &bool, _, cx| {
            this.points_at(Place::Person(rested.clone()), *over, cx)
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| this.card_ahead(&pressed, cx)),
        )
        // The card opens as the key comes up.
        .on_key_down(cx.listener(move |this, key: &KeyDownEvent, _, cx| {
            if matches!(key.keystroke.key.as_str(), "enter" | "space") && !key.is_held {
                this.card_ahead(&keyed, cx);
            }
        }))
}

#[cfg(test)]
mod tests;
