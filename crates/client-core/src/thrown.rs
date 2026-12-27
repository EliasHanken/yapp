//! Reactions thrown at a spot in your call (`voice.react.v1`, [`yapp_protocol::thrown`]). The
//! server says who threw what, you included; this passes on those of the call this device is
//! in, and keeps none.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use yapp_protocol::thrown::{EVERY, MOST, ReactionThrownDto, ThrowReactionRequest, ThrownAt};

use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::error::ClientError;

#[derive(Default)]
pub(crate) struct Thrown {
    /// Whether the server passes them on.
    server: AtomicBool,
    /// When you threw your last ones, oldest first.
    yours: Mutex<VecDeque<Instant>>,
}

impl Thrown {
    pub(crate) fn connected(&self, has: bool) {
        self.server.store(has, Ordering::Relaxed);
    }

    /// Whether you may throw one more at `now`, which counts then.
    fn one_more(&self, now: Instant) -> bool {
        let mut yours = self.yours.lock().unwrap_or_else(PoisonError::into_inner);
        while (yours.front()).is_some_and(|at| now.saturating_duration_since(*at) >= EVERY) {
            yours.pop_front();
        }
        let may = yours.len() < MOST;
        if may {
            yours.push_back(now);
        }
        may
    }
}

/// Someone threw one: say so if that's in your call.
pub(crate) fn came(sh: &Shared, thrown: ReactionThrownDto) {
    // At something this app doesn't know there is nowhere to show it.
    if sh.voice.here() == Some(thrown.channel_id) && thrown.at != ThrownAt::Unknown {
        let _ = sh.events.send(ClientEvent::ReactionThrown(thrown));
    }
}

impl ClientHandle {
    /// Whether reactions can be thrown in a call: offer it only then.
    pub fn server_has_thrown_reactions(&self) -> bool {
        self.shared.thrown.server.load(Ordering::Relaxed)
    }

    /// Pretend the last connection said whether they can, as `ready` would.
    #[cfg(feature = "testing")]
    pub fn pretend_server_has_thrown_reactions(&self, has: bool) {
        self.shared.thrown.connected(has);
    }

    /// Throw a reaction in the call this device is in. It comes back as anyone's does
    /// ([`ClientEvent::ReactionThrown`]). Says whether it was thrown: a sixth within a second
    /// isn't, and nobody is asked.
    pub async fn throw_reaction(&self, req: ThrowReactionRequest) -> Result<bool, ClientError> {
        if !self.shared.thrown.one_more(Instant::now()) {
            return Ok(false);
        }
        match self
            .shared
            .api
            .throw_reaction(&req)
            .await
            .map_err(ClientError::from)
        {
            Ok(()) => Ok(true),
            // Some of them took longer on their way than others.
            Err(ClientError::RateLimited { .. }) => Ok(false),
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn five_a_second_and_the_sixth_waits_until_the_first_is_a_second_ago() {
        let (thrown, start) = (Thrown::default(), Instant::now());
        let one_more = |ms: u64| thrown.one_more(start + Duration::from_millis(ms));
        assert_eq!([0, 100, 200, 300, 400].map(one_more), [true; 5]);
        assert!(!one_more(500));
        assert!(!one_more(999));
        assert!(one_more(1_000), "those refused don't count");
        assert!(!one_more(1_050));
        assert!(one_more(1_100));
    }
}
