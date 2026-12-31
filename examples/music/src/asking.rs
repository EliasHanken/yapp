//! Who is in a room, asked of the server no more often than it takes: 30 times a minute for the
//! whole bot. An answer is remembered for a moment, and nobody has more than a few asks a minute,
//! so that one person's many presses don't use up everybody's.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::time::Instant;
use yapp_bot::types::{ChannelId, ErrorCode, UserId};
use yapp_bot::{Client, Result};

/// How long somebody who was in the room counts as being there. Who wasn't may join and try again
/// at once.
const IN_LASTS: Duration = Duration::from_secs(10);
const OUT_LASTS: Duration = Duration::from_secs(3);
/// How often a minute the server is asked about one person.
const MOST_A_MINUTE: usize = 6;
const MINUTE: Duration = Duration::from_secs(60);

/// What came of asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whether {
    In,
    Out,
    /// Too many asked, this person or all together.
    Busy,
    /// The bot may not play there, or it's no voice room.
    NoRoom,
    /// The server had trouble.
    Trouble,
}

#[derive(Default)]
pub struct Asking(Mutex<HashMap<UserId, Person>>);

#[derive(Default)]
struct Person {
    /// When the server was asked about them, in the last minute.
    asked: Vec<Instant>,
    /// Whether they were in a room, and until when that counts.
    known: Vec<(ChannelId, bool, Instant)>,
}

impl Asking {
    pub async fn is_in(&self, client: &Client, room: ChannelId, who: UserId) -> Whether {
        if let Some(known) = self.known_or_begun(room, who) {
            return known;
        }
        let answer = client.who_is_in(room, &[who]).await;
        self.learned(room, who, answer)
    }

    /// What's known, or that nobody may ask now. If nothing, an ask begins and counts.
    fn known_or_begun(&self, room: ChannelId, who: UserId) -> Option<Whether> {
        let now = Instant::now();
        let mut people = self.people();
        people.retain(|_, person| {
            person.asked.retain(|at| now - *at < MINUTE);
            person.known.retain(|(_, _, until)| *until > now);
            !person.asked.is_empty()
        });
        let person = people.entry(who).or_default();
        if let Some((_, is_in, _)) = person.known.iter().find(|(of, ..)| *of == room) {
            return Some(if *is_in { Whether::In } else { Whether::Out });
        }
        if person.asked.len() >= MOST_A_MINUTE {
            return Some(Whether::Busy);
        }
        person.asked.push(now);
        None
    }

    fn learned(&self, room: ChannelId, who: UserId, answer: Result<Vec<UserId>>) -> Whether {
        let is_in = match answer {
            Ok(here) => here.contains(&who),
            Err(e) if e.is(ErrorCode::RateLimited) => return Whether::Busy,
            Err(e) if e.is(ErrorCode::NotFound) || e.is(ErrorCode::Forbidden) => {
                return Whether::NoRoom;
            }
            Err(e) => {
                tracing::info!("who is in the room: {e}");
                return Whether::Trouble;
            }
        };
        let lasts = if is_in { IN_LASTS } else { OUT_LASTS };
        if let Some(person) = self.people().get_mut(&who) {
            person.known.push((room, is_in, Instant::now() + lasts));
        }
        if is_in { Whether::In } else { Whether::Out }
    }

    fn people(&self) -> MutexGuard<'_, HashMap<UserId, Person>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
