//! What's coming, as held in memory: the server's list, with what came since. A copy of it
//! is kept in the cache, so the Events page opens without a connection too.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use time::{Duration, OffsetDateTime};
use yapp_domain::{ChannelId, MessageId};
use yapp_protocol::channel_events::EventDto;

use crate::cache::event_with_mine;

/// The events of the channels you read that aren't over, as last heard.
#[derive(Default)]
pub(crate) struct Held(Mutex<List>);

#[derive(Default)]
struct List {
    entries: Vec<Entry>,
    /// How many changes came since the app started: a read of the server's list that began
    /// before one may not have it, so it's read again.
    changes: u64,
}

struct Entry {
    event: Arc<EventDto>,
    /// Its message's revision, as far as a frame said; 0 from the list, which doesn't.
    rev: u64,
}

/// When `event` is over: a while after the start of its last date.
pub fn ends_at(event: &EventDto) -> Option<OffsetDateTime> {
    let last = event.dates.iter().map(|d| d.starts_at).max()?;
    last.checked_add(Duration::minutes(i64::from(event.minutes)))
}

/// Whether `event` is over at `now`; one without a date can't be told of, so it is.
pub fn is_over(event: &EventDto, now: OffsetDateTime) -> bool {
    ends_at(event).is_none_or(|end| end <= now)
}

/// What a change to the list leaves to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Then {
    /// Nothing changed.
    Nothing,
    Show,
    /// What's yours of it isn't known, or may be old: read the list again.
    Read,
}

impl Held {
    fn lock(&self) -> MutexGuard<'_, List> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Those not over at `now`, the soonest first.
    pub(super) fn coming(&self, now: OffsetDateTime) -> Vec<Arc<EventDto>> {
        let list = self.lock();
        let entries = list.entries.iter().filter(|e| !is_over(&e.event, now));
        entries.map(|e| e.event.clone()).collect()
    }

    pub(super) fn of_message(&self, message: MessageId) -> Option<Arc<EventDto>> {
        let list = self.lock();
        let mut entries = list.entries.iter();
        entries
            .find(|e| e.event.message_id == message)
            .map(|e| e.event.clone())
    }

    /// How many changes came so far: note it before reading the server's list.
    pub(super) fn changes(&self) -> u64 {
        self.lock().changes
    }

    /// Hold `events`, the server's list, read after `changes` changes here. `None` (and
    /// what was held stays) if one came since the read began: read again. Else what was
    /// held.
    pub(super) fn replace(
        &self,
        changes: u64,
        events: Vec<EventDto>,
    ) -> Option<Vec<Arc<EventDto>>> {
        let mut list = self.lock();
        if list.changes != changes {
            return None;
        }
        let before = std::mem::take(&mut list.entries);
        list.entries = (events.into_iter())
            .map(|event| Entry {
                rev: (before.iter())
                    .find(|e| e.event.id == event.id)
                    .map_or(0, |e| e.rev),
                event: Arc::new(event),
            })
            .collect();
        list.sort();
        Some(before.into_iter().map(|e| e.event).collect())
    }

    /// `event` as it is from its message's `rev` on.
    pub(super) fn take(&self, event: &EventDto, rev: u64, now: OffsetDateTime) -> Then {
        let mut list = self.lock();
        let at = (list.entries.iter()).position(|e| e.event.id == event.id);
        let Some(at) = at else {
            if is_over(event, now) {
                return Then::Nothing;
            }
            list.changes += 1;
            list.entries.push(Entry {
                event: Arc::new(event.clone()),
                rev,
            });
            list.sort();
            return match event.mine {
                Some(_) => Then::Show,
                None => Then::Read,
            };
        };
        let entry = &mut list.entries[at];
        if rev < entry.rev || (rev == entry.rev && event.mine.is_none()) {
            return Then::Nothing;
        }
        // A change to the event itself may have moved what's yours of it.
        let stale = event.mine.is_none() && event.version > entry.event.version;
        let mut now = event_with_mine(event, Some(&entry.event));
        if stale && let Some(mine) = now.mine.as_mut() {
            // It may be in another by now: nobody is led into the one before.
            mine.voice_channel = None;
        }
        entry.event = Arc::new(now);
        entry.rev = rev;
        list.changes += 1;
        list.sort();
        match stale {
            true => Then::Read,
            false => Then::Show,
        }
    }

