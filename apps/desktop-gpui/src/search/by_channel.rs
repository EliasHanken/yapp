//! The messages a search found, channel by channel: under each channel's name what was said
//! there, the channel of the newest first, and over all of them how many there are, once the
//! server has answered. What it adds to what was found here settles, one channel after the
//! other; what was listed already doesn't move for it but to make room.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fmt::Debug;

use gpui::{
    AnimationExt as _, AnyElement, Div, ElementId, FontWeight, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Pixels, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use yapp_domain::{ChannelId, MessageId};

use super::{ChannelEntry, EntryKind, Hit, SearchOverlay, ServerSearch};
use crate::motion::SMALL;
use crate::theme::Theme;

#[cfg(test)]
mod tests;

/// How far each comes from.
const FROM: Pixels = px(10.0);
/// How far one channel is when the next begins, which is 20 ms or so later, and how far the
/// first is at most when the last does.
const NEXT: f32 = 0.12;
const LAST: f32 = 0.6;

/// Which message it is: where, and which there.
type Said = (ChannelId, Which);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Which {
    /// The same here and on the server.
    Sent(MessageId),
    /// Its row here: it has no id before it's sent.
    Waiting(i64),
}

impl Hit {
    pub(super) fn said(&self) -> Option<Said> {
        match self {
            Hit::Message { channel, which, .. } => Some((channel.id, *which)),
            _ => None,
        }
    }

    /// The channel it was said in.
    fn said_in(&self) -> Option<&ChannelEntry> {
        match self {
            Hit::Message { channel, .. } => Some(channel),
            _ => None,
        }
    }
}

/// Each channel's `messages` together, the newest first.
pub(super) fn sort(messages: &mut [Hit]) {
    messages.sort_by_key(|hit| match hit {
        Hit::Message { sent_at_ms, .. } => Some(Reverse(*sent_at_ms)),
        _ => None,
    });
    let mut channels = Vec::new();
    for channel in messages.iter().filter_map(Hit::said_in) {
        if !channels.contains(&channel.id) {
            channels.push(channel.id);
        }
    }
    messages.sort_by_key(|hit| {
        let channel = hit.said_in().map(|channel| channel.id);
        channels.iter().position(|id| Some(*id) == channel)
    });
}

/// The messages the server added, and the channels: each with its turn.
#[derive(Default)]
pub(super) struct Arrivals {
    messages: HashMap<Said, usize>,
    channels: HashMap<ChannelId, usize>,
    turns: usize,
}

impl Arrivals {
    /// Those in `now` that weren't among those `before`.
    pub(super) fn between(before: &[Hit], now: &[Hit]) -> Self {
        let said: HashSet<Said> = before.iter().filter_map(Hit::said).collect();
        let channels: HashSet<ChannelId> = said.iter().map(|(channel, ..)| *channel).collect();
        let mut came = Arrivals::default();
        let mut last = None;
        for new in now.iter().filter_map(Hit::said) {
            if said.contains(&new) {
                continue;
            }
            if last.replace(new.0) != Some(new.0) {
                came.turns += 1;
            }
            let turn = came.turns - 1;
            came.messages.insert(new, turn);
            if !channels.contains(&new.0) {
                came.channels.insert(new.0, turn);
            }
        }
        came
    }

    /// The turn of `hit`, if it came.
    pub(super) fn of(&self, hit: &Hit) -> Option<usize> {
        self.messages.get(&hit.said()?).copied()
    }
}

impl SearchOverlay {
    /// How many messages there are, and in how many channels: only once that's known.
    pub(super) fn headline(&self) -> Option<SharedString> {
        let ServerSearch::Done { more } = self.server else {
            return None;
        };
        let mut channels: Vec<&ChannelEntry> = Vec::new();
        let mut messages = 0;
        for channel in self.hits.iter().filter_map(Hit::said_in) {
            messages += 1;
            if channels.last().is_none_or(|last| last.id != channel.id) {
                channels.push(channel);
            }
        }
        let what = match (messages, more) {
            (0, _) => return None,
            (1, false) => "1 message".to_owned(),
            (1, true) => "The newest message".to_owned(),
            (_, false) => format!("{messages} messages"),
            (_, true) => format!("The newest {messages} messages"),
        };
        let is_channel = |one: &&ChannelEntry| matches!(one.kind, EntryKind::Channel(_));
        let places = match channels.iter().all(is_channel) {
            true => "channels",
            false => "places",
        };
        Some(match channels.len() {
            1 => what.into(),
            many => format!("{what} in {many} {places}").into(),
        })
    }

    /// The name of the channel over hit `ix`, if that's the first message from there, and how
    /// many there are if the server gave all.
    pub(super) fn channel_heading(&self, ix: usize) -> Option<AnyElement> {
        let t = self.theme;
        let c = t.colors;
        let channel = self.hits.get(ix)?.said_in()?;
        let is_its = |hit: &&Hit| hit.said_in().is_some_and(|other| other.id == channel.id);
        if ix > 0 && self.hits.get(ix - 1).as_ref().is_some_and(is_its) {
            return None;
        }
        let all = matches!(self.server, ServerSearch::Done { more: false });
        let count = all.then(|| self.hits[ix..].iter().take_while(is_its).count());
        let mut said = format!("{}, {}", channel.label, channel.context);
        match count {
            Some(1) => said.push_str(", 1 message"),
            Some(many) => said.push_str(&format!(", {many} messages")),
            None => {}
        }
        let small = |words: String| {
            div()
                .text_size(px(t.size.caption))
                .text_color(c.muted)
                .child(words)
        };
        let heading = div()
            .id(("found-in", ix))
            .debug_selector(|| format!("found-in-{ix}"))
            .role(Role::Heading)
            .aria_label(said)
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .px(Theme::space(2))
            .pt(Theme::space(2))
            .pb(Theme::space(1))
            .text_size(px(t.size.small))
            .child(
                // The community gives way first, the channel's name last.
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(
                        div()
                            .debug_selector(|| format!("found-in-{ix}-name"))
                            .flex_none()
                            .max_w_full()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(channel.label.clone()),
                    )
                    .child(
                        small(channel.context.clone())
                            .debug_selector(|| format!("found-in-{ix}-community"))
                            .min_w_0()
                            .truncate(),
                    ),
            )
            .children(count.map(|count| small(count.to_string()).flex_none()));
        let turn = self.arrivals.channels.get(&channel.id).copied();
        Some(self.comes(channel.id, heading, turn))
    }

    /// `row`, which settles in its `turn` if it came with the server's answer. It's known by
    /// `what` it shows, a channel or a message: it may move down, and has settled all the same.
    pub(super) fn comes(
        &self,
        what: impl Debug,
        row: Stateful<Div>,
        turn: Option<usize>,
    ) -> AnyElement {
        let Some(turn) = turn else {
            return row.into_any_element();
        };
        let others = self.arrivals.turns.saturating_sub(1).max(1);
        let waits = turn as f32 * NEXT.min(LAST / others as f32);
        let id = ElementId::Name(format!("search-comes-{}-{what:?}", self.generation).into());
        row.with_spring(id, SMALL.once(), move |row, at| match at.0 == 1.0 {
            true => row,
            false => {
                // They all end together.
                let at = ((at.0 - waits) / (1.0 - waits)).max(0.0);
                row.relative().top(FROM * (1.0 - at)).opacity(at.min(1.0))
            }
        })
        .into_any_element()
    }
}
