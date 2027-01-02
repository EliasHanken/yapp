//! What bots said only to one person, held for a few minutes for an app that was offline when
//! it came (`answer.kept.v1`, [`super::interactions::outcome`]). In memory alone: never in the
//! database or a log, and gone with the server.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use yapp_domain::{InteractionId, UserId};
use yapp_protocol::http::MessageDto;

/// How long an answer is held. Shorter than the ten minutes for which the database knows a use
/// after its time ([`super::queue::expire_interactions`]): without that nobody is told.
pub const KEPT_FOR: Duration = Duration::from_secs(5 * 60);
/// Answers held for one person; the oldest go first. As many as an app shows of a channel.
pub const MOST_A_PERSON: usize = 20;
/// Answers held for everyone together; the oldest go first. With 16 KB in the longest message
/// that's 32 MB at worst.
pub const MOST: usize = 2_000;

#[derive(Default)]
pub struct KeptAnswers(Mutex<Inner>);

#[derive(Default)]
struct Inner {
    /// The oldest first.
    kept: VecDeque<Kept>,
    /// Uses whose answer is being taken right now, and by how many requests.
    under_way: HashMap<InteractionId, u32>,
}

struct Kept {
    id: InteractionId,
    to: UserId,
    message: Box<MessageDto>,
    since: Instant,
}

/// What's known here of a use that the database calls answered.
#[derive(PartialEq, Eq)]
pub enum Held {
    Words(Box<MessageDto>),
    /// Its answer is being posted or sent: it may still fail, or have words in a moment.
    UnderWay,
    Nothing,
}

impl KeptAnswers {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hold `message`, the answer to use `id`, for `to` alone.
    pub fn keep(&self, id: InteractionId, to: UserId, message: MessageDto, now: Instant) {
        let mut inner = self.lock();
        inner.drop_old(now);
        if inner.kept.iter().filter(|k| k.to == to).count() >= MOST_A_PERSON {
            let oldest = inner.kept.iter().position(|k| k.to == to);
            oldest.and_then(|at| inner.kept.remove(at));
        } else if inner.kept.len() >= MOST {
            inner.kept.pop_front();
        }
        inner.kept.push_back(Kept {
            id,
            to,
            message: Box::new(message),
            since: now,
        });
    }

    /// What's held of use `id`, which was `to`'s.
    pub fn held(&self, id: InteractionId, to: UserId, now: Instant) -> Held {
        let mut inner = self.lock();
        inner.drop_old(now);
        if let Some(kept) = inner.kept.iter().find(|k| k.id == id && k.to == to) {
            return Held::Words(kept.message.clone());
        }
        match inner.under_way.contains_key(&id) {
            true => Held::UnderWay,
            false => Held::Nothing,
        }
    }

    /// The answer to `id` is being taken, until what this returns is dropped. Say so before the
    /// database calls it answered: whoever asks in between would be told that it had no words.
    pub fn taking(self: &Arc<Self>, id: InteractionId) -> Taking {
        *self.lock().under_way.entry(id).or_default() += 1;
        Taking {
            kept: self.clone(),
            id,
        }
    }

    /// Drop what was held long enough. For when nobody comes and nothing is added.
    pub fn sweep(&self, now: Instant) {
        self.lock().drop_old(now);
    }
}

impl Inner {
    fn drop_old(&mut self, now: Instant) {
        let old = |k: &Kept| now.saturating_duration_since(k.since) >= KEPT_FOR;
        while self.kept.front().is_some_and(old) {
            self.kept.pop_front();
        }
    }
}

/// See [`KeptAnswers::taking`].
pub struct Taking {
    kept: Arc<KeptAnswers>,
    id: InteractionId,
}