    /// Your own answer came back: `event` as of its message's `rev`. If someone else's came
    /// first and is newer, only what's yours is taken from it.
    pub(super) fn answered(&self, event: &EventDto, rev: u64, now: OffsetDateTime) -> Then {
        let mut list = self.lock();
        let newer = (list.entries.iter_mut()).find(|e| e.event.id == event.id && rev < e.rev);
        let Some(entry) = newer else {
            drop(list);
            return self.take(event, rev, now);
        };
        // An answer to how it was before it changed may not hold any more.
        if event.version != entry.event.version {
            return Then::Read;
        }
        entry.event = Arc::new(event_with_mine(&entry.event.shared(), Some(event)));
        list.changes += 1;
        Then::Show
    }

    /// Only the events that `stays` says so of stay. Those that went.
    fn keep(&self, stays: impl Fn(&EventDto) -> bool) -> Vec<Arc<EventDto>> {
        let mut list = self.lock();
        let gone: Vec<Entry> = (list.entries)
            .extract_if(.., |e| !stays(&e.event))
            .collect();
        list.changes += u64::from(!gone.is_empty());
        gone.into_iter().map(|e| e.event).collect()
    }

    /// `message` was deleted, and its event with it.
    pub(super) fn message_gone(&self, message: MessageId) -> Vec<Arc<EventDto>> {
        self.keep(|e| e.message_id != message)
    }

    /// Only the events in channels `readable` says you read stay.
    pub(super) fn only_in(&self, readable: impl Fn(ChannelId) -> bool) -> Vec<Arc<EventDto>> {
        self.keep(|e| readable(e.channel_id))
    }

    /// Your reminder of the event of `message` is put away, before the server says so.
    pub(super) fn reminder_put_away(&self, message: MessageId) {
        let mut list = self.lock();
        let found = (list.entries.iter_mut()).find(|e| e.event.message_id == message);
        if let Some(entry) = found {
            let mut event = EventDto::clone(&entry.event);
            if let Some(mine) = event.mine.as_mut() {
                mine.reminder = None;
            }
            entry.event = Arc::new(event);
            list.changes += 1;
        }
    }

    /// Take back everything held (the server has no events any more); what was held.
    pub(super) fn forget(&self) -> Vec<Arc<EventDto>> {
        let mut list = self.lock();
        list.changes += 1;
        let before = std::mem::take(&mut list.entries);
        before.into_iter().map(|e| e.event).collect()
    }

    /// To keep in the cache.
    pub(super) fn all(&self) -> Vec<Arc<EventDto>> {
        self.lock()
            .entries
            .iter()
            .map(|e| e.event.clone())
            .collect()
    }
}

