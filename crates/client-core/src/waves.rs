//! Waves between friends (`waves.v1`): a silent hello that's answered with one press. Who
//! waves at you and whom you waved at are kept in memory only: a wave is for now. The
//! server passes none on to someone who set Do Not Disturb, and never says so.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use yapp_domain::UserId;
use yapp_protocol::friends::WAVE_WAITS_MINUTES;
use yapp_protocol::http::RateLimitKind;

use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::error::{ClientError, Result};

/// How long a wave waits for its answer, either way, as on the server: a wave back after
/// that would begin another there.
const WAITS_FOR: Duration = Duration::from_secs(WAVE_WAITS_MINUTES as u64 * 60);

/// Where you two stand with waves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wave {
    /// Neither waved lately.
    None,
    /// You did, and it rests until they answer.
    Yours,
    /// They wave at you: answer with yours.
    Theirs,
}

#[derive(Default)]
pub(crate) struct Waves {
    server: AtomicBool,
    known: Mutex<Known>,
}

#[derive(Default)]
struct Known {
    yours: HashMap<UserId, Instant>,
    theirs: HashMap<UserId, Instant>,
}

impl Known {
    fn with(&self, user: UserId, now: Instant) -> Wave {
        let waits = |of: &HashMap<UserId, Instant>| {
            (of.get(&user)).is_some_and(|at| now.saturating_duration_since(*at) < WAITS_FOR)
        };
        match (waits(&self.theirs), waits(&self.yours)) {
            (true, _) => Wave::Theirs,
            (false, true) => Wave::Yours,
            (false, false) => Wave::None,
        }
    }

    /// They waved. Whether that answers a wave of yours: then nobody owes one.
    fn came(&mut self, from: UserId, now: Instant) -> bool {
        let answers = self.with(from, now) == Wave::Yours;
        self.yours.remove(&from);
        if !answers {
            self.theirs.insert(from, now);
        }
        answers
    }

    /// You waved. An answer to theirs doesn't rest: that hello is done.
    fn went(&mut self, to: UserId, now: Instant) {
        if self.theirs.remove(&to).is_none() {
            self.yours.insert(to, now);
        }
    }
}

impl Waves {
    fn lock(&self) -> MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The server said whether it passes waves on, on connecting.
    pub(crate) fn connected(&self, server: bool) {
        self.server.store(server, Ordering::Relaxed);
    }
}

/// `from` waved at you.
pub(crate) fn came(sh: &Shared, from: UserId) {
    let answers = sh.waves.lock().came(from, Instant::now());
    let _ = sh.events.send(ClientEvent::Waved { from, answers });
}

impl ClientHandle {
    /// Whether the server passes waves on: offer them only then.
    pub fn server_has_waves(&self) -> bool {
        self.shared.waves.server.load(Ordering::Relaxed)
    }

    /// Where you and `user` stand with waves.
    pub fn wave_with(&self, user: UserId) -> Wave {
        self.shared.waves.lock().with(user, Instant::now())
    }

    /// Wave at the friend `user`, or answer theirs.
    pub async fn wave(&self, user: UserId) -> Result<()> {
        if !self.server_has_waves() {
            return Err(ClientError::ServerOutdated);
        }
        let path = format!("/v1/friends/{user}/wave");
        let sent = (self.shared.api)
            .send_json(reqwest::Method::POST, &path, &serde_json::json!({}))
            .await;
        match sent.map_err(ClientError::from) {
            // By the wave's own limit, another device of yours waved already: it rests
            // here too. Any other limit means nothing was sent.
            Ok(_)
            | Err(ClientError::RateLimited {
                limit: Some(RateLimitKind::Waves),
                ..
            }) => {
                self.shared.waves.lock().went(user, Instant::now());
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// As if `from` had waved, for tests of what's drawn.
    #[doc(hidden)]
    pub fn pretend_wave(&self, from: UserId) {
        self.shared.waves.connected(true);
        came(&self.shared, from);
    }

    /// As if the server passed waves on, for tests of what's drawn.
    #[doc(hidden)]
    pub fn pretend_waves(&self) {
        self.shared.waves.connected(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wave_is_answered_once_and_then_its_over() {
        let (mira, start) = (UserId::new(), Instant::now());
        let mut known = Known::default();
        assert!(!known.came(mira, start), "she began");
        assert_eq!(known.with(mira, start), Wave::Theirs);
        known.went(mira, start);
        assert_eq!(known.with(mira, start), Wave::None, "nobody owes one");

        known.went(mira, start);
        assert_eq!(known.with(mira, start), Wave::Yours);
        assert!(known.came(mira, start), "she answers");
        assert_eq!(known.with(mira, start), Wave::None);
    }

    #[test]
    fn a_wave_goes_by_itself() {
        let (mira, start) = (UserId::new(), Instant::now());
        let mut known = Known::default();
        known.went(mira, start);
        assert_eq!(known.with(mira, start + WAITS_FOR), Wave::None);
        known.came(mira, start + WAITS_FOR);
        assert_eq!(known.with(mira, start + WAITS_FOR * 2), Wave::None);
    }
}
