//! Votes on their way (#161): shown at once, before the server answers. Kept in memory
//! beside the cache, never in it, so a refused vote rolls back by forgetting it: what
//! the cache holds is always the server's word.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use yapp_domain::{MessageId, PollOptionId};
use yapp_protocol::polls::PollDto;

/// `held` as shown while your picks are on their way to be `picks`: the counts move from
/// your held picks to these, and they're yours.
pub fn shown(held: &PollDto, picks: Option<&[PollOptionId]>) -> PollDto {
    let Some(picks) = picks else {
        return held.clone();
    };
    let before = held.mine.as_deref().unwrap_or_default();
    let options = held
        .options
        .iter()
        .map(|o| {
            let was = u32::from(before.contains(&o.id));
            let now = u32::from(picks.contains(&o.id));
            let mut o = o.clone();
            o.votes = (o.votes.saturating_sub(was)).saturating_add(now);
            o
        })
        .collect();
    let voted = |p: &[PollOptionId]| u32::from(!p.is_empty());
    PollDto {
        options,
        voters: held
            .voters
            .saturating_sub(voted(before))
            .saturating_add(voted(picks)),
        mine: Some(picks.to_vec()),
        ..held.clone()
    }
}

/// Which of several quick votes on one poll an answer belongs to: only the newest may
/// clear what's shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ticket(u64);

#[derive(Default)]
struct Inner {
    next: u64,
    by_message: HashMap<MessageId, (Ticket, Vec<PollOptionId>)>,
}

/// Your votes on their way, by poll.
#[derive(Default)]
pub(crate) struct Pending(Mutex<Inner>);

impl Pending {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Your picks in `message`'s poll are on their way to be `picks`.
    pub(crate) fn start(&self, message: MessageId, picks: Vec<PollOptionId>) -> Ticket {
        let mut inner = self.lock();
        inner.next += 1;
        let ticket = Ticket(inner.next);
        inner.by_message.insert(message, (ticket, picks));
        ticket
    }

    /// The vote `ticket` was answered (or refused): stop showing it, unless a newer one
    /// is on its way. Returns whether what's shown changed.
    pub(crate) fn finish(&self, message: MessageId, ticket: Ticket) -> bool {
        let mut inner = self.lock();
        match inner.by_message.get(&message) {
            Some((newest, _)) if *newest == ticket => {
                inner.by_message.remove(&message);
                true
            }
            _ => false,
        }
    }

    /// The picks on their way in `message`'s poll, if any.
    pub(crate) fn picks(&self, message: MessageId) -> Option<Vec<PollOptionId>> {
        self.lock().by_message.get(&message).map(|(_, p)| p.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::PollChoice;
    use yapp_protocol::polls::PollOptionDto;

    fn poll(votes: [u32; 3], mine: Vec<PollOptionId>, ids: &[PollOptionId; 3]) -> PollDto {
        PollDto {
            options: ids
                .iter()
                .zip(votes)
                .map(|(id, votes)| PollOptionDto {
                    id: *id,
                    text: "o".into(),
                    votes,
                })
                .collect(),
            choice: PollChoice::One,
            ends_at: None,
            closed: false,
            voters: votes.iter().sum(),
            mine: Some(mine),
        }
    }

    fn counts(p: &PollDto) -> Vec<u32> {
        p.options.iter().map(|o| o.votes).collect()
    }

    #[test]
    fn a_vote_on_its_way_moves_your_count_at_once() {
        let ids = [
            PollOptionId::new(),
            PollOptionId::new(),
            PollOptionId::new(),
        ];
        let held = poll([2, 1, 0], vec![ids[0]], &ids);
        let moving = shown(&held, Some(&[ids[2]]));
        assert_eq!(counts(&moving), [1, 1, 1]);
        assert_eq!(
            (moving.voters, moving.mine.clone()),
            (3, Some(vec![ids[2]]))
        );
        let taken_back = shown(&held, Some(&[]));
        assert_eq!((counts(&taken_back), taken_back.voters), (vec![1, 1, 0], 2));
        assert_eq!(shown(&held, None), held, "nothing on its way: as held");
    }

    #[test]
    fn only_the_newest_answer_clears_what_is_shown() {
        let pending = Pending::default();
        let (m, a, b) = (MessageId::new(), PollOptionId::new(), PollOptionId::new());
        let first = pending.start(m, vec![a]);
        let second = pending.start(m, vec![b]);
        assert!(
            !pending.finish(m, first),
            "an older answer leaves the newer vote shown"
        );
        assert_eq!(pending.picks(m), Some(vec![b]));
        assert!(pending.finish(m, second));
        assert_eq!(pending.picks(m), None, "back to what the server said");
    }
}