impl List {
    fn sort(&mut self) {
        self.entries.sort_by_key(|e| {
            let starts = e.event.dates.iter().map(|d| d.starts_at).min();
            (starts, e.event.message_id)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{an_event, at};
    use super::*;
    use yapp_protocol::channel_events::MyEventDto;

    fn going(event: &EventDto, count: u32) -> EventDto {
        let mut event = event.shared();
        event.dates[0].going_count = count;
        event
    }

    #[test]
    fn the_soonest_comes_first_and_what_is_over_is_gone() {
        let held = Held::default();
        let (late, soon) = (an_event("late", 9), an_event("soon", 1));
        held.replace(0, vec![late, soon]);
        let names = |now| -> Vec<String> {
            let coming = held.coming(now);
            coming.iter().map(|e| e.name.clone()).collect()
        };
        assert_eq!(names(at(0)), ["soon", "late"]);
        assert_eq!(names(at(1) + Duration::minutes(59)), ["soon", "late"]);
        assert_eq!(names(at(1) + Duration::minutes(60)), ["late"]);
    }

    #[test]
    fn whats_yours_is_kept_until_the_event_itself_changed() {
        let held = Held::default();
        let mut event = an_event("games", 5);
        let mine = MyEventDto {
            interested: true,
            ..MyEventDto::default()
        };
        event.mine = Some(mine.clone());
        held.replace(0, vec![event.clone()]);
        assert_eq!(held.take(&going(&event, 2), 4, at(0)), Then::Show);
        let now = held.of_message(event.message_id).unwrap();
        assert_eq!(
            (now.dates[0].going_count, now.mine.clone()),
            (2, Some(mine))
        );
        // An older one that comes late changes nothing.
        assert_eq!(held.take(&going(&event, 1), 3, at(0)), Then::Nothing);
        let mut moved = event.shared();
        moved.version += 1;
        assert_eq!(held.take(&moved, 5, at(0)), Then::Read);
    }

    /// It was moved to another voice channel, or only got a new name: this device can't tell.
    #[test]
    fn nobody_is_led_into_the_voice_channel_it_was_in_before_it_changed() {
        let held = Held::default();
        let mut event = an_event("games", 5);
        event.in_voice = true;
        event.mine = Some(MyEventDto {
            interested: true,
            voice_channel: Some(ChannelId::new()),
            ..MyEventDto::default()
        });
        held.replace(0, vec![event.clone()]);
        let mine = || held.of_message(event.message_id).unwrap().mine.clone();
        held.take(&going(&event, 2), 4, at(0));
        assert_eq!(mine(), event.mine, "an answer moves nothing");
        let mut moved = event.shared();
        moved.version += 1;
        assert_eq!(held.take(&moved, 5, at(0)), Then::Read);
        let mine = mine().unwrap();
        assert_eq!((mine.interested, mine.voice_channel), (true, None));
    }

    /// Bo's answer came while yours was on its way back.
    #[test]
    fn your_answer_survives_a_newer_one_of_someone_else() {
        let held = Held::default();
        let event = an_event("games", 5);
        held.replace(0, vec![event.clone()]);
        held.take(&going(&event, 2), 8, at(0));
        let mut answer = going(&event, 1);
        answer.mine = Some(MyEventDto {
            interested: true,
            ..MyEventDto::default()
        });
        assert_eq!(held.take(&answer, 7, at(0)), Then::Nothing, "an old copy");
        assert_eq!(held.answered(&answer, 7, at(0)), Then::Show);
        let now = held.of_message(event.message_id).unwrap();
        assert_eq!((now.dates[0].going_count, &now.mine), (2, &answer.mine));
        // It moved meanwhile: a yes to the old time is none to the new.
        let mut moved = going(&event, 0);
        moved.version += 1;
        held.take(&moved, 9, at(0));
        assert_eq!(held.answered(&answer, 7, at(0)), Then::Read);
    }

    #[test]
    fn one_that_is_new_here_is_read_for_whats_yours_unless_its_over() {
        let held = Held::default();
        let event = an_event("games", 5).shared();
        assert_eq!(held.take(&event, 1, at(9)), Then::Nothing);
        assert_eq!(held.take(&event, 1, at(0)), Then::Read);
        assert_eq!(held.coming(at(0)).len(), 1);
    }

    #[test]
    fn a_read_from_before_a_change_doesnt_undo_it() {
        let held = Held::default();
        let event = an_event("games", 5);
        let began = held.changes();
        held.take(&event, 1, at(0));
        assert_eq!(held.replace(began, Vec::new()), None);
        assert_eq!(held.coming(at(0)).len(), 1);
        let began = held.changes();
        assert!(held.replace(began, Vec::new()).is_some());
        assert!(held.coming(at(0)).is_empty());
    }

    #[test]
    fn one_whose_message_or_channel_is_gone_goes() {
        let held = Held::default();
        let (a, b) = (an_event("a", 1), an_event("b", 2));
        held.replace(0, vec![a.clone(), b.clone()]);
        let gone = |events: Vec<Arc<EventDto>>| -> Vec<MessageId> {
            events.iter().map(|e| e.message_id).collect()
        };
        assert_eq!(gone(held.message_gone(a.message_id)), [a.message_id]);
        assert_eq!(gone(held.message_gone(a.message_id)), [], "once");
        let left = held.only_in(|channel| channel != b.channel_id);
        assert_eq!(gone(left), [b.message_id]);
        assert!(held.coming(at(0)).is_empty());
    }
}