impl Drop for Taking {
    fn drop(&mut self) {
        let mut inner = self.kept.lock();
        if let Some(requests) = inner.under_way.get_mut(&self.id) {
            *requests -= 1;
            if *requests == 0 {
                inner.under_way.remove(&self.id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::OffsetDateTime;
    use yapp_domain::{ChannelId, ClientMessageId, MessageId};
    use yapp_protocol::http::UserDto;

    fn message(body: &str) -> MessageDto {
        let bot = UserDto {
            id: UserId::new(),
            username: "poll-bot".into(),
            display_name: "Poll".into(),
            avatar: None,
            bot: true,
        };
        MessageDto {
            forum_post: None,
            forwarded: None,
            id: MessageId::new(),
            channel_id: ChannelId::new(),
            seq: None,
            author: bot,
            client_message_id: ClientMessageId::new(),
            body: body.into(),
            created_at: OffsetDateTime::UNIX_EPOCH,
            edited_at: None,
            deleted: false,
            rev: 0,
            attachments: Vec::new(),
            reply_to: None,
            reactions: None,
            gif: None,
            call: None,
            thread_root: None,
            thread_seq: None,
            thread: None,
            components: Vec::new(),
            poll: None,
            event: None,
            play: None,
            ask: None,
            silent: false,
            link_cards: None,
        }
    }

    fn words(held: Held) -> Option<String> {
        match held {
            Held::Words(m) => Some(m.body),
            _ => None,
        }
    }

    #[test]
    fn an_answer_is_held_for_its_person_and_goes_by_itself() {
        let kept = KeptAnswers::default();
        let (id, bob, now) = (InteractionId::new(), UserId::new(), Instant::now());
        kept.keep(id, bob, message("hi"), now);
        assert_eq!(words(kept.held(id, bob, now)).as_deref(), Some("hi"));
        assert!(kept.held(id, UserId::new(), now) == Held::Nothing);
        let almost = now + KEPT_FOR - Duration::from_secs(1);
        assert!(words(kept.held(id, bob, almost)).is_some());
        assert!(kept.held(id, bob, now + KEPT_FOR) == Held::Nothing);
        assert!(kept.lock().kept.is_empty(), "not only hidden");

        kept.keep(id, bob, message("hi"), now);
        kept.sweep(now + KEPT_FOR);
        assert!(kept.lock().kept.is_empty(), "though nobody came");
    }

    #[test]
    fn one_person_has_so_many_and_takes_nobody_elses_room() {
        let kept = KeptAnswers::default();
        let (bob, carol, now) = (UserId::new(), UserId::new(), Instant::now());
        let carols = InteractionId::new();
        kept.keep(carols, carol, message("carol's"), now);
        let ids: Vec<_> = (0..MOST_A_PERSON + 2)
            .map(|_| {
                let id = InteractionId::new();
                kept.keep(id, bob, message("bob's"), now);
                id
            })
            .collect();
        assert_eq!(kept.lock().kept.len(), MOST_A_PERSON + 1);
        let has = |id| words(kept.held(id, bob, now)).is_some();
        assert!(!has(ids[0]) && !has(ids[1]), "the oldest went");
        assert!(has(ids[2]) && has(ids[MOST_A_PERSON + 1]));
        assert!(words(kept.held(carols, carol, now)).is_some());
    }

    #[test]
    fn everyone_together_has_so_many() {
        let kept = KeptAnswers::default();
        let now = Instant::now();
        let first = (InteractionId::new(), UserId::new());
        kept.keep(first.0, first.1, message("first"), now);
        for _ in 0..MOST {
            kept.keep(InteractionId::new(), UserId::new(), message("x"), now);
        }
        assert_eq!(kept.lock().kept.len(), MOST);
        assert!(kept.held(first.0, first.1, now) == Held::Nothing);
    }

    /// The bot may send its answer twice at once: the one that's refused ends first.
    #[test]
    fn an_answer_being_taken_isnt_one_without_words() {
        let kept = Arc::new(KeptAnswers::default());
        let (id, bob, now) = (InteractionId::new(), UserId::new(), Instant::now());
        let (taken, refused) = (kept.taking(id), kept.taking(id));
        assert!(kept.held(id, bob, now) == Held::UnderWay);
        drop(refused);
        assert!(kept.held(id, bob, now) == Held::UnderWay);
        kept.keep(id, bob, message("hi"), now);
        assert!(words(kept.held(id, bob, now)).is_some());
        drop(taken);
        assert!(kept.lock().under_way.is_empty());
    }
}
